//! Rounds of one change between local reviews (#169, ADR 0086): what changed
//! since the last review of this branch, and which function keeps getting
//! findings. Worked out each time from the saved reviews and the branch's
//! reflog; nothing more is stored, and nothing leaves the machine.

use crate::incremental::CarriedFix;
use crate::operations::Workspace;
use crate::review_rounds::{self, ReviewRound};
use crate::ReviewResult;
use std::collections::BTreeSet;
use std::path::Path;
use vee_core::{ChangeSet, Finding};

/// Saved reviews looked through, newest first.
const MAX_SEARCHED: usize = 200;

/// What the rounds need of one review.
#[derive(Clone, Copy)]
struct Reviewed<'a> {
    change_set: &'a ChangeSet,
    /// The findings as shown.
    findings: &'a [Finding],
    /// Each reviewer's findings.
    each: &'a [Finding],
    fixes: &'a [CarriedFix],
}

impl<'a> From<&'a ReviewResult> for Reviewed<'a> {
    fn from(review: &'a ReviewResult) -> Self {
        Self {
            change_set: &review.change_set,
            findings: &review.findings,
            each: review.policy_findings.as_deref().unwrap_or_default(),
            fixes: &review.carried_fixes,
        }
    }
}

/// Whether rounds of the branch may be among the saved reviews not searched:
/// there are more than were searched, and the branch is not known to have
/// begun after the oldest searched one was saved.
fn may_miss_rounds(saved: usize, oldest_searched: Option<&str>, began: Option<&str>) -> bool {
    let began_later = oldest_searched
        .zip(began)
        .is_some_and(|(searched, began)| searched < began);
    saved > MAX_SEARCHED && !began_later
}

/// The lines to show with the local `review` of `branch`, by default the one
/// checked out. None off a branch, on the default branch, or when the saved
/// reviews cannot be read: a review never fails over them.
pub fn lines(workspace: &Workspace, review: &ReviewResult, branch: Option<&str>) -> Vec<String> {
    of_branch(workspace, review, branch).unwrap_or_else(|error| {
        eprintln!("warning: earlier reviews of this branch were not compared: {error:#}");
        Vec::new()
    })
}

fn of_branch(
    workspace: &Workspace,
    review: &ReviewResult,
    branch: Option<&str>,
) -> anyhow::Result<Vec<String>> {
    let root = workspace.root();
    let head = review.change_set.head_oid.as_deref();
    let branch = branch
        .filter(|name| name.starts_with("refs/heads/"))
        .map(str::to_owned)
        .or_else(|| vee_git::current_branch(root));
    let looked = review.analysis_complete && !review.change_set.files.is_empty();
    let (Some(head), Some(branch), true) = (head, branch, looked) else {
        return Ok(Vec::new());
    };
    if vee_git::is_default_branch(root, &branch) {
        return Ok(Vec::new());
    }
    // Without a remote's default branch, the base the review was given.
    let mut mainline = vee_git::remote_default_commits(root);
    if mainline.is_empty() {
        let base = review.change_set.base_oid.clone();
        mainline.extend(base.filter(|base| base != head));
    }
    let Some(trusted) = mainline.first() else {
        return Ok(Vec::new());
    };
    let own = vee_git::branch_commits(root, &branch, &mainline).map_err(anyhow::Error::msg)?;
    let Some(store) = workspace.existing_store()? else {
        return Ok(Vec::new());
    };
    if !own.contains(head) {
        return Ok(Vec::new());
    }
    let saved = store.list_reviews().map_err(anyhow::Error::msg)?;
    let mut earlier = Vec::new();
    for summary in saved.iter().take(MAX_SEARCHED) {
        let found = store
            .get(&summary.review_id)
            .map_err(anyhow::Error::msg)?
            .and_then(|payload| crate::deserialize_review_result(&payload).ok())
            .filter(|one| {
                let head = one.change_set.head_oid.as_ref();
                one.analysis_complete && head.is_some_and(|head| own.contains(head))
            });
        earlier.extend(found.filter(|one| one.review_id != review.review_id));
    }
    // With rounds possibly missing, it is unknown whether the hint was given.
    let oldest = saved.iter().take(MAX_SEARCHED).next_back();
    let after = if may_miss_rounds(
        saved.len(),
        oldest.map(|summary| summary.created_at.as_str()),
        vee_git::branch_created(root, &branch).as_deref(),
    ) {
        0
    } else {
        crate::held_back::base_narrow_claim_after_rounds(root, trusted)
    };
    let history: Vec<Reviewed> = earlier
        .iter()
        .rev()
        .chain([review])
        .map(Reviewed::from)
        .collect();
    Ok(compare_rounds(
        &history,
        |change_set, path| content(root, change_set, path),
        after,
    ))
}

