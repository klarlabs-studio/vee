//! Findings held back by a dismissal given earlier on the same pull request
//! (#169): the same complaint about code a person already judged, raised
//! again at another line of the same function after an unrelated edit.
//!
//! A finding is held back only when all of these hold:
//! - it is medium or below and does not block; high and critical findings
//!   are held back only by their exact fingerprint, as before;
//! - a standing dismissal, given on a known head, dismissed a finding of the
//!   same category in the same file and the same function;
//! - the line that dismissed finding named is still in that function,
//!   unchanged: the code the person judged is still there;
//! - the lines the new finding names are unchanged since the head the
//!   dismissal was given on. A finding on new or changed lines comes back.
//!
//! Everything earlier comes from Vee's own record on the pull request. A
//! missing, unreadable or foreign record holds nothing back, and neither
//! does a record whose dismissed finding no longer matches its source.

use crate::incremental::ReviewRecord;
use crate::pr_commands::PullRequestDismissal;
use std::collections::BTreeSet;
use vee_core::{decision_covers, Finding, Severity};

/// The pull request's own title and description, as its author wrote them,
/// for the reviewer's prompt (#169). Untrusted text.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct PullRequestText {
    pub title: String,
    pub body: String,
}

/// A finding a person on the pull request dismissed, with their reason,
/// for the reviewer's prompt (#169). The reason is untrusted text.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct JudgedEarlier {
    pub finding_id: String,
    pub category: String,
    pub path: Option<String>,
    pub line: Option<u32>,
    pub reason: String,
}

/// What people on the pull request judged earlier: each standing dismissal
/// whose finding is in Vee's record of the last review.
pub(crate) fn judged_earlier(
    dismissals: &[PullRequestDismissal],
    earlier: Option<&ReviewRecord>,
) -> Vec<JudgedEarlier> {
    let Some(earlier) = earlier else {
        return Vec::new();
    };
    dismissals
        .iter()
        .filter_map(|dismissal| {
            let finding = earlier
                .findings
                .iter()
                .find(|finding| finding.fingerprint == dismissal.fingerprint)?;
            Some(JudgedEarlier {
                finding_id: dismissal.finding_id.clone(),
                category: finding.category.clone(),
                path: finding.path.clone(),
                line: finding.line,
                reason: dismissal.reason.clone(),
            })
        })
        .collect()
}

/// A finding held back, and the dismissal it leans on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldBack {
    pub finding: Finding,
    pub dismissed_finding_id: String,
    pub dismissed_by: String,
    pub reason: String,
}

/// What this needs of the repository: a file at a commit, and which of its
/// lines at `to` are new or changed since `from`. `None` when either is
/// unavailable, which holds nothing back.
pub(crate) trait SourceHistory {
    fn file_at(&self, oid: &str, path: &str) -> Option<String>;
    fn changed_lines(&self, from: &str, to: &str, path: &str) -> Option<BTreeSet<u32>>;
}

/// The findings of a review held back by standing dismissals. `findings`
/// are the review's findings at `head_oid`, `blocking` the IDs of those that
/// block, and `earlier` Vee's record of the last review on the pull request.
pub(crate) fn held_back(
    source: &dyn SourceHistory,
    findings: &[Finding],
    blocking: &[String],
    dismissals: &[PullRequestDismissal],
    earlier: Option<&ReviewRecord>,
    head_oid: &str,
    same_wording: u8,
) -> Vec<HeldBack> {
    let Some(earlier) = earlier else {
        return Vec::new();
    };
    let judged: Vec<Judged> = dismissals
        .iter()
        .filter_map(|dismissal| Judged::resolve(source, dismissal, earlier))
        .collect();
    if judged.is_empty() {
        return Vec::new();
    }
    // Findings a dismissal of their own already covers are left out of the
    // publication; holding them back would list them twice.
    let exactly_dismissed = |finding: &Finding| {
        dismissals.iter().any(|dismissal| {
            dismissal.fingerprint == finding.fingerprint
                && decision_covers(&dismissal.decided, finding, same_wording).is_some()
        })
    };
    findings
        .iter()
        .filter(|finding| {
            matches!(
                finding.severity,
                Severity::Medium | Severity::Low | Severity::Info
            ) && !blocking.contains(&finding.id)
                && !exactly_dismissed(finding)
        })
        .filter_map(|finding| {
            // The same code and category is not yet the same complaint (#237).
            let judged = judged.iter().find(|judged| {
                decision_covers(&judged.dismissal.decided, finding, same_wording).is_some()
                    && judged.holds_back(source, finding, head_oid)
            })?;
            Some(HeldBack {
                finding: finding.clone(),
                dismissed_finding_id: judged.dismissal.finding_id.clone(),
                dismissed_by: judged.dismissal.author.clone(),
                reason: judged.dismissal.reason.clone(),
            })
        })
        .collect()
}

