//! Whether exactly this version was reviewed and nothing is left (ADR 0087).
//! Read from the saved reviews; no model is asked and nothing is changed.

use crate::failure::usage_failure;
use crate::local_rounds::{content, recorded_mode};
use crate::operations::Workspace;
use crate::ReviewResult;
use serde::Serialize;
use std::collections::{btree_map::Entry, BTreeMap, BTreeSet};
use std::path::Path;
use vee_core::{
    decision_covers, ChangeSet, DecidedFinding, EffortRoutingSource, Finding, FindingFeedback,
    FindingFeedbackLabel, GateStatus, KnownFinding, ReviewEffort, Severity, SnapshotFile,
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

/// Why no review of this change counts, the most telling reason last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Missing {
    NoReview,
    /// Reviewed with other reviewers, settings, standards or another Vee.
    OtherSettings,
    /// The review of it did not finish, or left the file out.
    Incomplete,
    /// A review that found something can no longer be read.
    Unreadable,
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
    /// The review that counts was made against another base.
    pub base_moved: bool,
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

/// The patch of `file` in `change_set`; `None` when it is a working tree that
/// has changed since and so is other content. `bytes` is the file at the
/// commit asked about, which content of the same digest need not be read for.
fn patch(
    root: &Path,
    change_set: &ChangeSet,
    file: &SnapshotFile,
    wanted: &SnapshotFile,
    bytes: &[u8],
) -> Result<Option<Patch>, String> {
    let path = Path::new(&file.path);
    let head = if file.content_digest == "deleted" {
        None
    } else if file.content_digest == wanted.content_digest {
        Some(bytes.to_vec())
    } else if let Ok(Some(read)) = vee_git::read_snapshot_file(root, change_set, path) {
        Some(read)
    } else {
        // The working tree has moved on: the content is in Git if it was
        // committed and its commit is still there.
        let commit = change_set.head_oid.as_deref();
        let Some(commit) = commit.filter(|one| vee_git::commit_oid(root, one).is_some()) else {
            return Ok(None);
        };
        match vee_git::read_tree_file(root, commit, path)? {
            Some(read) if vee_core::digest(&read) == file.content_digest => Some(read),
            _ => return Ok(None),
        }
    };
    let base = vee_git::read_snapshot_base_file(root, change_set, path)?;
    let mode = if head.is_none() {
        0
    } else {
        recorded_mode(file.mode)
    };
    let hunks = crate::incremental::change_hunks(base.as_deref(), head.as_deref())?;
    Ok(Some(if hunks.is_empty() {
        let digest = |bytes: Option<Vec<u8>>| bytes.map(|bytes| vee_core::digest(&bytes));
        Patch::Content(mode, digest(base), digest(head))
    } else {
        Patch::Hunks(mode, hunks.into_iter().map(|hunk| hunk.digest).collect())
    }))
}

/// Whether `review` is of the whole change asked about and nothing else, each
/// file given with its bytes and patch.
fn of_this_change(
    root: &Path,
    review: &ReviewResult,
    wanted: &[(&SnapshotFile, Vec<u8>, Patch)],
) -> Result<bool, String> {
    let files = &review.change_set.files;
    // Every path before any content: another change need not be readable.
    let named = |path: &str| files.iter().any(|one| one.path == path);
    if files.len() != wanted.len() || !wanted.iter().all(|(file, ..)| named(&file.path)) {
        return Ok(false);
    }
    for (file, bytes, expected) in wanted {
        let Some(reviewed) = files.iter().find(|one| one.path == file.path) else {
            return Ok(false);
        };
        let found = patch(root, &review.change_set, reviewed, file, bytes)?;
        if found.as_ref() != Some(expected) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// A finding over the reviews of this change. Where they disagree, the one
/// that keeps it open wins: running again until a model is silent clears
/// nothing.
struct Tracked {
    finding: Finding,
    snapshot_id: String,
    severity: Severity,
    blocking: bool,
    advisory: bool,
    /// Every report claimed the base has it, and the base asked about does.
    in_base: bool,
}

impl Tracked {
    fn new(review: &ReviewResult, finding: &Finding, in_base: bool) -> Self {
        Self {
            finding: finding.clone(),
            snapshot_id: review.snapshot_id.clone(),
            severity: finding.severity,
            blocking: review.gate.blocking_findings.contains(&finding.id),
            advisory: finding.advisory,
            in_base,
        }
    }
}

fn fingerprints(finding: &Finding) -> impl Iterator<Item = &String> {
    std::iter::once(&finding.fingerprint).chain(&finding.restated_fingerprints)
}

/// Take what `review` of `change` reported into `tracked`.
fn track(
    root: &Path,
    tracked: &mut BTreeMap<String, Tracked>,
    review: &ReviewResult,
    change: &ChangeSet,
) {
    // Several reports can be shown as one finding.
    let reports = review.policy_findings.as_deref().unwrap_or_default();
    let shown: BTreeSet<&String> = review.findings.iter().flat_map(fingerprints).collect();
    let alone = reports
        .iter()
        .filter(|report| !shown.contains(&report.fingerprint));
    for finding in review.findings.iter().chain(alone) {
        let merged: BTreeSet<&String> = fingerprints(finding).collect();
        let members = std::iter::once(finding).chain(
            reports
                .iter()
                .filter(|one| merged.contains(&one.fingerprint)),
        );
        let mut claims: Vec<Finding> = members.cloned().collect();
        crate::held_back::verify_in_base_claims(root, change, &mut claims);
        let in_base = claims
            .iter()
            .all(|claim| matches!(claim.known, Some(KnownFinding::InBase { .. })));
        let mut found = Tracked::new(review, finding, in_base);
        for earlier in fingerprints(finding).filter_map(|one| tracked.remove(one)) {
            if earlier.severity.rank() > found.severity.rank() {
                found.severity = earlier.severity;
            }
            found.blocking |= earlier.blocking;
            found.advisory &= earlier.advisory;
            found.in_base &= earlier.in_base;
        }
        tracked.insert(finding.fingerprint.clone(), found);
    }
}

fn normalized(line: &str) -> String {
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether the line `finding` of `review` cites still stands in its file at
/// `commit`; a finding that names no line always does.
fn line_stands(
    root: &Path,
    commit: &str,
    review: &ReviewResult,
    finding: &Finding,
) -> Result<bool, String> {
    let (Some(path), Some(line)) = (finding.path.as_deref(), finding.line) else {
        return Ok(true);
    };
    let Some(now) = vee_git::read_tree_file(root, commit, Path::new(path))? else {
        return Ok(false);
    };
    let now = String::from_utf8_lossy(&now);
    let cited = content(root, &review.change_set, path)
        .and_then(|text| {
            text.lines()
                .nth(line.checked_sub(1)? as usize)
                .map(normalized)
        })
        .filter(|cited| !cited.is_empty());
    Ok(now.lines().map(normalized).any(|now| match &cited {
        Some(cited) => now == *cited,
        // The reviewed content was never committed: the finding's identity
        // is made from the line it names.
        None => vee_core::fingerprint(&finding.category, Some(path), &now) == finding.fingerprint,
    }))
}

/// Whether the review of this snapshot, which cannot be read itself, could be
/// about the change: by what its stored manifest says, or without one.
fn could_be_about(
    root: &Path,
    manifest: Option<String>,
    change: &ChangeSet,
    base: &str,
    commit: &str,
) -> bool {
    type Manifest = (
        u32,
        Option<String>,
        Option<String>,
        String,
        Vec<SnapshotFile>,
    );
    let Some((_, _, head, _, files)) =
        manifest.and_then(|one| serde_json::from_str::<Manifest>(&one).ok())
    else {
        return true;
    };
    let shared = |one: &SnapshotFile| change.files.iter().any(|file| file.path == one.path);
    files.iter().any(shared) || led_to(root, head.as_deref(), base, commit)
}

/// Whether `head` is `commit` or a version the change has built on: not one
/// the base has already moved past.
fn led_to(root: &Path, head: Option<&str>, base: &str, commit: &str) -> bool {
    let Some(head) = head else {
        return false;
    };
    let within =
        |from: &str, to: &str| vee_git::merge_base_of(root, from, to).as_deref() == Some(from);
    within(head, commit) && (head == base || !within(head, base))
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
    let mut unread = Vec::new();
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
                match payload.and_then(|one| crate::deserialize_review_result(&one).ok()) {
                    Some(review) => reviews.push(review),
                    None => unread.push(summary.snapshot_id.clone()),
                }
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
    // The whole change asked about, and the files of it a review has to read.
    let mut wanted = Vec::new();
    for file in &change.files {
        let bytes = vee_git::read_snapshot_file(root, &change, Path::new(&file.path))
            .map_err(anyhow::Error::msg)?
            .unwrap_or_default();
        let patch = patch(root, &change, file, file, &bytes)
            .map_err(anyhow::Error::msg)?
            .ok_or_else(|| anyhow::anyhow!("{} could not be read", file.path))?;
        wanted.push((file, bytes, patch));
    }
    let asked: Vec<&str> = change
        .files
        .iter()
        .map(|file| file.path.as_str())
        .filter(|path| differ || crate::review::review_path_is_included(path, &config.review))
        .collect();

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
    let mut tracked = BTreeMap::new();
    // Every id the gate blocked on, with the snapshot and why. One that no
    // finding in the answer carries, such as an analyzer's, is open itself.
    let mut blockers: BTreeMap<String, (String, String)> = BTreeMap::new();
    let (mut covered, mut moved, mut missing) = (false, true, Missing::NoReview);
    for snapshot in &unread {
        let manifest = match &store {
            Some(store) => store
                .snapshot_manifest(snapshot)
                .map_err(anyhow::Error::msg)?,
            None => None,
        };
        if could_be_about(root, manifest, &change, &base, &commit) {
            missing = Missing::Unreadable;
        }
    }
    for review in &reviews {
        match of_this_change(root, review, &wanted) {
            Ok(false) => continue,
            Ok(true) => {}
            // What it found cannot be left out on a guess.
            Err(_) => {
                let blocked = review.gate.status == GateStatus::Block
                    || !review.gate.blocking_findings.is_empty();
                if blocked || !review.findings.is_empty() {
                    missing = Missing::Unreadable;
                }
                continue;
            }
        }
        track(root, &mut tracked, review, &change);
        let why = review.gate.reasons.join("; ");
        let mut named = review.gate.blocking_findings.clone();
        // A gate that blocked and names nothing blocked all the same.
        if named.is_empty() && review.gate.status == GateStatus::Block {
            named.push("gate".to_owned());
        }
        for id in named {
            blockers.insert(id, (review.snapshot_id.clone(), why.clone()));
        }
        let left_out = crate::review_scope::not_reviewed_paths(review);
        if !review.analysis_complete
            || review.gate.status == GateStatus::Incomplete
            || asked.iter().any(|path| left_out.contains(path))
        {
            missing = missing.max(Missing::Incomplete);
            continue;
        }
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
        if counts {
            covered = true;
            moved &= review.change_set.base_oid.as_ref() != Some(&base);
        } else {
            missing = missing.max(Missing::OtherSettings);
        }
    }

    // A model's silence about a new version is no fix. A high or critical
    // finding stays while the line it cites stands in a file of this change,
    // whichever commit or branch was read; without a line, only a review of a
    // version this commit builds on says anything.
    for review in &reviews {
        let reports = review.policy_findings.iter().flatten();
        for finding in review.findings.iter().chain(reports) {
            let asked = match finding.path.as_deref().zip(finding.line) {
                Some((path, _)) => change.files.iter().any(|file| file.path == path),
                None => led_to(root, review.change_set.head_oid.as_deref(), &base, &commit),
            };
            if finding.severity.rank() < Severity::High.rank() || !asked {
                continue;
            }
            match line_stands(root, &commit, review, finding) {
                Ok(false) => {}
                Ok(true) => {
                    // The highest anyone gave this finding counts.
                    let same = tracked.values_mut().find(|found| {
                        fingerprints(&found.finding)
                            .any(|one| fingerprints(finding).any(|other| one == other))
                    });
                    match same {
                        Some(found) if found.severity.rank() >= finding.severity.rank() => {}
                        Some(found) => {
                            found.severity = finding.severity;
                            found.advisory &= finding.advisory;
                        }
                        None => {
                            let found = Tracked::new(review, finding, false);
                            tracked.insert(finding.fingerprint.clone(), found);
                        }
                    }
                }
                Err(_) => missing = Missing::Unreadable,
            }
        }
    }

    let files = asked.len();
    let read = covered && missing != Missing::Unreadable;
    let not_reviewed: Vec<NotReviewedFile> = asked
        .iter()
        .filter(|_| !read)
        .map(|path| NotReviewedFile {
            path: (*path).to_owned(),
            reason: missing,
        })
        .collect();

    let (mut open, mut listed, mut settled) = (Vec::new(), Vec::new(), Vec::new());
    for found in tracked.into_values() {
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
    let carried = |id: &str| {
        let settled = settled.iter().map(|one| &one.finding);
        open.iter().chain(settled).any(|finding| finding.id == id)
    };
    blockers.retain(|id, _| !carried(id));
    open.extend(
        blockers
            .into_iter()
            .map(|(id, (snapshot_id, rationale))| CleanFinding {
                id,
                snapshot_id,
                category: "gate".to_owned(),
                severity: Severity::High,
                path: None,
                line: None,
                rationale,
            }),
    );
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
        base_moved: covered && moved,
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
        if self.base_moved {
            text.push_str("  The base has moved since the review.\n");
        }
        for file in &self.not_reviewed {
            let why = match file.reason {
                Missing::NoReview => "no review read this content",
                Missing::OtherSettings => "reviewed with other settings",
                Missing::Incomplete => "the review of it is incomplete",
                Missing::Unreadable => "a review that found something can no longer be read",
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
        let cites =
            |one: &CleanFinding| one.line.is_some() && one.severity.rank() >= Severity::High.rank();
        if self.open.iter().any(cites) {
            text.push_str(
                "A high or critical finding is closed only by changing the cited line.\n",
            );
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
