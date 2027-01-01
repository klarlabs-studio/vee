//! Whether exactly this version was reviewed and nothing is left (ADR 0087).
//! Read from the saved reviews; no model is asked and nothing is changed.

use crate::failure::usage_failure;
use crate::incremental::CarriedFix;
use crate::local_rounds::{content, recorded_mode};
use crate::operations::Workspace;
use crate::ReviewResult;
use serde::Serialize;
use std::collections::{btree_map::Entry, BTreeMap, BTreeSet};
use std::path::Path;
use vee_core::{
    decision_covers, ChangeSet, DecidedFinding, EffortRoutingSource, Finding, FindingFeedback,
    FindingFeedbackLabel, KnownFinding, ReviewEffort, Severity, SnapshotFile,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Clean,
    Open,
    NotReviewed,
}

impl Answer {
    /// The exit code, in the order of the variants.
    pub fn exit_code(self) -> u8 {
        self as u8
    }
}

/// Why no review of a file's change counts, the most telling reason last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Missing {
    NoReview,
    /// Reviewed with other reviewers, settings, standards or another Vee.
    OtherSettings,
    /// The review of it did not finish, or left the file out.
    Incomplete,
}

#[derive(Clone, Debug, Serialize)]
pub struct NotReviewedFile {
    pub path: String,
    pub reason: Missing,
}

