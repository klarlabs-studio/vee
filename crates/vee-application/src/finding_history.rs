//! How earlier findings like a new one were handled in this repository.
//!
//! A finding's history counts the earlier findings in its category that
//! people accepted (confirmed, actionable, resolved or verified) or rejected
//! (false positive, not actionable or refuted). It tells the reader how
//! often this kind of finding held up here; it never reaches the gate.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use vee_core::{Finding, FindingFeedback, FindingFeedbackLabel, FindingRecord, FindingStatus};

/// Fewest accepted or rejected earlier findings for a relevance.
pub const MIN_HANDLED_FINDINGS: usize = 3;

/// How often findings like this one held up here.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Relevance {
    /// At least two thirds of the handled findings were accepted.
    High,
    Medium,
    /// At most one third of the handled findings were accepted.
    Low,
    /// Fewer than [`MIN_HANDLED_FINDINGS`] were handled.
    Unknown,
}

impl Relevance {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
            Self::Unknown => "unknown",
        }
    }
}

/// Earlier findings in one finding's category, by how people handled them.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FindingHistory {
    pub category: String,
    /// Earlier findings in the category, handled or not.
    pub earlier: usize,
    pub accepted: usize,
    pub rejected: usize,
    pub relevance: Relevance,
}

/// What a person's handling of a finding says: `Some(true)` accepted,
/// `Some(false)` rejected, `None` not handled. Explicit feedback wins over
/// the status, and the newest feedback over older feedback.
fn outcome(record: &FindingRecord, feedback: &[&FindingFeedback]) -> Option<bool> {
    if let Some(latest) = feedback
        .iter()
        .max_by(|a, b| (&a.created_at, &a.feedback_id).cmp(&(&b.created_at, &b.feedback_id)))
    {
        return Some(matches!(
            latest.label,
            FindingFeedbackLabel::Confirmed | FindingFeedbackLabel::Actionable
        ));
    }
    match record.status {
        FindingStatus::Resolved | FindingStatus::Verified => Some(true),
        FindingStatus::Refuted => Some(false),
        FindingStatus::Open | FindingStatus::Waived => None,
    }
}

fn category_key(category: &str) -> String {
    category.trim().to_lowercase()
}

fn relevance(accepted: usize, rejected: usize) -> Relevance {
    let handled = accepted + rejected;
    if handled < MIN_HANDLED_FINDINGS {
        Relevance::Unknown
    } else if accepted * 3 >= handled * 2 {
        Relevance::High
    } else if accepted * 3 <= handled {
        Relevance::Low
    } else {
        Relevance::Medium
    }
}

/// Vee's findings on earlier pull requests, by category: how many there
/// were, and how many people accepted and rejected.
pub type PullRequestOutcomes = BTreeMap<String, (usize, usize, usize)>;

/// What people did with Vee's threads on closed pull requests (ADR 0031):
/// a dismissal or thumbs-down rejects a finding, a fix or thumbs-up accepts
/// it, and a finding that got both counts as neither.
pub fn pull_request_outcomes(
    feedback: &crate::pr_feedback::PullRequestFeedback,
) -> PullRequestOutcomes {
    use crate::pr_feedback::Signal;
    let mut by_finding = BTreeMap::<(&str, &str), (String, bool, bool)>::new();
    for label in &feedback.labels {
        let entry = by_finding
            .entry((
                label.pull_request.repository.full_name.as_str(),
                label.fingerprint.as_str(),
            ))
            .or_insert_with(|| (category_key(&label.category), false, false));
        match label.signal {
            Signal::Fixed | Signal::ThumbsUp => entry.1 = true,
            Signal::Dismissed | Signal::ThumbsDown => entry.2 = true,
            Signal::Remembered => {}
        }
    }
    let mut outcomes = PullRequestOutcomes::new();
    for (category, accepted, rejected) in by_finding.into_values() {
        let counts = outcomes.entry(category).or_default();
        counts.0 += 1;
        match (accepted, rejected) {
            (true, false) => counts.1 += 1,
            (false, true) => counts.2 += 1,
            _ => {}
        }
    }
    outcomes
}

