//! Incremental review after a push (ADR 0022).
//!
//! CI keeps no state, so each review leaves a record on the pull request: the
//! content of every changed file it reviewed, its findings and its
//! configuration. The next review sends reviewers only the files whose
//! change differs from that record and carries the recorded findings on the
//! others. The gate is still evaluated over the whole change.

use base64::Engine;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use vee_core::{digest, ChangeSet, Finding};

/// This Vee, as reviews and records name it.
pub(crate) const VEE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Saved reviews looked at for one to build on, newest first.
const MAX_SAVED_REVIEWS: usize = 50;

/// Marks the record in Vee's summary comment.
pub const RECORD_MARKER: &str = "<!-- vee:record:";
/// GitHub refuses comments over 65,536 characters; a larger record is left
/// out, and the next review is a full one.
const MAX_RECORD_CHARS: usize = 60_000;

/// Context lines around each hunk. A later edit this close to a hunk changes
/// it, so the hunk is reviewed again.
const HUNK_CONTEXT: usize = 3;
/// A file whose diff is larger than this has no hunks recorded.
const MAX_HUNK_DIFF_BYTES: usize = 1 << 20;
/// Hex digits of a hunk's digest kept in the record. Hunks are only matched
/// within one file whose base is unchanged, so a short digest suffices and
/// keeps the record small.
const HUNK_DIGEST_CHARS: usize = 16;

/// The content of one changed file on both sides of the change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewedFile {
    /// Digest of the file at the base, or `None` when the change adds it.
    pub base: Option<String>,
    /// Digest of the file at the head, or `None` when the change deletes it.
    pub head: Option<String>,
    /// The change's hunks, when the file exists on both sides (ADR 0036).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hunks: Vec<ReviewedHunk>,
}

impl ReviewedFile {
    fn same_content(&self, other: &Self) -> bool {
        self.base == other.base && self.head == other.head
    }
}

/// One hunk of a file's change, with three lines of context.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewedHunk {
    /// Digest of the hunk's rows, without their line numbers.
    pub digest: String,
    /// The first head line the hunk spans.
    pub start: u32,
    /// The head lines it spans; 0 when it only deletes.
    pub lines: u32,
}

impl ReviewedHunk {
    fn contains(&self, line: u32) -> bool {
        line >= self.start && line - self.start < self.lines
    }
}

/// The hunks of the change from `base` to `head`; none when either side is
/// missing, the diff is not textual, or it is too large.
pub(crate) fn change_hunks(
    base: Option<&[u8]>,
    head: Option<&[u8]>,
) -> Result<Vec<ReviewedHunk>, String> {
    if base.is_none() || head.is_none() || base == head {
        return Ok(Vec::new());
    }
    Ok(
        crate::text_diff(base, head, MAX_HUNK_DIFF_BYTES, HUNK_CONTEXT)?
            .map(|diff| parse_hunks(&diff))
            .unwrap_or_default(),
    )
}

fn parse_hunks(diff: &str) -> Vec<ReviewedHunk> {
    fn finish((start, lines, rows): (u32, u32, String)) -> ReviewedHunk {
        let digest = digest(rows.as_bytes());
        let hex = digest.trim_start_matches("sha256:");
        ReviewedHunk {
            digest: hex[..HUNK_DIGEST_CHARS.min(hex.len())].to_owned(),
            start,
            lines,
        }
    }
    let mut hunks = Vec::new();
    let mut current: Option<(u32, u32, String)> = None;
    for row in diff.lines() {
        if let Some(header) = row.strip_prefix("@@ ") {
            hunks.extend(current.take().map(finish));
            let Some((start, lines)) = head_range(header) else {
                return Vec::new();
            };
            current = Some((start, lines, String::new()));
        } else if let Some((_, _, rows)) = current.as_mut() {
            rows.push_str(row);
            rows.push('\n');
        }
    }
    hunks.extend(current.map(finish));
    hunks
}

/// The head range of a hunk header such as `-3,4 +5,6 @@ fn name`.
fn head_range(header: &str) -> Option<(u32, u32)> {
    let range = header
        .split_once(" @@")?
        .0
        .split_whitespace()
        .find_map(|range| range.strip_prefix('+'))?;
    let (start, lines) = match range.split_once(',') {
        Some((start, lines)) => (start.parse().ok()?, lines.parse().ok()?),
        None => (range.parse().ok()?, 1),
    };
    Some((start, lines))
}

/// The earlier and current hunks that are the same, each digest appearing
/// once on both sides.
fn matching_hunks<'a>(
    earlier: &'a [ReviewedHunk],
    current: &'a [ReviewedHunk],
) -> Vec<(&'a ReviewedHunk, &'a ReviewedHunk)> {
    let unique = |hunks: &'a [ReviewedHunk]| {
        let mut counts = BTreeMap::<&str, Vec<&'a ReviewedHunk>>::new();
        for hunk in hunks.iter().filter(|hunk| hunk.lines > 0) {
            counts.entry(hunk.digest.as_str()).or_default().push(hunk);
        }
        counts
            .into_iter()
            .filter_map(|(digest, hunks)| (hunks.len() == 1).then(|| (digest, hunks[0])))
            .collect::<BTreeMap<_, _>>()
    };
    let current = unique(current);
    unique(earlier)
        .into_iter()
        .filter_map(|(digest, earlier)| current.get(digest).map(|current| (earlier, *current)))
        .collect()
}

/// `finding` moved from an earlier hunk to the same hunk at the head, or
/// `None` when it is not inside one of `matches`.
fn shifted(finding: &Finding, matches: &[(&ReviewedHunk, &ReviewedHunk)]) -> Option<Finding> {
    let line = finding.line?;
    let (earlier, current) = matches.iter().find(|(earlier, _)| earlier.contains(line))?;
    let moved = |line: u32| line - earlier.start + current.start;
    let mut finding = finding.clone();
    finding.line = Some(moved(line));
    finding.suggestion = finding.suggestion.take().and_then(|mut suggestion| {
        earlier.contains(suggestion.end_line).then(|| {
            suggestion.end_line = moved(suggestion.end_line);
            suggestion
        })
    });
    Some(finding)
}

/// Whether `line` lies inside one of the inclusive `ranges`.
pub(crate) fn in_ranges(ranges: &[(u32, u32)], line: u32) -> bool {
    ranges
        .iter()
        .any(|(start, end)| (*start..=*end).contains(&line))
}

/// A carried finding a reviewer showed fixed, as the closed thread and the
/// saved review name it (#194).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CarriedFix {
    pub finding_id: String,
    pub fingerprint: String,
    /// The file the quote is in, which need not be the finding's (#230).
    pub path: String,
    /// The head line of the quote Vee found among the changed lines.
    pub line: u64,
    /// The reviewer's quote, as given: untrusted text.
    pub quote: String,
    /// The quote is a line that was removed since the earlier review, and
    /// `line` its number there (#233).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removed: bool,
}

/// A quote as it is compared, when it has the substance to prove something.
fn quoted_line(quote: &str) -> Option<String> {
    let line = quote.split_whitespace().collect::<Vec<_>>().join(" ");
    (line.chars().count() >= 8 && line.chars().any(char::is_alphanumeric)).then_some(line)
}