#[derive(Clone, Debug, Serialize)]
pub struct CleanFinding {
    pub id: String,
    pub snapshot_id: String,
    pub category: String,
    pub severity: Severity,
    pub path: Option<String>,
    pub line: Option<u32>,
    pub rationale: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Settled {
    #[serde(flatten)]
    pub finding: CleanFinding,
    pub label: FindingFeedbackLabel,
    pub reason: String,
    pub reviewer: String,
    /// `person` or `agent`, as whoever gave the label declared.
    pub source: vee_core::FeedbackSource,
}

/// The answer of `vee clean`.
#[derive(Clone, Debug, Serialize)]
pub struct Clean {
    pub schema_version: u32,
    pub answer: Answer,
    pub next: &'static str,
    pub commit: String,
    pub base: String,
    pub files: usize,
    pub not_reviewed: Vec<NotReviewedFile>,
    pub open: Vec<CleanFinding>,
    /// Findings that do not keep the change from being clean.
    pub listed: Vec<CleanFinding>,
    pub settled: Vec<Settled>,
}

/// What a file's change is, apart from where in the file it lies.
#[derive(PartialEq, Eq)]
enum Patch {
    Hunks(u32, Vec<String>),
    Content(u32, Option<String>, Option<String>),
}

/// The patch of `file` in `change_set`. A working tree that has changed since
/// is no longer readable; `same` then stands in for content of that digest.
fn patch(
    root: &Path,
    change_set: &ChangeSet,
    file: &SnapshotFile,
    same: Option<(&SnapshotFile, &[u8])>,
) -> Option<Patch> {
    let path = Path::new(&file.path);
    let head = if file.content_digest == "deleted" {
        None
    } else {
        let read = vee_git::read_snapshot_file(root, change_set, path).ok();
        Some(read.flatten().or_else(|| {
            same.filter(|(other, _)| other.content_digest == file.content_digest)
                .map(|(_, bytes)| bytes.to_vec())
        })?)
    };
    let base = vee_git::read_snapshot_base_file(root, change_set, path).ok()?;
    let mode = if head.is_none() {
        0
    } else {
        recorded_mode(file.mode)
    };
    let hunks = crate::incremental::change_hunks(base.as_deref(), head.as_deref()).ok()?;
    Some(if hunks.is_empty() {
        let digest = |bytes: Option<Vec<u8>>| bytes.map(|bytes| vee_core::digest(&bytes));
        Patch::Content(mode, digest(base), digest(head))
    } else {
        Patch::Hunks(mode, hunks.into_iter().map(|hunk| hunk.digest).collect())
    })
}

fn normalized(line: &str) -> String {
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A finding over all reviews of the change. Where reports of it disagree,
/// the one that keeps it open wins.
struct Tracked {
    finding: Finding,
    snapshot_id: String,
    severity: Severity,
    blocking: bool,
    advisory: bool,
    /// Every report claimed the base has it, and the base asked about does.
    in_base: bool,
    /// The lines it named, as the reviews that reported it read them.
    lines: BTreeSet<String>,
    /// A report named no line, or one that can no longer be read.
    unplaced: bool,
    fix: Option<CarriedFix>,
}

fn fingerprints(finding: &Finding) -> impl Iterator<Item = &String> {
    std::iter::once(&finding.fingerprint).chain(&finding.restated_fingerprints)
}

/// Take what `review` reported and proved fixed into `tracked`, of the files
/// `only` names when it is given. `change` is the change asked about.
fn track(
    root: &Path,
    tracked: &mut BTreeMap<String, Tracked>,
    review: &ReviewResult,
    change: &ChangeSet,
    only: Option<&BTreeSet<&str>>,
) {
    for fix in &review.carried_fixes {
        if let Some(found) = tracked.get_mut(&fix.fingerprint) {
            found.fix = Some(fix.clone());
        }
    }
    // Several reports can be shown as one finding, each naming its own line.
    let reports = review.policy_findings.as_deref().unwrap_or_default();
    let shown: BTreeSet<&String> = review.findings.iter().flat_map(fingerprints).collect();
    let alone = reports
        .iter()
        .filter(|report| !shown.contains(&report.fingerprint));
    for finding in review.findings.iter().chain(alone) {
        let merged: BTreeSet<&String> = fingerprints(finding).collect();
        let members: Vec<&Finding> = std::iter::once(finding)
            .chain(
                reports
                    .iter()
                    .filter(|one| merged.contains(&one.fingerprint)),
            )
            .collect();
        let asked = |one: &&Finding| {
            only.is_none_or(|only| one.path.as_deref().is_some_and(|path| only.contains(path)))
        };
        if !members.iter().any(asked) {
            continue;
        }
        let mut found = Tracked {
            finding: finding.clone(),
            snapshot_id: review.snapshot_id.clone(),
            severity: finding.severity,
            blocking: review.gate.blocking_findings.contains(&finding.id),
            advisory: finding.advisory,
            in_base: true,
            lines: BTreeSet::new(),
            unplaced: false,
            fix: None,
        };
        for member in members {
            let line = member
                .path
                .as_deref()
                .zip(member.line)
                .and_then(|(path, line)| {
                    let text = content(root, &review.change_set, path)?;
                    let text = normalized(text.lines().nth(line.checked_sub(1)? as usize)?);
                    (!text.is_empty()).then_some(text)
                });
            found.unplaced |= line.is_none();
            found.lines.extend(line);
            let mut claim = [member.clone()];
            crate::held_back::verify_in_base_claims(root, change, &mut claim);
            found.in_base &= matches!(claim[0].known, Some(KnownFinding::InBase { .. }));
        }
        for earlier in fingerprints(finding).filter_map(|one| tracked.remove(one)) {
            if earlier.severity.rank() > found.severity.rank() {
                found.severity = earlier.severity;
            }
            found.blocking |= earlier.blocking;
            found.advisory &= earlier.advisory;
            found.in_base &= earlier.in_base;
            found.unplaced |= earlier.unplaced;
            found.lines.extend(earlier.lines);
        }
        tracked.insert(finding.fingerprint.clone(), found);
    }
}

/// Whether what proved `fix` is still so in its file, given as its normalized
/// lines; `None` when the file is gone.
fn fix_holds(fix: &CarriedFix, lines: Option<&BTreeSet<String>>) -> bool {
    let quote = normalized(&fix.quote);
    match lines {
        Some(lines) if fix.removed => !lines.iter().any(|line| line.contains(&quote)),
        Some(lines) => lines.contains(&quote),
        None => fix.removed,
    }
}

/// The newest label that settles `found`. None does for a high or critical
/// one: Vee cannot tell who typed a command.
fn settlement<'a>(
    found: &Tracked,
    feedback: &'a [FindingFeedback],
    reviews: &[ReviewResult],
    same_wording: u8,
) -> Option<&'a FindingFeedback> {
    if found.severity.rank() >= Severity::High.rank() {
        return None;
    }
    let label = feedback
        .iter()
        .filter(|label| label.finding_id == found.finding.id)
        .max_by_key(|label| (&label.created_at, &label.feedback_id))?;
    if !matches!(
        label.label,
        FindingFeedbackLabel::FalsePositive | FindingFeedbackLabel::NotWorthChanging
    ) {
        return None;
    }
    let decided = reviews
        .iter()
        .filter(|review| review.snapshot_id == label.snapshot_id)
        .flat_map(|review| &review.findings)
        .find(|finding| finding.id == label.finding_id)?;
    let decided = DecidedFinding {
        text: Some(decided.rationale.clone()),
        severity: Some(decided.severity),
    };
    decision_covers(&decided, &found.finding, same_wording).map(|_| label)
}