/// Whether two reviews saw the same files as Git records them: a working
/// tree has a file's permissions, a commit only whether it can be run.
fn same_content(one: &ChangeSet, other: &ChangeSet) -> bool {
    let recorded = |change_set: &ChangeSet| -> Vec<(String, u32, String)> {
        change_set
            .files
            .iter()
            .map(|file| {
                (
                    file.path.clone(),
                    recorded_mode(file.mode),
                    file.content_digest.clone(),
                )
            })
            .collect()
    };
    recorded(one) == recorded(other)
}

/// The mode Git records for a file of this mode.
pub(crate) fn recorded_mode(mode: u32) -> u32 {
    match mode & 0o170_000 {
        kind @ (0o120_000 | 0o160_000) => kind,
        _ if mode & 0o100 != 0 => 0o100_755,
        _ => 0o100_644,
    }
}

/// A file as the review of `change_set` read it; `None` when it changed since
/// and was never committed.
pub(crate) fn content(root: &Path, change_set: &ChangeSet, path: &str) -> Option<String> {
    let relative = Path::new(path);
    let bytes = vee_git::read_snapshot_file(root, change_set, relative)
        .ok()
        .flatten()
        .or_else(|| {
            let head = change_set.head_oid.as_deref()?;
            let bytes = vee_git::read_tree_file(root, head, relative).ok()??;
            let reviewed = change_set.files.iter().find(|file| file.path == path);
            reviewed
                .is_none_or(|file| file.content_digest == vee_core::digest(&bytes))
                .then_some(bytes)
        })?;
    String::from_utf8(bytes).ok()
}

/// The lines for the last of `history`, oldest first: one round for each
/// content reviewed. A finding is new when no earlier round had it, so one
/// that a narrower review did not see does not count twice.
fn compare_rounds(
    history: &[Reviewed],
    mut source: impl FnMut(&ChangeSet, &str) -> Option<String>,
    after: u8,
) -> Vec<String> {
    let mut rounds: Vec<ReviewRound> = Vec::new();
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    let (mut before, mut last): (Option<Reviewed>, Option<Reviewed>) = (None, None);
    // The findings of every review of the last content, and of the one before.
    let mut found: Vec<&Finding> = Vec::new();
    let mut found_before: Vec<&Finding> = Vec::new();
    let mut repeated = false;
    for one in history.iter().copied() {
        if one.change_set.files.is_empty() {
            continue;
        }
        repeated = last.is_some_and(|last| same_content(last.change_set, one.change_set));
        let new: Vec<&Finding> = one
            .findings
            .iter()
            .filter(|finding| !review_rounds::fingerprints(finding).any(|one| seen.contains(one)))
            .collect();
        seen.extend(
            one.findings
                .iter()
                .chain(one.each)
                .flat_map(review_rounds::fingerprints),
        );
        if repeated {
            found.extend(one.findings);
            continue;
        }
        before = last.replace(one);
        found_before = std::mem::replace(&mut found, one.findings.iter().collect());
        rounds.push(ReviewRound {
            number: rounds.last().map_or(0, |round| round.number) + 1,
            head_oid: one.change_set.head_oid.clone().unwrap_or_default(),
            new_findings: new.len(),
            places: review_rounds::places_of(&new, |path| source(one.change_set, path)),
        });
    }
    // A second review of the same content says nothing new about changes.
    let since = (!repeated)
        .then(|| before.zip(last))
        .flatten()
        .and_then(|(before, last)| {
            // A push is reviewed from what the remote has: findings on files
            // outside it were not looked for.
            let reviewed: BTreeSet<&str> = last
                .change_set
                .files
                .iter()
                .map(|file| file.path.as_str())
                .collect();
            let mut known = BTreeSet::new();
            let earlier: Vec<Finding> = found_before
                .iter()
                .filter(|finding| known.insert(finding.fingerprint.as_str()))
                .filter(|finding| {
                    finding
                        .path
                        .as_deref()
                        .is_none_or(|path| reviewed.contains(path))
                })
                .map(|finding| (*finding).clone())
                .collect();
            let head = before.change_set.head_oid.clone()?;
            let record = crate::incremental::ReviewRecord::of_findings(head, earlier);
            let mut since = review_rounds::compare(last.findings, last.each, last.fixes, &record)?;
            // New is what no earlier round had, as the rounds count it.
            since.new = rounds.last()?.new_findings;
            since.still_there = last.findings.len() - since.new;
            Some(since)
        });
    since
        .as_ref()
        .map(review_rounds::line)
        .into_iter()
        .chain(review_rounds::narrow_claim_of(&rounds, after, "branch"))
        .collect()
}

#[cfg(test)]
#[path = "tests/local_rounds.rs"]
mod tests;