/// Where a reviewer showed a carried `finding` fixed at the new head (#188):
/// one of `verdicts` for it says `fixed` with a quote that Vee finds itself
/// in `head`, on a line inside `changed` (the lines changed since the
/// earlier review), and none says `present`. The quote needs substance: at
/// least eight characters with a letter or digit, and found in the file
/// fewer than three times. `None` otherwise, including with no answer, so
/// the finding stays carried. Returns the line and the quote.
pub(crate) fn fixed_at(
    finding: &Finding,
    verdicts: &[vee_core::CarriedVerdict],
    head: &str,
    changed: &[(u64, u64)],
) -> Option<(u64, String)> {
    let normalized = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    let about: Vec<_> = verdicts
        .iter()
        .filter(|verdict| verdict.finding_id == finding.id)
        .collect();
    if about
        .iter()
        .any(|verdict| verdict.verdict == vee_core::CarriedVerdictKind::Present)
    {
        return None;
    }
    about.iter().find_map(|verdict| {
        let quote = verdict
            .quote
            .as_deref()
            .filter(|_| verdict.verdict == vee_core::CarriedVerdictKind::Fixed)?;
        let wanted = quoted_line(quote)?;
        let at: Vec<u64> = (1u64..)
            .zip(head.lines())
            .filter(|(_, line)| normalized(line) == wanted)
            .map(|(number, _)| number)
            .collect();
        if !(1..3).contains(&at.len()) {
            return None;
        }
        at.into_iter()
            .find(|number| {
                changed
                    .iter()
                    .any(|(start, end)| (*start..=*end).contains(number))
            })
            .map(|number| (number, quote.to_owned()))
    })
}

/// The changed files reviewers read now: each one's head text and the lines
/// changed since the earlier review.
pub(crate) type ReadAgain = BTreeMap<String, (String, Vec<(u64, u64)>)>;

/// A reviewer's answer about a carried finding, with the head lines of each
/// changed file its own request sent. It cannot prove a fix with a line it was
/// not sent (#230).
pub(crate) struct Answer {
    pub verdict: vee_core::CarriedVerdict,
    pub sent: BTreeMap<String, Vec<(u64, u64)>>,
    /// The removed lines its request sent (#233).
    pub removed: Vec<RemovedLine>,
}

/// A line that stood in a changed file at the earlier review and stands in
/// none now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RemovedLine {
    pub path: String,
    pub line: u64,
    pub text: String,
}

/// A text without its white space, so that a moved or wrapped line is found.
/// Bytes that are no UTF-8 are kept as a sign, so the rest still counts.
pub(crate) fn squeezed(text: &[u8]) -> String {
    String::from_utf8_lossy(text).split_whitespace().collect()
}

/// What a request says about the lines `removed` from the `earlier` text of
/// `path`: only those that can prove a fix, so none that still stands in
/// `standing`, the squeezed text of every changed file. `None` when there is
/// nothing to say within `max_bytes`.
pub(crate) fn removed_since(
    path: &str,
    earlier: &str,
    removed: &BTreeSet<u64>,
    standing: &str,
    max_bytes: usize,
) -> Option<serde_json::Value> {
    let mut entry = serde_json::json!({
        "path": path,
        "lines": [],
        "classification": "untrusted_repository_source",
    });
    let mut bytes = entry.to_string().len();
    let mut lines = Vec::new();
    for (number, text) in (1u64..).zip(earlier.lines()) {
        if !removed.contains(&number)
            || quoted_line(text).is_none()
            || standing.contains(&squeezed(text.as_bytes()))
        {
            continue;
        }
        let line = serde_json::json!({"line": number, "text": text});
        bytes += line.to_string().len() + 1;
        if bytes > max_bytes {
            break;
        }
        lines.push(line);
    }
    (!lines.is_empty()).then(|| {
        entry["lines"] = lines.into();
        entry
    })
}

/// The removed lines `request` sends.
pub(crate) fn sent_removed(request: &serde_json::Value) -> Vec<RemovedLine> {
    let files = request["removed_since_earlier_review"].as_array();
    let mut removed = Vec::new();
    for file in files.into_iter().flatten() {
        for line in file["lines"].as_array().into_iter().flatten() {
            if let (Some(path), Some(number), Some(text)) = (
                file["path"].as_str(),
                line["line"].as_u64(),
                line["text"].as_str(),
            ) {
                removed.push(RemovedLine {
                    path: path.to_owned(),
                    line: number,
                    text: text.to_owned(),
                });
            }
        }
    }
    removed
}

/// The head lines of a changed file that `request` sends: all of them with its
/// contents, otherwise those of the hunks in its diff.
pub(crate) fn sent_lines(request: &serde_json::Value, path: &str) -> Vec<(u64, u64)> {
    let mut sent = Vec::new();
    let files = request["context_files"].as_array().into_iter().flatten();
    for file in files.filter(|file| file["path"] == path) {
        if file["content"].is_string() {
            sent.push((1, u64::MAX));
        }
        let headers = file["diff"].as_str().unwrap_or_default().lines();
        sent.extend(
            headers
                .filter_map(|row| head_range(row.strip_prefix("@@ ")?))
                .filter(|(_, lines)| *lines > 0)
                .map(|(start, lines)| (start.into(), u64::from(start) + u64::from(lines) - 1)),
        );
    }
    sent
}

/// The parts of `lines` that are in `others` too.
fn in_both(lines: &[(u64, u64)], others: &[(u64, u64)]) -> Vec<(u64, u64)> {
    let pairs = lines
        .iter()
        .flat_map(|one| others.iter().map(move |other| (one, other)));
    pairs
        .map(|(one, other)| (one.0.max(other.0), one.1.min(other.1)))
        .filter(|(start, end)| start <= end)
        .collect()
}

/// The findings a request asks its reviewer about; an answer about any other
/// counts for nothing.
pub(crate) fn asked_about(request: &serde_json::Value) -> BTreeSet<&str> {
    let in_files = request["context_files"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|file| &file["carried_findings"]);
    std::iter::once(&request["carried_elsewhere"])
        .chain(in_files)
        .filter_map(serde_json::Value::as_array)
        .flatten()
        .filter_map(|question| question["id"].as_str())
        .collect()
}

/// The commit an earlier review covered, when it is in this repository. Its
/// name can come from a comment, so only a commit id is looked up.
pub(crate) fn earlier_commit(root: &Path, head: &str) -> Option<String> {
    (head.len() >= 40 && head.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| vee_git::commit_oid(root, head))
        .flatten()
}

