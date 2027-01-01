//! What changed between two reviews of a pull request, and which functions
//! got new findings in each (ADR 0082). Shown and counted only: nothing here
//! reaches the gate, an approval or a thread.

use crate::held_back::SourceHistory;
use crate::incremental::{CarriedFix, ReviewRecord};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use vee_core::{Finding, Severity};

/// Rounds one record keeps; the oldest go first.
const MAX_ROUNDS: usize = 50;
/// Places one round keeps.
const MAX_PLACES: usize = 50;
/// Characters kept of a path, a function name or a category.
const MAX_TEXT_CHARS: usize = 200;

/// The findings of a review compared with those of the review before it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SinceLastReview {
    /// The head the earlier review covered.
    pub from_head: String,
    /// Findings the earlier review did not have.
    pub new: usize,
    /// Findings shown fixed by a changed line Vee found itself (ADR 0079).
    pub fixed: usize,
    /// Findings that are gone without such a proof.
    pub not_raised_again: usize,
    /// Findings both reviews have.
    pub still_there: usize,
}

/// One reviewed head of the pull request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewRound {
    /// Which review of the pull request this was, from 1; kept when older
    /// rounds are dropped. 0 in a record from before rounds had numbers.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub number: u32,
    pub head_oid: String,
    /// All findings that were new in this review.
    pub new_findings: usize,
    /// Where the new findings of medium or lower severity are. Neither their
    /// text nor their source is kept.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub places: Vec<FindingPlace>,
}

fn is_zero(number: &u32) -> bool {
    *number == 0
}

/// The file, function and category of a finding, neutralized: the names come
/// from the pull request and the category from a model.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct FindingPlace {
    pub path: String,
    pub function: String,
    pub category: String,
}

/// Where a finding is shown. One without a line stands alone.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum ShownAt<'a> {
    Line(&'a str, u32),
    Alone(&'a str),
}

impl<'a> ShownAt<'a> {
    fn of(finding: &'a Finding) -> Self {
        match (finding.path.as_deref(), finding.line) {
            (Some(path), Some(line)) => Self::Line(path, line),
            _ => Self::Alone(&finding.fingerprint),
        }
    }
}

/// A finding's own fingerprint and those of the findings merged into it.
pub(crate) fn fingerprints(finding: &Finding) -> impl Iterator<Item = &str> {
    std::iter::once(finding.fingerprint.as_str())
        .chain(finding.restated_fingerprints.iter().map(String::as_str))
}

fn known_to<'a>(findings: impl IntoIterator<Item = &'a Finding>) -> BTreeSet<&'a str> {
    findings.into_iter().flat_map(fingerprints).collect()
}

/// The findings of `current` that the `earlier` review did not have.
fn new_findings<'a>(current: &'a [Finding], earlier: Option<&ReviewRecord>) -> Vec<&'a Finding> {
    let known = earlier.map_or_else(BTreeSet::new, |record| known_to(&record.findings));
    current
        .iter()
        .filter(|finding| !fingerprints(finding).any(|one| known.contains(one)))
        .collect()
}

/// How `review` at `head_oid` differs from the `earlier` one. `None` without
/// an earlier review of another head, and for an incomplete review: what a
/// reviewer that failed did not mention says nothing.
pub(crate) fn since_last_review(
    review: &crate::ReviewResult,
    earlier: Option<&ReviewRecord>,
    head_oid: &str,
) -> Option<SinceLastReview> {
    let record = earlier.filter(|record| record.head_oid != head_oid)?;
    if !review.analysis_complete {
        return None;
    }
    compare(
        &review.findings,
        review.policy_findings.as_deref().unwrap_or_default(),
        &review.carried_fixes,
        record,
    )
}

pub(crate) fn compare(
    current: &[Finding],
    each_reviewers: &[Finding],
    fixes: &[CarriedFix],
    record: &ReviewRecord,
) -> Option<SinceLastReview> {
    // The record's head is shown, and a comment can be edited.
    let oid = &record.head_oid;
    if oid.len() < 7 || !oid.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let new = new_findings(current, Some(record)).len();
    let now = known_to(current.iter().chain(each_reviewers));
    let fixed: BTreeSet<&str> = fixes.iter().map(|fix| fix.fingerprint.as_str()).collect();
    // The record holds each reviewer's findings, and several at one line are
    // shown as one. They count as one here too.
    let mut places: BTreeMap<ShownAt, Vec<&Finding>> = BTreeMap::new();
    for finding in &record.findings {
        places
            .entry(ShownAt::of(finding))
            .or_default()
            .push(finding);
    }
    let (mut proven, mut silent) = (0, 0);
    for findings in places.values() {
        let any = |set: &BTreeSet<&str>| {
            findings
                .iter()
                .any(|finding| fingerprints(finding).any(|one| set.contains(one)))
        };
        if any(&now) {
            continue;
        }
        if any(&fixed) {
            proven += 1;
        } else {
            silent += 1;
        }
    }
    Some(SinceLastReview {
        from_head: record.head_oid.clone(),
        new,
        fixed: proven,
        not_raised_again: silent,
        still_there: current.len() - new,
    })
}