/// A dismissal resolved against the record: what the person judged, where.
struct Judged<'a> {
    dismissal: &'a PullRequestDismissal,
    dismissal_head: String,
    category: String,
    path: String,
    function: String,
    /// The dismissed line's text, whitespace-normalized.
    judged_line: String,
}

impl<'a> Judged<'a> {
    fn resolve(
        source: &dyn SourceHistory,
        dismissal: &'a PullRequestDismissal,
        earlier: &ReviewRecord,
    ) -> Option<Self> {
        let dismissal_head = dismissal.head_oid.clone()?;
        let dismissed = earlier
            .findings
            .iter()
            .find(|finding| finding.fingerprint == dismissal.fingerprint)?;
        let path = dismissed.path.clone()?;
        let line = dismissed.line?;
        let text = source.file_at(&earlier.head_oid, &path)?;
        let judged_line = normalized(text.lines().nth(line.checked_sub(1)? as usize)?);
        // The record must agree with its source: the fingerprint is made
        // from this very line, so a damaged record matches nothing.
        if judged_line.is_empty()
            || vee_core::fingerprint(&dismissed.category, Some(&path), &judged_line)
                != dismissal.fingerprint
        {
            return None;
        }
        let (function, _, _) = enclosing_function(&path, &text, line)?;
        Some(Self {
            dismissal,
            dismissal_head,
            category: dismissed.category.trim().to_lowercase(),
            path,
            function,
            judged_line,
        })
    }

    fn holds_back(&self, source: &dyn SourceHistory, finding: &Finding, head_oid: &str) -> bool {
        let (Some(path), Some(line)) = (finding.path.as_deref(), finding.line) else {
            return false;
        };
        if path != self.path || finding.category.trim().to_lowercase() != self.category {
            return false;
        }
        let Some(text) = source.file_at(head_oid, path) else {
            return false;
        };
        let Some((function, start, end)) = enclosing_function(path, &text, line) else {
            return false;
        };
        if function != self.function {
            return false;
        }
        // The code the person judged is still in the function, unchanged.
        let still_judged = text
            .lines()
            .skip(start - 1)
            .take(end + 1 - start)
            .any(|candidate| normalized(candidate) == self.judged_line);
        if !still_judged {
            return false;
        }
        // The lines the new finding names are unchanged since the dismissal.
        source
            .changed_lines(&self.dismissal_head, head_oid, path)
            .is_some_and(|changed| !changed.contains(&line))
    }
}

fn normalized(line: &str) -> String {
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The top-level declaration enclosing 1-based `line` of `text`: its name
/// and its first and last line, the last being the line before the next
/// declaration.
pub(crate) fn enclosing_function(
    path: &str,
    text: &str,
    line: u32,
) -> Option<(String, usize, usize)> {
    let line = line as usize;
    let count = text.lines().count();
    let declarations = crate::impact::declaration_lines(path, text);
    let index = declarations
        .iter()
        .rposition(|(declared, _)| *declared < line)?;
    let (declared, symbol) = &declarations[index];
    let end = declarations.get(index + 1).map_or(count, |(next, _)| *next);
    Some((symbol.clone(), declared + 1, end))
}

/// The repository's own history, through Git.
pub(crate) struct GitHistory<'a> {
    pub root: &'a std::path::Path,
}

impl SourceHistory for GitHistory<'_> {
    fn file_at(&self, oid: &str, path: &str) -> Option<String> {
        vee_git::validate_revision(oid).ok()?;
        let bytes = vee_git::read_tree_file(self.root, oid, std::path::Path::new(path))
            .ok()
            .flatten()?;
        String::from_utf8(bytes).ok()
    }

    fn changed_lines(&self, from: &str, to: &str, path: &str) -> Option<BTreeSet<u32>> {
        vee_git::validate_revision(from).ok()?;
        vee_git::validate_revision(to).ok()?;
        vee_git::changed_new_lines(self.root, from, to, std::path::Path::new(path)).ok()
    }
}

/// The summary's section listing what was held back, each collapsed with its
/// severity, line, first sentence and the dismissal it leans on. The
/// dismissal's reason is text from the pull request, so it is neutralized.
pub(crate) fn summary_section(held_back: &[HeldBack]) -> Option<String> {
    if held_back.is_empty() {
        return None;
    }
    let mut text = format!(
        "<details><summary>{} finding(s) held back by earlier dismissals</summary>\n\nThe same kind of finding, in the same function as one a person dismissed, on lines unchanged since. Reply on the dismissal if one of these is a different defect.\n",
        held_back.len()
    );
    for item in held_back {
        let finding = &item.finding;
        let first_sentence = finding
            .rationale
            .split_inclusive(". ")
            .next()
            .unwrap_or(&finding.rationale)
            .trim();
        // The path and the finding ID come from the pull request: one code
        // span each, on one line, so neither can reach Vee's record below.
        let location = format!(
            "{}:{}",
            finding.path.as_deref().unwrap_or(""),
            finding.line.unwrap_or(0)
        );
        text.push_str(&format!(
            "\n- **{}** {}: {} (leans on the dismissal of {} by {}: {})",
            finding.severity.as_str(),
            crate::posted_text::code_span(&location),
            crate::posted_text::neutralize(first_sentence),
            crate::posted_text::code_span(&item.dismissed_finding_id),
            crate::posted_text::neutralize(&item.dismissed_by),
            crate::posted_text::neutralize(&item.reason),
        ));
    }
    text.push_str("\n\n</details>");
    Some(text)
}