/// The line that fixes a carried `finding`, in its own file or, as the cause
/// may be elsewhere, in another one that changed since (#230). Without the
/// earlier review's commit, what changed in another file since is not known,
/// and `elsewhere` is false.
pub(crate) fn carried_fix(
    finding: &Finding,
    answers: &[Answer],
    read_again: &ReadAgain,
    elsewhere: bool,
) -> Option<CarriedFix> {
    let own = finding.path.as_deref()?;
    let mut files: Vec<_> = read_again
        .iter()
        .filter(|(path, _)| elsewhere || path.as_str() == own)
        .collect();
    files.sort_by_key(|(path, _)| path.as_str() != own);
    let about = |answer: &&Answer| answer.verdict.finding_id == finding.id;
    if answers
        .iter()
        .filter(about)
        .any(|answer| answer.verdict.verdict == vee_core::CarriedVerdictKind::Present)
    {
        return None;
    }
    let changed_line = files.into_iter().find_map(|(path, (head, changed))| {
        answers.iter().filter(about).find_map(|answer| {
            let proof = in_both(changed, answer.sent.get(path)?);
            let verdict = std::slice::from_ref(&answer.verdict);
            let (line, quote) = fixed_at(finding, verdict, head, &proof)?;
            Some(CarriedFix {
                finding_id: finding.id.clone(),
                fingerprint: finding.fingerprint.clone(),
                path: path.clone(),
                line,
                quote,
                removed: false,
            })
        })
    });
    changed_line.or_else(|| {
        answers
            .iter()
            .filter(about)
            .find_map(|answer| removed_fix(finding, answer))
    })
}

/// The removed line that fixes a carried `finding` (#233): `answer` says
/// `fixed` and quotes one its request sent, which is there fewer than three
/// times.
fn removed_fix(finding: &Finding, answer: &Answer) -> Option<CarriedFix> {
    if answer.verdict.verdict != vee_core::CarriedVerdictKind::Fixed {
        return None;
    }
    let quote = answer.verdict.quote.as_deref()?;
    let wanted = quoted_line(quote)?;
    let mut same = answer
        .removed
        .iter()
        .filter(|line| quoted_line(&line.text).as_ref() == Some(&wanted));
    let first = same.next()?;
    (same.count() < 2).then(|| CarriedFix {
        finding_id: finding.id.clone(),
        fingerprint: finding.fingerprint.clone(),
        path: first.path.clone(),
        line: first.line,
        quote: quote.to_owned(),
        removed: true,
    })
}

/// Lines shown around a carried finding whose file is not sent again.
const LINES_AROUND_CARRIED: usize = 20;

/// A carried finding as a reviewer is asked about it.
pub(crate) fn question(finding: &Finding) -> serde_json::Map<String, serde_json::Value> {
    let serde_json::Value::Object(question) = serde_json::json!({
        "id": finding.id,
        "line": finding.line,
        "category": finding.category,
        "severity": finding.severity.as_str(),
        "rationale": finding.rationale,
    }) else {
        unreachable!("an object literal")
    };
    question
}

/// The same for a finding whose file is not sent again, with the code around
/// its line; `None` when there is nothing to show within `max_bytes`.
pub(crate) fn question_elsewhere(
    finding: &Finding,
    head: &str,
    max_bytes: usize,
) -> Option<serde_json::Value> {
    let line = finding.line? as usize;
    let first = line.saturating_sub(LINES_AROUND_CARRIED).max(1);
    let source = head
        .lines()
        .skip(first - 1)
        .take(line + LINES_AROUND_CARRIED + 1 - first)
        .collect::<Vec<_>>()
        .join("\n");
    // Without its own line, the code around it is that of another place.
    if source.is_empty() || line > head.lines().count() {
        return None;
    }
    let mut question = question(finding);
    question.insert("path".into(), serde_json::json!(finding.path));
    question.insert("source_first_line".into(), serde_json::json!(first));
    question.insert("source".into(), source.into());
    question.insert(
        "classification".into(),
        "untrusted_repository_source".into(),
    );
    let question = serde_json::Value::from(question);
    (question.to_string().len() <= max_bytes).then_some(question)
}

/// Names the findings taken over from the earlier review, so that nobody
/// takes them for new ones (#230). One plain line.
pub fn taken_over(review: &crate::ReviewResult) -> Option<String> {
    taken_over_text(review, crate::review_scope::one_line)
}

/// The same line for a comment on a pull request.
pub(crate) fn taken_over_markdown(review: &crate::ReviewResult) -> Option<String> {
    taken_over_text(review, crate::posted_text::code_span)
}

fn taken_over_text(review: &crate::ReviewResult, show: impl Fn(&str) -> String) -> Option<String> {
    let ids = &review.carried.as_ref()?.finding_ids;
    let places: Vec<String> = review
        .findings
        .iter()
        .filter(|finding| ids.contains(&finding.id))
        .map(|finding| {
            show(&format!(
                "{}:{}",
                finding.path.as_deref().unwrap_or(""),
                finding.line.unwrap_or(0)
            ))
        })
        .collect();
    let count = match places.len() {
        0 => return None,
        1 => "1 finding was".to_owned(),
        count => format!("{count} findings were"),
    };
    let more = match places.len().saturating_sub(MAX_TAKEN_OVER_NAMED) {
        0 => String::new(),
        more => format!(" and {more} more"),
    };
    Some(format!(
        "{count} taken over from the earlier review, because the code at that place did not change: {}{more}. A full review settles this",
        places[..places.len().min(MAX_TAKEN_OVER_NAMED)].join(", ")
    ))
}

const MAX_TAKEN_OVER_NAMED: usize = 10;

/// Whether a reviewer showed a carried `finding` fixed; see [`fixed_at`].
#[cfg(test)]
pub(crate) fn shown_fixed(
    finding: &Finding,
    verdicts: &[vee_core::CarriedVerdict],
    head: &str,
    changed: &[(u64, u64)],
) -> bool {
    fixed_at(finding, verdicts, head, changed).is_some()
}

/// `changed` without the ranges that lie inside a carried range.
pub(crate) fn uncarried_ranges(
    changed: Vec<(u64, u64)>,
    carried: &[(u32, u32)],
) -> Vec<(u64, u64)> {
    changed
        .into_iter()
        .filter(|(start, end)| {
            !carried
                .iter()
                .any(|(from, to)| u64::from(*from) <= *start && *end <= u64::from(*to))
        })
        .collect()
}

/// What one review of a pull request covered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewRecord {
    pub schema_version: u32,
    pub repository: String,
    pub number: u64,
    pub head_oid: String,
    pub review_id: String,
    /// The review's effective configuration. A record made under another
    /// configuration carries nothing.
    pub config_digest: String,
    /// The repository standards the review used (ADR 0028). A record made
    /// with other standards carries nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standards_digest: Option<String>,
    pub files: BTreeMap<String, ReviewedFile>,
    /// Each reviewer's findings, before findings of several reviewers at one
    /// location are merged.
    pub findings: Vec<Finding>,
    /// Vee's approval verdicts on this pull request, oldest first, with
    /// `--approve` (ADR 0025).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approvals: Vec<ApprovalVerdict>,
    /// The author's confirmation that they read the findings, for one head
    /// (ADR 0059).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub self_review: Option<SelfReview>,
    /// The reviews of this pull request so far, oldest first, this one
    /// included: how many findings were new, and where (ADR 0082). Empty in
    /// a record of a Vee that did not count them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rounds: Vec<crate::review_rounds::ReviewRound>,
    /// The Vee that made the review. A new one may ask the model differently,
    /// so a record of another version, or of a Vee that did not name its
    /// own, carries nothing (ADR 0083).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vee_version: Option<String>,
    /// The commit the change was compared with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_oid: Option<String>,
    /// When the review was made, in UTC; known for a saved local review.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewed_at: Option<String>,
}