/// The files whose content here is not the base's, of those that decide how a
/// review is made.
fn settings_differ(
    root: &Path,
    base: &str,
    config: &vee_core::RepositoryConfig,
) -> Result<bool, String> {
    let instructions = config
        .reviewers
        .values()
        .filter(|reviewer| reviewer.enabled)
        .map(|reviewer| reviewer.instructions_file.to_string());
    for path in std::iter::once(".vee.yaml".to_owned()).chain(instructions) {
        let here = std::fs::read(root.join(&path)).ok();
        if here != vee_git::read_tree_file(root, base, Path::new(&path))? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether `commit` of the change since `base` is clean.
pub fn clean(workspace: &Workspace, commit: &str, base: Option<&str>) -> anyhow::Result<Clean> {
    let root = workspace.root();
    let commit = vee_git::commit_oid(root, commit)
        .ok_or_else(|| usage_failure(format!("{commit} is not a commit")))?;
    let against = match base {
        Some(name) => vee_git::commit_oid(root, name),
        None => vee_git::remote_default_commits(root).into_iter().next(),
    };
    let base = against
        .and_then(|other| vee_git::merge_base_of(root, &other, &commit))
        .ok_or_else(|| usage_failure("no base to compare with; give one with --base".to_owned()))?;
    let config = workspace.effective_config(None)?;
    let scope = vee_git::commit_scope(&format!("{base}..{commit}")).map_err(usage_failure)?;
    let change = crate::capture_change_set(root, scope).map_err(anyhow::Error::msg)?;
    let store = workspace.existing_store()?;
    let (reviews, feedback) = match &store {
        Some(store) => {
            let mut reviews = Vec::new();
            for summary in store
                .list_reviews()
                .map_err(anyhow::Error::msg)?
                .iter()
                .rev()
            {
                let payload = store.get(&summary.review_id).map_err(anyhow::Error::msg)?;
                reviews.extend(payload.and_then(|one| crate::deserialize_review_result(&one).ok()));
            }
            (
                reviews,
                store.list_finding_feedback().map_err(anyhow::Error::msg)?,
            )
        }
        None => Default::default(),
    };

    // Settings that are not the base's decide nothing: no review counts, no
    // file is left out.
    let differ = settings_differ(root, &base, &config).map_err(anyhow::Error::msg)?;
    // The files asked about, and what their change is.
    let mut wanted = Vec::new();
    for file in &change.files {
        if !differ && !crate::review::review_path_is_included(&file.path, &config.review) {
            continue;
        }
        let bytes = vee_git::read_snapshot_file(root, &change, Path::new(&file.path))
            .map_err(anyhow::Error::msg)?
            .unwrap_or_default();
        let patch = patch(root, &change, file, None)
            .ok_or_else(|| anyhow::anyhow!("{} could not be read", file.path))?;
        wanted.push((file, bytes, patch, Missing::NoReview, false));
    }

    // A review routed by this machine's setting is compared with what such a
    // review would have now.
    let mut digests: BTreeMap<Option<ReviewEffort>, String> = BTreeMap::new();
    let mut expected = |review: &ReviewResult| -> anyhow::Result<Option<String>> {
        let Some(store) = store.as_ref().filter(|_| !differ) else {
            return Ok(None);
        };
        let routing = review.effort_routing.as_ref().filter(|routing| {
            config.machine_effort_auto && routing.source == EffortRoutingSource::Machine
        });
        let key = routing.map(|routing| routing.effort);
        let slot = match digests.entry(key) {
            Entry::Occupied(found) => return Ok(Some(found.get().clone())),
            Entry::Vacant(slot) => slot,
        };
        let mut routed = config.clone();
        if let Some(routing) = routing {
            routed.apply_machine_effort(routing.effort);
            routed.effort_routing = Some(routing.clone());
        }
        let (digest, _) = crate::review::current_config_digest(root, &routed, &**store)
            .map_err(anyhow::Error::msg)?;
        Ok(Some(slot.insert(digest).clone()))
    };
    let mut own = vee_git::commits_between(root, &base, &commit).map_err(anyhow::Error::msg)?;
    if let Some(branch) = vee_git::current_branch(root) {
        let mainline = [base.clone()];
        let pointed =
            vee_git::branch_commits(root, &branch, &mainline).map_err(anyhow::Error::msg)?;
        if pointed.contains(&commit) {
            own.extend(pointed);
        }
    }

    let mut tracked = BTreeMap::new();
    for review in &reviews {
        let counts = match expected(review)? {
            Some(digest) => {
                let mut on_base = review.change_set.clone();
                on_base.base_oid = Some(base.clone());
                let (standards, _) =
                    crate::review_standards::standards_for_review(root, &on_base, &config.review)
                        .map_err(anyhow::Error::msg)?;
                review.effective_config_digest == digest
                    && review.vee_version.as_deref() == Some(crate::incremental::VEE_VERSION)
                    && review.standards_digest
                        == crate::review_standards::standards_digest(&standards)
            }
            None => false,
        };
        let left_out: BTreeSet<&str> = crate::review_scope::not_reviewed_paths(review);
        let mut of_this_patch = false;
        for (file, bytes, wanted_patch, missing, covered) in &mut wanted {
            let Some(reviewed) = review
                .change_set
                .files
                .iter()
                .find(|one| one.path == file.path)
            else {
                continue;
            };
            let same = patch(
                root,
                &review.change_set,
                reviewed,
                Some((*file, &bytes[..])),
            );
            if same.as_ref() != Some(wanted_patch) {
                continue;
            }
            of_this_patch = true;
            if !review.analysis_complete || left_out.contains(file.path.as_str()) {
                *missing = (*missing).max(Missing::Incomplete);
            } else if counts {
                *covered = true;
            } else {
                *missing = (*missing).max(Missing::OtherSettings);
            }
        }
        let head = review.change_set.head_oid.as_ref();
        if head.is_some_and(|head| own.contains(head)) {
            track(root, &mut tracked, review, &change, None);
        } else if of_this_patch {
            // Another branch's review: what it found elsewhere is its own.
            let paths = change.files.iter().map(|file| file.path.as_str()).collect();
            track(root, &mut tracked, review, &change, Some(&paths));
        }
    }

    let files = wanted.len();
    let not_reviewed: Vec<NotReviewedFile> = wanted
        .into_iter()
        .filter(|(.., covered)| !covered)
        .map(|(file, _, _, reason, _)| NotReviewedFile {
            path: file.path.clone(),
            reason,
        })
        .collect();

    let (mut open, mut listed, mut settled) = (Vec::new(), Vec::new(), Vec::new());
    let mut lines: BTreeMap<String, Option<BTreeSet<String>>> = BTreeMap::new();
    let mut at_commit = |path: &str| {
        lines
            .entry(path.to_owned())
            .or_insert_with(|| {
                let bytes = vee_git::read_tree_file(root, &commit, Path::new(path))
                    .ok()
                    .flatten()?;
                let text = String::from_utf8_lossy(&bytes);
                Some(text.lines().map(normalized).collect())
            })
            .clone()
    };
    for found in tracked.into_values() {
        if let Some(fix) = &found.fix {
            if fix_holds(fix, at_commit(&fix.path).as_ref()) {
                continue;
            }
        }
        if let Some(path) = found.finding.path.as_deref().filter(|_| !found.unplaced) {
            let present = at_commit(path);
            let still = |line| present.as_ref().is_some_and(|there| there.contains(line));
            if !found.lines.iter().any(still) {
                continue;
            }
        }
        let shown = CleanFinding {
            id: found.finding.id.clone(),
            snapshot_id: found.snapshot_id.clone(),
            category: found.finding.category.clone(),
            severity: found.severity,
            path: found.finding.path.clone(),
            line: found.finding.line,
            rationale: found.finding.rationale.clone(),
        };
        let in_base = found.in_base && found.severity.rank() < Severity::High.rank();
        let left = found.blocking
            || (found.severity.rank() >= Severity::Medium.rank() && !found.advisory && !in_base);
        let same_wording = config.review.decision_same_wording();
        if let Some(label) = settlement(&found, &feedback, &reviews, same_wording) {
            settled.push(Settled {
                finding: shown,
                label: label.label,
                reason: label.reason.clone(),
                reviewer: label.reviewer.clone(),
                source: label.source,
            });
        } else if left {
            open.push(shown);
        } else {
            listed.push(shown);
        }
    }
    open.sort_by_key(|finding| std::cmp::Reverse(finding.severity.rank()));

    let (answer, next) = if !not_reviewed.is_empty() {
        (Answer::NotReviewed, "review")
    } else if !open.is_empty() {
        (Answer::Open, "fix")
    } else {
        (Answer::Clean, "done")
    };
    Ok(Clean {
        schema_version: 1,
        answer,
        next,
        commit,
        base,
        files,
        not_reviewed,
        open,
        listed,
        settled,
    })
}

impl Clean {
    /// The answer as a person reads it.
    pub fn text(&self) -> String {
        let short = |oid: &str| oid.chars().take(7).collect::<String>();
        // On one line, and without anything a terminal would act on.
        let plain = |text: &str| text.replace(char::is_control, " ");
        let what = format!("{} against {}", short(&self.commit), short(&self.base));
        let mut text = match self.answer {
            Answer::Clean => format!("Clean: {what} was reviewed and nothing is left.\n"),
            Answer::Open => format!("Open: {what}, {} finding(s) left.\n", self.open.len()),
            Answer::NotReviewed => format!(
                "Not reviewed: {what}, {} of {} changed file(s).\n",
                self.not_reviewed.len(),
                self.files
            ),
        };
        for file in &self.not_reviewed {
            let why = match file.reason {
                Missing::NoReview => "no review read this content",
                Missing::OtherSettings => "reviewed with other settings",
                Missing::Incomplete => "the review of it is incomplete",
            };
            text.push_str(&format!("  {}: {why}\n", plain(&file.path)));
        }
        let line = |finding: &CleanFinding| {
            let place = finding.path.as_deref().map_or_else(
                || "no file".to_owned(),
                |path| format!("{}:{}", plain(path), finding.line.unwrap_or(0)),
            );
            format!(
                "{} {place} {}: {}",
                finding.severity.as_str(),
                finding.id,
                plain(&finding.rationale)
            )
        };
        let left = self.open.iter().map(|finding| ("left", finding));
        let listed = self.listed.iter().map(|finding| ("listed", finding));
        for (what, finding) in left.chain(listed) {
            text.push_str(&format!("  {what}: {}\n", line(finding)));
        }
        for settled in &self.settled {
            text.push_str(&format!(
                "  settled by {} ({}): {}\n",
                plain(&settled.reviewer),
                plain(&settled.reason),
                line(&settled.finding)
            ));
        }
        text
    }
}

#[cfg(test)]
#[path = "tests/clean.rs"]
mod tests;