/// Keep a reviewer's claim that the base has the same defect only when the
/// line it quotes is a line of substance in the base version of the
/// finding's file: at least eight characters with a letter or digit, and
/// found there fewer than three times. The reviewer reads the untrusted
/// diff, so a planted comment can prompt the claim; a line any file has
/// proves nothing. Drop the claim otherwise (#169).
pub(crate) fn verify_in_base_claims(
    root: &std::path::Path,
    change_set: &vee_core::ChangeSet,
    findings: &mut [Finding],
) {
    for finding in findings {
        let Some(vee_core::KnownFinding::InBase { quote }) = &finding.known else {
            continue;
        };
        let wanted = normalized(quote);
        let substantial = wanted.chars().count() >= 8 && wanted.chars().any(char::is_alphanumeric);
        let in_base = substantial
            && finding.path.as_deref().is_some_and(|path| {
                vee_git::read_snapshot_base_file(root, change_set, std::path::Path::new(path))
                    .ok()
                    .flatten()
                    .and_then(|bytes| String::from_utf8(bytes).ok())
                    .is_some_and(|base| {
                        let times = base
                            .lines()
                            .filter(|line| normalized(line) == wanted)
                            .count();
                        (1..3).contains(&times)
                    })
            });
        if !in_base {
            finding.known = None;
        }
    }
}

/// The findings the base branch has too, as Vee verified: medium or lower
/// and not blocking, so they open no thread (#169).
pub(crate) fn in_base(findings: &[Finding], blocking: &[String]) -> Vec<Finding> {
    findings
        .iter()
        .filter(|finding| {
            matches!(
                finding.severity,
                Severity::Medium | Severity::Low | Severity::Info
            ) && !blocking.contains(&finding.id)
                && matches!(finding.known, Some(vee_core::KnownFinding::InBase { .. }))
        })
        .cloned()
        .collect()
}

/// The summary's section listing the findings the base has too, collapsed,
/// each with the base line it quotes (#169).
pub(crate) fn in_base_section(findings: &[Finding]) -> Option<String> {
    if findings.is_empty() {
        return None;
    }
    let mut text = format!(
        "<details><summary>{} finding(s) the base branch has too</summary>\n\nThe same defect is in the base version of the file, so this change did not bring it. Medium or lower and not blocking, so they open no thread.\n",
        findings.len()
    );
    for finding in findings {
        let Some(vee_core::KnownFinding::InBase { quote }) = &finding.known else {
            continue;
        };
        let first_sentence = finding
            .rationale
            .split_inclusive(". ")
            .next()
            .unwrap_or(&finding.rationale)
            .trim();
        let location = format!(
            "{}:{}",
            finding.path.as_deref().unwrap_or(""),
            finding.line.unwrap_or(0)
        );
        text.push_str(&format!(
            "\n- **{}** {}: {} (in the base: {})",
            finding.severity.as_str(),
            crate::posted_text::code_span(&location),
            crate::posted_text::neutralize(first_sentence),
            crate::posted_text::code_span(quote),
        ));
    }
    text.push_str("\n\n</details>");
    Some(text)
}

/// The findings the pull request's own text names as known limits (#169):
/// a reviewer marked them `stated_limit`, and the words it quotes are in the
/// title or description. The text is untrusted, so it only moves a finding
/// of medium or lower that does not block to its own list; a blocking,
/// high or critical finding opens its thread whatever the text says.
pub(crate) fn stated_limits(
    findings: &[Finding],
    blocking: &[String],
    text: Option<&PullRequestText>,
) -> Vec<Finding> {
    let Some(text) = text else {
        return Vec::new();
    };
    let stated = normalized(&format!("{}\n{}", text.title, text.body)).to_lowercase();
    findings
        .iter()
        .filter(|finding| {
            matches!(
                finding.severity,
                Severity::Medium | Severity::Low | Severity::Info
            ) && !blocking.contains(&finding.id)
                && matches!(
                    &finding.known,
                    Some(vee_core::KnownFinding::StatedLimit { quote })
                        if normalized(quote).chars().count() >= 8
                            && stated.contains(&normalized(quote).to_lowercase())
                )
        })
        .cloned()
        .collect()
}