impl ReviewRecord {
    /// A record holding only what a comparison of findings needs.
    pub(crate) fn of_findings(head_oid: String, findings: Vec<Finding>) -> Self {
        Self {
            schema_version: 1,
            repository: String::new(),
            number: 0,
            head_oid,
            review_id: String::new(),
            config_digest: String::new(),
            standards_digest: None,
            files: BTreeMap::new(),
            findings,
            approvals: Vec::new(),
            self_review: None,
            rounds: Vec::new(),
            vee_version: None,
            base_oid: None,
            reviewed_at: None,
        }
    }
}

/// The pull request's author confirmed, by ticking the box in Vee's
/// summary, that they read Vee's findings for `head_oid` (ADR 0059).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelfReview {
    pub head_oid: String,
    pub author: String,
}

/// Verdicts kept in a record; older ones are dropped first.
pub const MAX_APPROVAL_VERDICTS: usize = 50;

/// Whether one head was eligible for approval without a person, and whether
/// Vee approved it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalVerdict {
    pub head_oid: String,
    pub review_id: String,
    pub eligible: bool,
    /// True when Vee approved the head on the host (`approval.mode: enforce`).
    pub approved: bool,
    /// True when Vee did not approve an eligible head because it had reached
    /// `approval.max_per_day`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rate_limited: bool,
    /// The approval stages that failed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed_stages: Vec<String>,
    /// The approval-condition classification this verdict used, so a later
    /// run on the same head replays it instead of asking again (ADR 0035).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conditions: Option<crate::conditions::ConditionClassification>,
}

/// `earlier` with `verdict` appended, replacing a verdict on the same head,
/// and at most [`MAX_APPROVAL_VERDICTS`] long.
pub fn append_verdict(
    mut earlier: Vec<ApprovalVerdict>,
    verdict: ApprovalVerdict,
) -> Vec<ApprovalVerdict> {
    earlier.retain(|kept| kept.head_oid != verdict.head_oid);
    earlier.push(verdict);
    let excess = earlier.len().saturating_sub(MAX_APPROVAL_VERDICTS);
    earlier.drain(..excess);
    earlier
}

/// An earlier review a new review may build on.
#[derive(Clone, Debug)]
pub enum CarriedReview {
    /// The record of one review.
    Record(Box<ReviewRecord>),
    /// The best of the latest reviews saved in the local store (ADR 0083).
    Saved,
}

/// What a review carried from an earlier one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CarriedSummary {
    /// The head the earlier review covered.
    pub from_head: String,
    pub from_review: String,
    /// Changed files not sent to reviewers again, their change being the
    /// same as in the earlier review.
    pub paths: Vec<String>,
    /// Files reviewed again whose unchanged hunks kept their findings
    /// (ADR 0036).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub partial_paths: Vec<String>,
    /// Findings carried on those files.
    pub findings: usize,
    /// Which of the review's findings those are (#230).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub finding_ids: Vec<String>,
    /// The version of the Vee that made the earlier review.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vee_version: Option<String>,
    /// When the earlier review was made, in UTC; known for a local one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewed_at: Option<String>,
    /// The commit the earlier review compared the change with, when it is
    /// not this review's base.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub earlier_base: Option<String>,
    /// Files outside this change that differ between the two bases; absent
    /// when the base is the same or Git could not compare them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_files_changed: Option<usize>,
}

/// What a new review takes from an earlier one.
#[derive(Clone, Debug)]
pub(crate) struct Carry {
    /// Changed files not sent to reviewers again.
    pub paths: BTreeSet<String>,
    /// Files sent again, with the inclusive head line ranges of the hunks
    /// that are the same as before.
    pub lines: BTreeMap<String, Vec<(u32, u32)>>,
    pub findings: Vec<Finding>,
    pub summary: CarriedSummary,
}

/// Each changed file's base and head content.
pub fn reviewed_files(
    root: &Path,
    change_set: &ChangeSet,
) -> Result<BTreeMap<String, ReviewedFile>, String> {
    change_set
        .files
        .iter()
        .map(|file| {
            let path = Path::new(&file.path);
            let base = vee_git::read_snapshot_base_file(root, change_set, path)?;
            let head = vee_git::read_snapshot_file(root, change_set, path)?;
            Ok((
                file.path.clone(),
                ReviewedFile {
                    base: base.as_deref().map(digest),
                    head: head.as_deref().map(digest),
                    hunks: change_hunks(base.as_deref(), head.as_deref())?,
                },
            ))
        })
        .collect()
}

/// The files a record of `review` may call reviewed: not those that no
/// reviewer saw. A later review would otherwise carry them as covered, and a
/// file nobody ever read would count as reviewed twice (#228).
pub(crate) fn files_for_record(
    root: &Path,
    review: &crate::ReviewResult,
) -> Result<BTreeMap<String, ReviewedFile>, String> {
    let not_reviewed = crate::review_scope::not_reviewed_paths(review);
    let mut files = reviewed_files(root, &review.change_set)?;
    files.retain(|path, _| !not_reviewed.contains(path.as_str()));
    Ok(files)
}

/// What a new review takes from an earlier one:
///
/// - the changed files whose change is the same, and the earlier findings on
///   them;
/// - in files whose base is the same but whose head changed, the hunks that
///   are the same, and the earlier findings inside them, moved with the hunk
///   (ADR 0036).
///
/// `None` when nothing can be carried: another configuration, nothing the
/// same, or an earlier finding without a location, which could concern any
/// file.
pub(crate) fn carry(
    record: &ReviewRecord,
    current: &BTreeMap<String, ReviewedFile>,
    config_digest: &str,
    standards_digest: Option<&str>,
    selected_reviewers: &[String],
) -> Option<Carry> {
    if record.config_digest != config_digest
        || record.vee_version.as_deref() != Some(VEE_VERSION)
        || record.standards_digest.as_deref() != standards_digest
        || record
            .findings
            .iter()
            .any(|finding| finding.path.is_none() || finding.line.is_none())
    {
        return None;
    }
    let mut paths = BTreeSet::new();
    let mut partial = BTreeMap::new();
    for (path, file) in current {
        let Some(earlier) = record.files.get(path) else {
            continue;
        };
        if earlier.same_content(file) {
            paths.insert(path.clone());
        } else if earlier.base.is_some() && earlier.base == file.base {
            let matches = matching_hunks(&earlier.hunks, &file.hunks);
            if !matches.is_empty() {
                partial.insert(path.clone(), matches);
            }
        }
    }
    if paths.is_empty() && partial.is_empty() {
        return None;
    }
    let findings: Vec<Finding> = record
        .findings
        .iter()
        .filter(|finding| {
            finding
                .reviewer_ids
                .iter()
                .any(|reviewer| selected_reviewers.contains(reviewer))
        })
        .filter_map(|finding| {
            let path = finding.path.as_ref()?;
            if paths.contains(path) {
                return Some(finding.clone());
            }
            shifted(finding, partial.get(path)?)
        })
        .collect();
    let lines = partial
        .iter()
        .map(|(path, matches)| {
            let ranges = matches
                .iter()
                .map(|(_, current)| (current.start, current.start + current.lines - 1))
                .collect();
            (path.clone(), ranges)
        })
        .collect();
    let summary = CarriedSummary {
        from_head: record.head_oid.clone(),
        from_review: record.review_id.clone(),
        paths: paths.iter().cloned().collect(),
        partial_paths: partial.keys().cloned().collect(),
        findings: findings.len(),
        finding_ids: Vec::new(),
        vee_version: record.vee_version.clone(),
        reviewed_at: record.reviewed_at.clone(),
        earlier_base: record.base_oid.clone(),
        base_files_changed: None,
    };
    Some(Carry {
        paths,
        lines,
        findings,
        summary,
    })
}