/// The history of each of `findings`, by finding ID, from the `earlier`
/// findings and the `feedback` people gave here, and the outcomes of Vee's
/// threads on earlier pull requests. A finding's own earlier record counts
/// too: the same finding dismissed before is relevant to it.
pub fn history_for(
    findings: &[Finding],
    earlier: &[FindingRecord],
    feedback: &[FindingFeedback],
    from_pull_requests: &PullRequestOutcomes,
) -> BTreeMap<String, FindingHistory> {
    let mut feedback_by_finding = BTreeMap::<&str, Vec<&FindingFeedback>>::new();
    for item in feedback {
        feedback_by_finding
            .entry(item.finding_id.as_str())
            .or_default()
            .push(item);
    }
    let mut by_category = from_pull_requests.clone();
    for record in earlier {
        let counts = by_category
            .entry(category_key(&record.finding.category))
            .or_default();
        counts.0 += 1;
        let given = feedback_by_finding
            .get(record.finding.id.as_str())
            .map(Vec::as_slice)
            .unwrap_or_default();
        match outcome(record, given) {
            Some(true) => counts.1 += 1,
            Some(false) => counts.2 += 1,
            None => {}
        }
    }
    findings
        .iter()
        .map(|finding| {
            let (earlier, accepted, rejected) = by_category
                .get(&category_key(&finding.category))
                .copied()
                .unwrap_or_default();
            (
                finding.id.clone(),
                FindingHistory {
                    category: finding.category.trim().to_owned(),
                    earlier,
                    accepted,
                    rejected,
                    relevance: relevance(accepted, rejected),
                },
            )
        })
        .collect()
}