/// The summary's section listing the findings the pull request names as
/// known limits, collapsed, each with the words it quotes (#169).
pub(crate) fn stated_limits_section(findings: &[Finding]) -> Option<String> {
    if findings.is_empty() {
        return None;
    }
    let mut text = format!(
        "<details><summary>{} finding(s) the pull request names as known limits</summary>\n\nMedium or lower and not blocking, so they open no thread. The quoted words are the pull request's own.\n",
        findings.len()
    );
    for finding in findings {
        let Some(vee_core::KnownFinding::StatedLimit { quote }) = &finding.known else {
            continue;
        };
        let first_sentence = finding
            .rationale
            .split_inclusive(". ")
            .next()
            .unwrap_or(&finding.rationale)
            .trim();
        let location = format!(
            "{}:{}",
            finding.path.as_deref().unwrap_or(""),
            finding.line.unwrap_or(0)
        );
        text.push_str(&format!(
            "\n- **{}** {}: {} (stated: {})",
            finding.severity.as_str(),
            crate::posted_text::code_span(&location),
            crate::posted_text::neutralize(first_sentence),
            crate::posted_text::code_span(quote),
        ));
    }
    text.push_str("\n\n</details>");
    Some(text)
}

/// The findings that open no thread because their confidence is below
/// `min_thread_confidence` (#169): medium or lower, not blocking, with a
/// stated confidence under the threshold. High and critical findings, and a
/// finding without a confidence, always open a thread.
pub(crate) fn below_thread_confidence(
    findings: &[Finding],
    blocking: &[String],
    min_thread_confidence: Option<u8>,
) -> Vec<Finding> {
    let Some(threshold) = min_thread_confidence else {
        return Vec::new();
    };
    findings
        .iter()
        .filter(|finding| {
            matches!(
                finding.severity,
                Severity::Medium | Severity::Low | Severity::Info
            ) && !blocking.contains(&finding.id)
                && finding
                    .confidence
                    .is_some_and(|confidence| confidence < threshold)
        })
        .cloned()
        .collect()
}

/// `hosting.min_thread_confidence` from the `.vee.yaml` of the trusted base
/// commit, never the pull request's own; unset when it cannot be read.
pub(crate) fn base_min_thread_confidence(root: &std::path::Path, base_oid: &str) -> Option<u8> {
    base_hosting_number(root, base_oid, "min_thread_confidence").filter(|value| *value <= 100)
}

/// `hosting.narrow_claim_after_rounds` from the base commit, as above; the
/// default when it is unset, unreadable or out of range.
pub(crate) fn base_narrow_claim_after_rounds(root: &std::path::Path, base_oid: &str) -> u8 {
    base_hosting_number(root, base_oid, "narrow_claim_after_rounds")
        .filter(|value| vee_core::narrow_claim_rounds_are_valid(*value))
        .unwrap_or(vee_core::DEFAULT_NARROW_CLAIM_AFTER_ROUNDS)
}

fn base_hosting_number(root: &std::path::Path, base_oid: &str, key: &str) -> Option<u8> {
    vee_git::validate_revision(base_oid).ok()?;
    let bytes = vee_git::read_tree_file(root, base_oid, std::path::Path::new(".vee.yaml"))
        .ok()
        .flatten()?;
    let config: serde_yaml::Value = serde_yaml::from_slice(&bytes).ok()?;
    let value = config.get("hosting")?.get(key)?.as_u64()?;
    u8::try_from(value).ok()
}

/// The summary's section listing the findings that opened no thread for
/// their low confidence, collapsed, with their count (#169).
pub(crate) fn below_confidence_section(findings: &[Finding], threshold: u8) -> Option<String> {
    if findings.is_empty() {
        return None;
    }
    let mut text = format!(
        "<details><summary>{} finding(s) below the thread confidence of {threshold}</summary>\n\nMedium or lower, not blocking, and less confident than `hosting.min_thread_confidence` on the base branch, so they open no thread.\n",
        findings.len()
    );
    for finding in findings {
        let first_sentence = finding
            .rationale
            .split_inclusive(". ")
            .next()
            .unwrap_or(&finding.rationale)
            .trim();
        let location = format!(
            "{}:{}",
            finding.path.as_deref().unwrap_or(""),
            finding.line.unwrap_or(0)
        );
        text.push_str(&format!(
            "\n- **{}** {} ({}% confident): {}",
            finding.severity.as_str(),
            crate::posted_text::code_span(&location),
            finding.confidence.unwrap_or(0),
            crate::posted_text::neutralize(first_sentence),
        ));
    }
    text.push_str("\n\n</details>");
    Some(text)
}

#[cfg(test)]
#[path = "tests/held_back.rs"]
mod tests;