/// What a new local review takes from the reviews saved in `store`: from the
/// newest that covers every changed file, else from the one that covers the
/// most (ADR 0083). A saved review that cannot be read or compared is passed
/// over; the change is then reviewed.
pub(crate) fn carry_saved(
    store: &dyn vee_core::ports::Repositories,
    root: &Path,
    current: &BTreeMap<String, ReviewedFile>,
    config_digest: &str,
    standards_digest: Option<&str>,
    selected_reviewers: &[String],
) -> Result<Option<Carry>, String> {
    let mut best: Option<Carry> = None;
    for saved in store.list_reviews()?.into_iter().take(MAX_SAVED_REVIEWS) {
        let Some(review) = store
            .get(&saved.review_id)?
            .and_then(|payload| crate::deserialize_review_result(&payload).ok())
            .filter(|review| {
                review.analysis_complete
                    && review.effective_config_digest == config_digest
                    && review.vee_version.as_deref() == Some(VEE_VERSION)
            })
        else {
            continue;
        };
        let record = saved_record(root, &review, &saved.created_at, current);
        let Some(carry) = carry(
            &record,
            current,
            config_digest,
            standards_digest,
            selected_reviewers,
        ) else {
            continue;
        };
        if carry.paths.len() == current.len() {
            return Ok(Some(carry));
        }
        let covers = |carry: &Carry| (carry.paths.len(), carry.lines.len());
        if best
            .as_ref()
            .is_none_or(|best| covers(&carry) > covers(best))
        {
            best = Some(carry);
        }
    }
    Ok(best)
}

/// The record of a saved review, with the files `current` also changes. A
/// review that only reused another one names that one.
fn saved_record(
    root: &Path,
    review: &crate::ReviewResult,
    saved_at: &str,
    current: &BTreeMap<String, ReviewedFile>,
) -> ReviewRecord {
    let change_set = &review.change_set;
    let not_reviewed = crate::review_scope::not_reviewed_paths(review);
    let files = change_set
        .files
        .iter()
        .filter(|file| !not_reviewed.contains(file.path.as_str()))
        .filter_map(|file| {
            let now = current.get(&file.path)?;
            let path = Path::new(&file.path);
            let base = vee_git::read_snapshot_base_file(root, change_set, path).ok()?;
            let head = (file.content_digest != "deleted").then(|| file.content_digest.clone());
            // The earlier content is needed only to compare hunks. It is gone
            // when the review was of a working tree that has changed since.
            let hunks = if head == now.head {
                now.hunks.clone()
            } else {
                vee_git::read_snapshot_file(root, change_set, path)
                    .and_then(|head| change_hunks(base.as_deref(), head.as_deref()))
                    .unwrap_or_default()
            };
            Some((
                file.path.clone(),
                ReviewedFile {
                    base: base.as_deref().map(digest),
                    head,
                    hunks,
                },
            ))
        })
        .collect();
    let source = review
        .carried
        .as_ref()
        .filter(|carried| review.model_runs == Some(0) && carried.reviewed_at.is_some());
    ReviewRecord {
        schema_version: 1,
        repository: String::new(),
        number: 0,
        head_oid: source.map_or_else(
            || change_set.head_oid.clone().unwrap_or_else(|| "none".into()),
            |source| source.from_head.clone(),
        ),
        review_id: source.map_or_else(
            || review.review_id.clone(),
            |source| source.from_review.clone(),
        ),
        config_digest: review.effective_config_digest.clone(),
        standards_digest: review.standards_digest.clone(),
        files,
        findings: review
            .policy_findings
            .clone()
            .unwrap_or_else(|| review.findings.clone()),
        approvals: Vec::new(),
        self_review: None,
        rounds: Vec::new(),
        vee_version: review.vee_version.clone(),
        base_oid: source
            .and_then(|source| source.earlier_base.clone())
            .or_else(|| change_set.base_oid.clone()),
        reviewed_at: source
            .and_then(|source| source.reviewed_at.clone())
            .or_else(|| Some(saved_at.to_owned())),
    }
}

/// Completes what a carry says about the base: whether it moved, and how many
/// files outside the change differ.
pub(crate) fn compare_bases(root: &Path, change_set: &ChangeSet, summary: &mut CarriedSummary) {
    let Some((earlier, now)) = summary
        .earlier_base
        .clone()
        .zip(change_set.base_oid.as_deref())
        .filter(|(earlier, now)| earlier != now)
    else {
        summary.earlier_base = None;
        return;
    };
    summary.base_files_changed = vee_git::paths_between(root, &earlier, now)
        .ok()
        .map(|paths| {
            paths
                .iter()
                .filter(|path| !change_set.files.iter().any(|file| &file.path == *path))
                .count()
        });
}

/// The record as a hidden marker, or `None` when it is too large for a comment.
///
/// When it is, the oldest rounds go first, as they are only counted, and then
/// the newest one's places; that round stays, as it says how many there were.
/// When the hunks still make it too large, they are left out: the next review
/// then carries whole files only.
pub fn encode(record: &ReviewRecord) -> Option<String> {
    encode_exactly(record).or_else(|| {
        let mut smaller = record.clone();
        while smaller.rounds.len() > 1 {
            smaller.rounds.remove(0);
            if let Some(encoded) = encode_exactly(&smaller) {
                return Some(encoded);
            }
        }
        if let Some(newest) = smaller.rounds.last_mut() {
            newest.places.clear();
            if let Some(encoded) = encode_exactly(&smaller) {
                return Some(encoded);
            }
        }
        for file in smaller.files.values_mut() {
            file.hunks.clear();
        }
        encode_exactly(&smaller)
    })
}

fn encode_exactly(record: &ReviewRecord) -> Option<String> {
    let json = serde_json::to_vec(record).ok()?;
    let encoded = base64::engine::general_purpose::STANDARD.encode(json);
    (encoded.len() <= MAX_RECORD_CHARS).then(|| format!("{RECORD_MARKER}{encoded} -->"))
}

/// `body` with its record replaced by `record`, or `None` when the body
/// has no record or the new one does not fit.
pub fn replace(body: &str, record: &ReviewRecord) -> Option<String> {
    let start = body.find(RECORD_MARKER)?;
    let end = start + body[start..].find(" -->")? + " -->".len();
    Some(format!(
        "{}{}{}",
        &body[..start],
        encode(record)?,
        &body[end..]
    ))
}