/// One line for a finding's thread, or `None` before anything was handled.
pub fn history_line(history: &FindingHistory) -> Option<String> {
    let handled = history.accepted + history.rejected;
    (handled > 0).then(|| {
        format!(
            "History here: {} of {handled} earlier `{}` findings people handled were accepted (relevance: {}). This does not affect the gate.",
            history.accepted,
            history.category,
            history.relevance.as_str()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use vee_core::Severity;

    fn finding(id: &str, category: &str) -> Finding {
        Finding {
            rating: None,
            known: None,
            cited_lines: Vec::new(),
            restated_fingerprints: Vec::new(),
            id: id.into(),
            fingerprint: format!("sha256:{id}"),
            category: category.into(),
            severity: Severity::High,
            confidence: Some(90),
            rationale: "why".into(),
            path: Some("src/lib.rs".into()),
            line: Some(1),
            provenance: "test".into(),
            reviewer_ids: vec![],
            evidence_ids: vec![],
            rule_attributions: vec![],
            sample_agreement: None,
            advisory: false,
            suggestion: None,
            sources: Vec::new(),
        }
    }

    fn record(id: &str, category: &str, status: FindingStatus) -> FindingRecord {
        FindingRecord {
            finding: finding(id, category),
            assessments: vec![],
            status,
            status_reason: None,
            occurrence_count: 1,
            first_seen: "2026-12-01T00:00:00Z".into(),
            last_seen: "2026-12-01T00:00:00Z".into(),
            occurrences: vec![],
        }
    }

    fn feedback(id: &str, finding: &str, label: FindingFeedbackLabel, at: &str) -> FindingFeedback {
        FindingFeedback {
            schema_version: 1,
            feedback_id: id.into(),
            finding_id: finding.into(),
            snapshot_id: "s".into(),
            label,
            reason: "r".into(),
            reviewer: "dev".into(),
            source: Default::default(),
            duplicate_of: None,
            created_at: at.into(),
        }
    }

    #[test]
    fn a_category_people_mostly_rejected_has_low_relevance() {
        let earlier = vec![
            record("a", "Style", FindingStatus::Refuted),
            record("b", "style", FindingStatus::Open),
            record("c", "style", FindingStatus::Open),
            record("d", "style", FindingStatus::Resolved),
            record("e", "style", FindingStatus::Open),
            record("x", "security", FindingStatus::Resolved),
        ];
        let given = vec![
            feedback(
                "1",
                "b",
                FindingFeedbackLabel::FalsePositive,
                "2026-12-01T00:00:00Z",
            ),
            // The newest feedback wins: c was first confirmed, then rejected.
            feedback(
                "2",
                "c",
                FindingFeedbackLabel::Confirmed,
                "2026-12-01T00:00:00Z",
            ),
            feedback(
                "3",
                "c",
                FindingFeedbackLabel::NotActionable,
                "2026-12-02T00:00:00Z",
            ),
        ];
        let history = history_for(
            &[finding("new", " style ")],
            &earlier,
            &given,
            &PullRequestOutcomes::new(),
        );
        assert_eq!(
            history["new"],
            FindingHistory {
                category: "style".into(),
                earlier: 5,
                accepted: 1,
                rejected: 3,
                relevance: Relevance::Low,
            }
        );
        let line = history_line(&history["new"]).unwrap();
        assert!(line.contains("1 of 4 earlier `style` findings"), "{line}");
        assert!(line.contains("does not affect the gate"), "{line}");
    }

    #[test]
    fn pull_requests_add_what_people_did_with_vees_threads() {
        use crate::pr_feedback::{PullRequestFeedback, Signal, WeakLabel};
        let pull_request = vee_hosting::PullRequestRef {
            repository: vee_hosting::RepositoryRef {
                host: "github.com".into(),
                full_name: "acme/app".into(),
            },
            number: 3,
        };
        let weak = |fingerprint: &str, signal: Signal, category: &str| WeakLabel {
            label_id: format!("{fingerprint}-{}", signal.as_str()),
            signal,
            label: signal.label(),
            category: category.into(),
            fingerprint: fingerprint.into(),
            finding_id: fingerprint.into(),
            snapshot_id: "s".into(),
            pull_request: pull_request.clone(),
            thread_comment_id: fingerprint.into(),
            author: None,
            reason: String::new(),
        };
        let feedback = PullRequestFeedback {
            pull_requests_read: 1,
            threads: Vec::new(),
            pull_requests: Vec::new(),
            labels: vec![
                weak("a", Signal::Dismissed, "Style"),
                weak("a", Signal::ThumbsDown, "style"),
                weak("b", Signal::Fixed, "style"),
                // Disputed: someone liked it and someone did not.
                weak("c", Signal::ThumbsUp, "style"),
                weak("c", Signal::ThumbsDown, "style"),
                weak("d", Signal::ThumbsUp, "security"),
            ],
            remembered: vec![],
        };
        let outcomes = pull_request_outcomes(&feedback);
        assert_eq!(outcomes["style"], (3, 1, 1));
        assert_eq!(outcomes["security"], (1, 1, 0));

        let earlier = vec![record("x", "style", FindingStatus::Refuted)];
        let history = history_for(&[finding("new", "style")], &earlier, &[], &outcomes);
        assert_eq!(
            (
                history["new"].earlier,
                history["new"].accepted,
                history["new"].rejected
            ),
            (4, 1, 2)
        );
        assert_eq!(history["new"].relevance, Relevance::Low);
    }

    #[test]
    fn relevance_needs_three_handled_findings() {
        assert_eq!(relevance(2, 0), Relevance::Unknown);
        assert_eq!(relevance(2, 1), Relevance::High);
        assert_eq!(relevance(1, 1), Relevance::Unknown);
        assert_eq!(relevance(2, 2), Relevance::Medium);
        assert_eq!(relevance(1, 2), Relevance::Low);
        let history = history_for(
            &[finding("new", "naming")],
            &[],
            &[],
            &PullRequestOutcomes::new(),
        );
        assert_eq!(history["new"].relevance, Relevance::Unknown);
        assert_eq!(history_line(&history["new"]), None);
    }
}