/// The summary's line about it. It holds numbers and a commit, no text from
/// the pull request.
pub(crate) fn line(since: &SinceLastReview) -> String {
    format!(
        "Since `{}`: {} new finding(s), {} fixed, {} not raised again, {} still there.",
        since.from_head.chars().take(7).collect::<String>(),
        since.new,
        since.fixed,
        since.not_raised_again,
        since.still_there
    )
}

/// The earlier review's rounds with the one of `findings` at `head_oid`. A
/// second review of the same head is no new round.
pub(crate) fn with_this_round(
    source: &dyn SourceHistory,
    findings: &[Finding],
    earlier: Option<&ReviewRecord>,
    head_oid: &str,
    complete: bool,
) -> Vec<ReviewRound> {
    let mut rounds = earlier.map_or_else(Vec::new, |record| record.rounds.clone());
    // What an incomplete review found or did not find says too little to be
    // counted, now or later. Its head is a round once reviewed completely.
    let counted = rounds
        .last()
        .is_some_and(|round| round.head_oid == head_oid);
    if !complete || counted {
        return rounds;
    }
    let new = new_findings(findings, earlier);
    let places = places_of(&new, |path| source.file_at(head_oid, path));
    // Rounds from before they had numbers get theirs while none is dropped.
    for (round, number) in rounds.iter_mut().zip(1..) {
        if round.number == 0 {
            round.number = number;
        }
    }
    let number = rounds.last().map_or(0, |round| round.number) + 1;
    rounds.push(ReviewRound {
        number,
        head_oid: head_oid.to_owned(),
        new_findings: new.len(),
        places,
    });
    let excess = rounds.len().saturating_sub(MAX_ROUNDS);
    rounds.drain(..excess);
    rounds
}

/// Functions one summary names; a hint about many says nothing.
const MAX_HINTS: usize = 3;

/// The summary's advice when new findings of one category keep landing in one
/// function (#169): given once per function and category, in the review that
/// brings the count of such reviews to `after`; 0 is off. A second review of
/// that head says it again, as the comment is rewritten. Only the record's
/// places count, so nothing about a high or critical finding, and nothing the
/// pull request says about itself, reaches it. No model is asked.
pub(crate) fn narrow_claim(rounds: &[ReviewRound], after: u8) -> Option<String> {
    narrow_claim_of(rounds, after, "pull request")
}

/// [`narrow_claim`], saying what the reviews were of.
pub(crate) fn narrow_claim_of(rounds: &[ReviewRound], after: u8, of: &str) -> Option<String> {
    let after = usize::from(after);
    // Without its first rounds a record cannot know whether it gave the hint.
    if after == 0 || rounds.first().is_some_and(|round| round.number > 1) {
        return None;
    }
    let hints: Vec<String> = rounds
        .last()?
        .places
        .iter()
        .filter_map(|place| {
            let seen: Vec<usize> = rounds
                .iter()
                .zip(1..)
                .filter(|(round, _)| round.places.contains(place))
                .map(|(_, number)| number)
                .collect();
            (seen.len() == after).then(|| hint(place, &seen, of))
        })
        .take(MAX_HINTS)
        .collect();
    (!hints.is_empty()).then(|| hints.join("\n\n"))
}

fn hint(place: &FindingPlace, seen: &[usize], of: &str) -> String {
    let code = crate::posted_text::code_span;
    let mut numbers: Vec<String> = seen.iter().map(usize::to_string).collect();
    let last = numbers.pop().unwrap_or_default();
    format!(
        "**The code may claim more than it can hold.** {} in {} got new {} findings of \
         medium or lower severity in reviews {} and {last} of this {of}. Consider \
         narrowing what it promises instead of adding another special case.",
        code(&place.function),
        code(&place.path),
        code(&place.category),
        numbers.join(", "),
    )
}

/// Where the `new` findings of medium or lower severity are; `source` reads a
/// file of the reviewed content.
pub(crate) fn places_of(
    new: &[&Finding],
    mut source: impl FnMut(&str) -> Option<String>,
) -> Vec<FindingPlace> {
    let mut files: BTreeMap<&str, Option<String>> = BTreeMap::new();
    let mut places = BTreeSet::new();
    for finding in new {
        if matches!(finding.severity, Severity::High | Severity::Critical) {
            continue;
        }
        let (Some(path), Some(line)) = (finding.path.as_deref(), finding.line) else {
            continue;
        };
        let text = files.entry(path).or_insert_with(|| source(path));
        let function = text
            .as_deref()
            .and_then(|text| crate::held_back::enclosing_function(path, text, line));
        if let Some((function, _, _)) = function {
            places.insert(FindingPlace {
                path: kept(path),
                function: kept(&function),
                category: kept(&finding.category),
            });
        }
    }
    places.into_iter().take(MAX_PLACES).collect()
}

/// `text` as a record keeps it: safe to post, on one line, and short. In this
/// order, because neutralizing decodes character references, and a decoded one
/// can be a line break.
fn kept(text: &str) -> String {
    crate::posted_text::neutralize(text)
        .chars()
        .map(|character| {
            if character.is_control() || matches!(character, '\u{2028}' | '\u{2029}') {
                ' '
            } else {
                character
            }
        })
        .take(MAX_TEXT_CHARS)
        .collect()
}

#[cfg(test)]
#[path = "tests/review_rounds.rs"]
mod tests;