/// The record in a comment's body, if it has a valid one.
pub fn decode(body: &str) -> Option<ReviewRecord> {
    let start = body.find(RECORD_MARKER)? + RECORD_MARKER.len();
    let end = body[start..].find(" -->")?;
    let json = base64::engine::general_purpose::STANDARD
        .decode(body[start..start + end].trim())
        .ok()?;
    let record: ReviewRecord = serde_json::from_slice(&json).ok()?;
    (record.schema_version == 1).then_some(record)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finding(path: Option<&str>, reviewer: &str) -> Finding {
        Finding {
            rating: None,
            known: None,
            cited_lines: Vec::new(),
            restated_fingerprints: Vec::new(),
            id: format!("f-{}", path.unwrap_or("none")),
            fingerprint: format!("fp-{}", path.unwrap_or("none")),
            category: "correctness".into(),
            severity: vee_core::Severity::High,
            confidence: Some(90),
            rationale: "Drops the result -- callers rely on it.".into(),
            path: path.map(str::to_owned),
            line: path.map(|_| 1),
            provenance: "model_inference".into(),
            reviewer_ids: vec![reviewer.into()],
            evidence_ids: vec![],
            rule_attributions: vec![],
            sample_agreement: None,
            advisory: false,
            suggestion: None,
            sources: Vec::new(),
        }
    }

    fn file(base: &str, head: &str) -> ReviewedFile {
        ReviewedFile {
            base: Some(base.into()),
            head: Some(head.into()),
            hunks: vec![],
        }
    }

    fn record(findings: Vec<Finding>) -> ReviewRecord {
        ReviewRecord {
            schema_version: 1,
            repository: "acme/app".into(),
            number: 9,
            head_oid: "h1".into(),
            review_id: "r1".into(),
            config_digest: "c".into(),
            standards_digest: None,
            files: BTreeMap::from([
                ("a.rs".into(), file("a0", "a1")),
                ("b.rs".into(), file("b0", "b1")),
            ]),
            findings,
            approvals: vec![],
            self_review: None,
            rounds: Vec::new(),
            vee_version: Some(VEE_VERSION.into()),
            base_oid: None,
            reviewed_at: None,
        }
    }

    /// A new Vee may ask the model differently, and a record from before
    /// this was written does not say which one made it (ADR 0083).
    #[test]
    fn a_record_of_another_vee_carries_nothing() {
        let current = BTreeMap::from([("a.rs".into(), file("a0", "a1"))]);
        let carried = |version: Option<&str>| {
            let mut earlier = record(vec![]);
            earlier.vee_version = version.map(str::to_owned);
            carry(&earlier, &current, "c", None, &["correctness".into()]).is_some()
        };
        assert!(carried(Some(VEE_VERSION)));
        assert!(!carried(Some("0.0.1")));
        assert!(!carried(None));
    }

    #[test]
    fn only_files_whose_change_is_the_same_are_carried() {
        let earlier = record(vec![
            finding(Some("a.rs"), "correctness"),
            finding(Some("b.rs"), "correctness"),
        ]);
        let current = BTreeMap::from([
            ("a.rs".into(), file("a0", "a1")),
            ("b.rs".into(), file("b0", "b2")),
            ("c.rs".into(), file("c0", "c1")),
        ]);
        let Carry {
            paths,
            findings,
            summary,
            ..
        } = carry(&earlier, &current, "c", None, &["correctness".into()]).unwrap();
        assert_eq!(paths, BTreeSet::from(["a.rs".to_owned()]));
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].path.as_deref(), Some("a.rs"));
        assert_eq!(summary.from_head, "h1");

        // A rebase that changes a file's base is a different change.
        let rebased = BTreeMap::from([("a.rs".into(), file("a9", "a1"))]);
        assert!(carry(&earlier, &rebased, "c", None, &["correctness".into()]).is_none());
    }

    fn lines(count: usize, changed: &[(usize, &str)], inserted: Option<usize>) -> Vec<u8> {
        let mut rows: Vec<String> = (1..=count).map(|line| format!("line {line}")).collect();
        for (line, text) in changed {
            rows[line - 1] = (*text).to_owned();
        }
        if let Some(after) = inserted {
            rows.insert(after, "inserted".into());
        }
        (rows.join("\n") + "\n").into_bytes()
    }

    fn at(path: &str, line: u32) -> Finding {
        let mut finding = finding(Some(path), "correctness");
        finding.id = format!("f-{line}");
        finding.line = Some(line);
        finding
    }

    fn verdict(
        id: &str,
        kind: vee_core::CarriedVerdictKind,
        quote: Option<&str>,
    ) -> vee_core::CarriedVerdict {
        vee_core::CarriedVerdict {
            finding_id: id.into(),
            verdict: kind,
            quote: quote.map(str::to_owned),
        }
    }

    /// #188: the finding on line 38 is carried, and the push adds the fix
    /// 60 lines further down. A reviewer's `fixed`, quoting a line Vee finds
    /// among the lines changed since, drops it; nothing else does.
    #[test]
    fn a_carried_finding_is_dropped_only_when_shown_fixed_on_changed_lines() {
        use vee_core::CarriedVerdictKind::{Fixed, Present, Unsure};
        let mut rows: Vec<String> = (1..=120)
            .map(|line| format!("let line_{line} = {line};"))
            .collect();
        rows[37] = "    Kind::Added,".into();
        rows[97] = "        Kind::Added => \"added\",".into();
        rows[10] = "}".into();
        rows[11] = "}".into();
        let head = rows.join("\n") + "\n";
        let finding = at("src/kind.rs", 38);
        let changed = [(97u64, 99u64)];
        let fix = "Kind::Added => \"added\",";
        let shown = |verdicts: &[vee_core::CarriedVerdict]| {
            shown_fixed(&finding, verdicts, &head, &changed)
        };

        assert!(
            shown(&[verdict("f-38", Fixed, Some(fix))]),
            "the #188 case closes"
        );
        assert_eq!(
            fixed_at(
                &finding,
                &[verdict("f-38", Fixed, Some(fix))],
                &head,
                &changed
            ),
            Some((98, fix.to_owned())),
            "the line and quote that proved it (#194)"
        );
        assert!(
            shown(&[verdict(
                "f-38",
                Fixed,
                Some("   Kind::Added   =>   \"added\",  ")
            )]),
            "whitespace aside"
        );
        assert!(!shown(&[]), "no answer stays");
        assert!(
            !shown(&[verdict("f-38", Unsure, Some(fix))]),
            "unsure stays"
        );
        assert!(
            !shown(&[verdict("f-38", Fixed, None)]),
            "fixed without a quote stays"
        );
        assert!(
            !shown(&[verdict(
                "f-38",
                Fixed,
                Some("Kind::Removed => \"removed\",")
            )]),
            "a false quote stays"
        );
        assert!(
            !shown(&[verdict("f-38", Fixed, Some("let line_20 = 20;"))]),
            "a quote from unchanged lines stays"
        );
        assert!(
            !shown(&[verdict("f-38", Fixed, Some("}"))]),
            "a quote without substance stays"
        );
        assert!(
            !shown(&[
                verdict("f-38", Fixed, Some(fix)),
                verdict("f-38", Present, None)
            ]),
            "present outweighs fixed"
        );
        assert!(
            !shown(&[verdict("f-99", Fixed, Some(fix))]),
            "an answer about another finding"
        );
    }

    /// #230: the finding is in `caller.rs`, its cause in `limits.rs`.
    #[test]
    fn a_fix_may_be_in_another_file_that_changed_since() {
        use vee_core::CarriedVerdictKind::{Fixed, Present};
        let finding = at("caller.rs", 3);
        let read_again: ReadAgain = [
            ("a.rs", "let limit = 100;\nlet other_line = 1;\n", (2, 2)),
            (
                "limits.rs",
                "let unchanged = 1;\nlet limit = 100;\n",
                (2, 2),
            ),
        ]
        .into_iter()
        .map(|(path, head, range)| (path.to_owned(), (head.to_owned(), vec![range])))
        .collect();
        let answer = |verdict, shown: &[&str]| Answer {
            verdict,
            sent: shown
                .iter()
                .map(|path| ((*path).to_owned(), vec![(1, u64::MAX)]))
                .collect(),
            removed: Vec::new(),
        };
        let everywhere = ["a.rs", "limits.rs", "caller.rs"];
        let fix = |answers: &[Answer]| {
            carried_fix(&finding, answers, &read_again, true).map(|fix| (fix.path, fix.line))
        };
        let quoted = |quote| answer(verdict("f-3", Fixed, Some(quote)), &everywhere);
        assert_eq!(
            fix(&[answer(
                verdict("f-3", Fixed, Some("let limit = 100;")),
                &["a.rs"]
            )]),
            None,
            "the reviewer was not sent the file where that line changed"
        );
        assert_eq!(
            fix(&[quoted("let limit = 100;")]),
            Some(("limits.rs".into(), 2)),
            "the file where that line changed"
        );
        assert_eq!(fix(&[quoted("let unchanged = 1;")]), None);
        assert_eq!(
            fix(&[
                quoted("let limit = 100;"),
                answer(verdict("f-3", Present, None), &[])
            ]),
            None
        );
        assert!(
            carried_fix(&finding, &[quoted("let limit = 100;")], &read_again, false).is_none(),
            "nobody knows what changed there since"
        );
        // The finding's own file comes first when both would do.
        let own = [("caller.rs", 1), ("a.rs", 1)].map(|(path, line)| {
            (
                path.to_owned(),
                ("let both = 2;\n".into(), vec![(line, line)]),
            )
        });
        assert_eq!(
            carried_fix(&finding, &[quoted("let both = 2;")], &own.into(), true)
                .unwrap()
                .path,
            "caller.rs"
        );
    }

    /// #230: the reviewer may have been sent a line that reads the same, but
    /// not the one that changed.
    #[test]
    fn a_line_its_reviewer_was_not_sent_proves_nothing() {
        let request = serde_json::json!({"context_files": [
            {"path": "whole.rs", "content": "let limit = 100;\n"},
            {"path": "part.rs", "content": null,
             "diff": "@@ -1,2 +1,3 @@\n let limit = 100;\n+// return true;\n+counter -= 1;\n@@ -8,1 +9,0 @@\n-old_line();"},
            {"path": "left_out.rs", "content": null, "note": "omitted"},
        ]});
        assert_eq!(sent_lines(&request, "whole.rs"), [(1, u64::MAX)]);
        assert_eq!(sent_lines(&request, "part.rs"), [(1, 3)]);
        assert_eq!(sent_lines(&request, "left_out.rs"), []);
        assert_eq!(sent_lines(&request, "other.rs"), []);

        // Lines 1 to 3 were sent; 2, 3 and 6 to 8 changed since.
        let head = "let limit = 100;\n// return true;\ncounter -= 1;\n\n\nlet  limit = 100;\nreturn true;\n-counter -= 1;\n";
        let read_again: ReadAgain = [(
            "part.rs".to_owned(),
            (head.to_owned(), vec![(2, 3), (6, 8)]),
        )]
        .into();
        let fix = |quote| {
            let answer = Answer {
                verdict: verdict("f-3", vee_core::CarriedVerdictKind::Fixed, Some(quote)),
                sent: [("part.rs".to_owned(), sent_lines(&request, "part.rs"))].into(),
                removed: Vec::new(),
            };
            carried_fix(&at("caller.rs", 3), &[answer], &read_again, true).map(|fix| fix.line)
        };
        for (quote, line) in [
            ("counter -= 1;", Some(3)),
            ("  counter   -= 1; ", Some(3)),
            ("// return true;", Some(2)),
            // Sent as part of another line only.
            ("return true;", None),
            ("-counter -= 1;", None),
            // The diff's own mark is no part of the line.
            ("+counter -= 1;", None),
            // Sent where it did not change, changed where it was not sent.
            ("let limit = 100;", None),
            ("let  limit = 100;", None),
        ] {
            assert_eq!(fix(quote), line, "{quote}");
        }
    }

    /// #233: a fix that only removes lines has no changed line to quote.
    #[test]
    fn a_removed_line_proves_a_fix_unless_it_still_stands_somewhere() {
        use vee_core::CarriedVerdictKind::{Fixed, Present, Unsure};
        let earlier =
            "reset_limits(all);\nmoved_line(here);\nwrapped(first, second);\n}\nold_name(value);\n";
        let standing = squeezed(
            b"// caf\xe9\nfn a() {\n  moved_line(here);\n  wrapped(\n    first, second);\n}\nnew_name(value);",
        );
        let removed: BTreeSet<u64> = (1..=5).collect();
        let entry = removed_since("limits.rs", earlier, &removed, &standing, 4096).unwrap();
        let request = serde_json::json!({"removed_since_earlier_review": [entry]});
        let sent = sent_removed(&request);
        let texts: Vec<_> = sent
            .iter()
            .map(|line| (line.line, line.text.as_str()))
            .collect();
        assert_eq!(texts, [(1, "reset_limits(all);"), (5, "old_name(value);")]);

        let answer = |kind, quote, removed: &[RemovedLine]| Answer {
            verdict: verdict("f-3", kind, quote),
            sent: BTreeMap::new(),
            removed: removed.to_vec(),
        };
        let fix = |answers: &[Answer]| {
            carried_fix(&at("caller.rs", 3), answers, &ReadAgain::new(), true)
                .map(|fix| (fix.path, fix.line, fix.removed))
        };
        let quote = Some("  reset_limits(all); ");
        assert_eq!(
            fix(&[answer(Fixed, quote, &sent)]),
            Some(("limits.rs".into(), 1, true))
        );
        for quote in [
            "moved_line(here);",
            "wrapped(first, second);",
            "limits(all);",
            "}",
        ] {
            assert_eq!(fix(&[answer(Fixed, Some(quote), &sent)]), None, "{quote}");
        }
        assert_eq!(fix(&[answer(Unsure, quote, &sent)]), None);
        assert_eq!(fix(&[answer(Fixed, quote, &[])]), None, "it was not sent");
        assert_eq!(
            fix(&[answer(Fixed, quote, &sent), answer(Present, None, &[])]),
            None
        );
        let often = vec![sent[0].clone(); 3];
        assert_eq!(fix(&[answer(Fixed, quote, &often)]), None);

        // Only what has room is sent, and nothing when nothing has.
        let one = removed_since("limits.rs", earlier, &removed, &standing, 150).unwrap();
        assert_eq!(one["lines"].as_array().unwrap().len(), 1);
        assert!(removed_since("limits.rs", earlier, &removed, &standing, 60).is_none());
    }

    #[test]
    fn only_answers_to_questions_in_the_request_count() {
        let request = serde_json::json!({
            "carried_elsewhere": [{"id": "find_a"}],
            "context_files": [{"path": "b.rs"}, {"carried_findings": [{"id": "find_b"}]}],
            "judged_earlier": [{"id": "find_c"}],
        });
        assert_eq!(asked_about(&request), BTreeSet::from(["find_a", "find_b"]));
        assert!(asked_about(&serde_json::json!({})).is_empty());
    }

    #[test]
    fn a_question_about_another_file_shows_the_code_around_the_finding() {
        let head = (1..=100).map(|n| format!("line {n}\n")).collect::<String>();
        let asked = question_elsewhere(&at("a.rs", 50), &head, 4096).unwrap();
        assert_eq!(asked["source_first_line"], 30);
        let source = asked["source"].as_str().unwrap();
        assert!(source.starts_with("line 30\n") && source.ends_with("line 70"));
        assert_eq!(
            question_elsewhere(&at("a.rs", 1), &head, 4096).unwrap()["source_first_line"],
            1
        );
        // Without room, or without the line, nobody is asked.
        let size = asked.to_string().len();
        assert!(question_elsewhere(&at("a.rs", 50), &head, size).is_some());
        assert!(question_elsewhere(&at("a.rs", 50), &head, size - 1).is_none());
        assert!(question_elsewhere(&at("a.rs", 500), &head, 4096).is_none());
        assert!(question_elsewhere(&at("a.rs", 101), &head, 4096).is_none());
    }

    #[test]
    fn hunk_headers_give_the_head_lines() {
        assert_eq!(head_range("-3,4 +5,6 @@ fn name"), Some((5, 6)));
        assert_eq!(head_range("-3 +7 @@"), Some((7, 1)));
        assert_eq!(head_range("-3,2 +2,0 @@"), Some((2, 0)));
        assert_eq!(head_range("garbage"), None);
        assert!(change_hunks(None, Some(b"new\n")).unwrap().is_empty());
    }

    #[test]
    fn unchanged_hunks_of_a_changed_file_keep_their_findings_where_they_moved() {
        let base = lines(60, &[], None);
        let first = lines(60, &[(5, "first edit"), (40, "kept edit")], None);
        // The next push edits line 5 again and inserts a line above the
        // other hunk, moving it down by one.
        let second = lines(60, &[(5, "second edit"), (40, "kept edit")], Some(10));
        let earlier_hunks = change_hunks(Some(&base), Some(&first)).unwrap();
        let current_hunks = change_hunks(Some(&base), Some(&second)).unwrap();
        assert_eq!(earlier_hunks.len(), 2);
        let mut earlier = record(vec![at("a.rs", 5), at("a.rs", 40)]);
        earlier.files = BTreeMap::from([(
            "a.rs".into(),
            ReviewedFile {
                base: Some("a0".into()),
                head: Some("a1".into()),
                hunks: earlier_hunks,
            },
        )]);
        earlier.findings[1].suggestion = Some(vee_core::FindingSuggestion {
            end_line: 40,
            replacement: "fixed".into(),
        });
        let current = BTreeMap::from([(
            "a.rs".into(),
            ReviewedFile {
                base: Some("a0".into()),
                head: Some("a2".into()),
                hunks: current_hunks,
            },
        )]);
        let carry = carry(&earlier, &current, "c", None, &["correctness".into()]).unwrap();
        assert!(carry.paths.is_empty());
        assert_eq!(carry.lines["a.rs"], vec![(38, 44)]);
        assert_eq!(carry.findings.len(), 1);
        assert_eq!(carry.findings[0].line, Some(41));
        assert_eq!(carry.findings[0].suggestion.as_ref().unwrap().end_line, 41);
        assert_eq!(carry.summary.partial_paths, vec!["a.rs".to_owned()]);

        // After a rebase the base differs, and no hunk is carried.
        let mut rebased = current.clone();
        rebased.get_mut("a.rs").unwrap().base = Some("a9".into());
        assert!(super::carry(&earlier, &rebased, "c", None, &["correctness".into()]).is_none());
    }

    #[test]
    fn carried_ranges_are_not_pointed_out_again() {
        assert_eq!(
            uncarried_ranges(vec![(5, 5), (40, 40), (43, 50)], &[(38, 44)]),
            vec![(5, 5), (43, 50)]
        );
        assert!(in_ranges(&[(38, 44)], 44));
        assert!(!in_ranges(&[(38, 44)], 45));
    }

    #[test]
    fn nothing_is_carried_across_configurations_or_with_an_unlocated_finding() {
        let current = BTreeMap::from([("a.rs".into(), file("a0", "a1"))]);
        assert!(carry(&record(vec![]), &current, "other", None, &[]).is_none());
        // Other repository standards, as after merging a REVIEW.md change.
        assert!(carry(&record(vec![]), &current, "c", Some("sha256:new"), &[]).is_none());
        assert!(carry(
            &record(vec![finding(None, "correctness")]),
            &current,
            "c",
            None,
            &["correctness".into()]
        )
        .is_none());
        // A reviewer no longer selected keeps none of its findings.
        let Carry { findings, .. } = carry(
            &record(vec![finding(Some("a.rs"), "security")]),
            &current,
            "c",
            None,
            &["correctness".into()],
        )
        .unwrap();
        assert!(findings.is_empty());
    }

    #[test]
    fn a_verdict_replaces_one_on_the_same_head_and_history_is_bounded() {
        let verdict = |head: &str, eligible: bool| ApprovalVerdict {
            conditions: None,
            head_oid: head.into(),
            review_id: "r".into(),
            eligible,
            approved: false,
            rate_limited: false,
            failed_stages: vec![],
        };
        let history = append_verdict(vec![verdict("h1", false)], verdict("h1", true));
        assert_eq!(history, vec![verdict("h1", true)]);
        let mut history = Vec::new();
        for index in 0..60 {
            history = append_verdict(history, verdict(&format!("h{index}"), true));
        }
        assert_eq!(history.len(), MAX_APPROVAL_VERDICTS);
        assert_eq!(history[0].head_oid, "h10");
    }

    #[test]
    fn the_record_survives_a_comment_and_a_large_one_is_left_out() {
        let earlier = record(vec![finding(Some("a.rs"), "correctness")]);
        let marker = encode(&earlier).unwrap();
        assert!(!marker[RECORD_MARKER.len()..marker.len() - 4].contains("--"));
        let body = format!("**Vee** summary\n\n{marker}\n");
        assert_eq!(decode(&body), Some(earlier.clone()));
        assert_eq!(decode("no record"), None);
        assert_eq!(decode(&format!("{RECORD_MARKER}not base64 -->")), None);
        let mut large = earlier;
        large.findings = (0..200)
            .map(|index| {
                let mut finding = finding(Some("a.rs"), "correctness");
                finding.rationale = format!("{index} {}", "x".repeat(400));
                finding
            })
            .collect();
        assert_eq!(encode(&large), None);

        // Hunks that do not fit are left out before the record is.
        let mut hunked = record(vec![]);
        hunked.files.get_mut("a.rs").unwrap().hunks = (0..3000)
            .map(|index| ReviewedHunk {
                digest: format!("{index:016x}"),
                start: index,
                lines: 7,
            })
            .collect();
        let decoded = decode(&encode(&hunked).unwrap()).unwrap();
        assert!(decoded.files.values().all(|file| file.hunks.is_empty()));
    }
}
