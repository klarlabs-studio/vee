//! Views for governance documents: standards, rule guidance, ownership,
//! policy packs and acceptance traceability.

use crate::tone;
use crate::view::{summary, Cell, Span, Style, ToView, Tone, View};
use crate::views::serde_name;
use crate::views::verification::verification_status;
use crate::views::work::feedback_label;
use vee_application::acceptance::AcceptanceReport;
use vee_application::operations::RuleApprovalList;
use vee_application::ownership::OwnershipReport;
use vee_application::packs::{PackList, PackSummary};
use vee_application::rule_candidates::{
    CandidateReport, EffectivenessWindow, RuleCandidate, RuleEffectivenessReport,
};
use vee_application::rule_mining::MiningReport;
use vee_application::standards::StandardsReport;
use vee_core::{RuleApproval, RuleApprovalStatus};

const SUMMARY_WIDTH: usize = 56;

/// A "Limitations" section listing each limitation, or nothing when there are none.
pub(crate) fn limitations_view(limitations: &[String]) -> View {
    if limitations.is_empty() {
        return View::new();
    }
    View::new()
        .section("Limitations")
        .list(limitations.iter().map(Cell::plain).collect())
}

/// An observed rate as a percentage, or `n/a` when no eligible labels exist.
pub(crate) fn rate(rate: Option<f64>) -> String {
    rate.map_or_else(|| "n/a".to_owned(), |rate| format!("{:.1}%", rate * 100.0))
}

impl ToView for StandardsReport {
    fn to_view(&self) -> View {
        let title = match &self.target_path {
            Some(path) => format!("Applicable standards for {path}"),
            None => "Applicable standards".to_owned(),
        };
        let mut view = View::new()
            .title(title, None)
            .section(format!("Sources ({})", self.sources.len()));
        if self.sources.is_empty() {
            view = view.paragraph(Cell::muted("No standards found."));
        } else {
            view = view.table(
                &[
                    "Source",
                    "Kind",
                    "Precedence",
                    "Scope",
                    "Content",
                    "Integrity",
                ],
                self.sources
                    .iter()
                    .map(|source| {
                        vec![
                            Cell::code(&source.path),
                            Cell::plain(&source.kind),
                            Cell::plain(source.precedence.to_string()),
                            Cell::plain(&source.scope),
                            if source.truncated {
                                Cell::badge(Tone::Warning, "truncated")
                            } else {
                                Cell::plain("complete")
                            },
                            Cell::plain(&source.integrity),
                        ]
                    })
                    .collect(),
            );
        }
        for conflict in &self.potential_conflicts {
            view = view.note(Tone::Warning, format!("Potential conflict: {conflict}"));
        }
        view.extend(limitations_view(&self.limitations))
    }
}

impl ToView for CandidateReport {
    fn to_view(&self) -> View {
        let mut view = View::new()
            .title(format!("Rule candidates ({})", self.candidates.len()), None)
            .fields(vec![
                (
                    "Disputed findings excluded".into(),
                    Cell::plain(self.disputed_findings_excluded.to_string()),
                ),
                (
                    "Disputed comments excluded".into(),
                    Cell::plain(self.disputed_external_comments_excluded.to_string()),
                ),
                (
                    "Feedback without saved finding".into(),
                    Cell::plain(self.feedback_without_saved_finding.to_string()),
                ),
            ]);
        if self.truncated {
            view = view.note(
                Tone::Warning,
                "The feedback history was truncated; candidates may be missing.",
            );
        }
        if self.candidates.is_empty() {
            view = view.paragraph(Cell::muted(
                "No repeated feedback patterns qualify as rule candidates.",
            ));
        } else {
            view = view
                .table(
                    &[
                        "Candidate",
                        "Sources",
                        "Category",
                        "Label",
                        "Source kind",
                        "Approval",
                        "Suggestion",
                    ],
                    self.candidates
                        .iter()
                        .map(|candidate| {
                            vec![
                                Cell::id(&candidate.candidate_id),
                                Cell::plain(format!(
                                    "{} distinct ({} events)",
                                    candidate.feedback_count, candidate.feedback_event_count
                                )),
                                Cell::plain(&candidate.category),
                                Cell::plain(serde_name(&candidate.feedback_label)),
                                Cell::plain(&candidate.source_kind),
                                tone::status_text(&candidate.approval_status),
                                Cell::plain(summary(&candidate.suggestion, SUMMARY_WIDTH)),
                            ]
                        })
                        .collect(),
                )
                .section("Suggestions");
            for candidate in &self.candidates {
                view = view
                    .paragraph(
                        Cell::id(&candidate.candidate_id)
                            .then(Span::new(&candidate.suggestion, Style::Plain)),
                    )
                    .paragraph(
                        Cell::muted("evidence digest")
                            .then(Span::new(&candidate.evidence_digest, Style::Id)),
                    );
            }
        }
        if let Some(pull_requests) = &self.pull_requests {
            let signals = pull_requests
                .weak_labels
                .iter()
                .map(|(signal, count)| format!("{count} {}", signal.replace('_', " ")))
                .collect::<Vec<_>>()
                .join(", ");
            view = view
                .section(format!(
                    "Weak candidates from pull requests ({})",
                    self.weak_candidates.len()
                ))
                .fields(vec![
                    (
                        "Read".into(),
                        Cell::plain(format!(
                            "{} closed pull requests of {}",
                            pull_requests.pull_requests_read, pull_requests.repository
                        )),
                    ),
                    (
                        "Signals".into(),
                        if signals.is_empty() {
                            Cell::muted("none")
                        } else {
                            Cell::plain(signals)
                        },
                    ),
                    (
                        "Disputed findings excluded".into(),
                        Cell::plain(pull_requests.disputed_findings_excluded.to_string()),
                    ),
                ]);
            for candidate in &self.weak_candidates {
                view = candidate_with_evidence(view, candidate);
            }
        }
        if !self.mined_candidates.is_empty() {
            view = view.section(format!(
                "Mined from merged pull requests ({})",
                self.mined_candidates.len()
            ));
            for candidate in &self.mined_candidates {
                view = candidate_with_evidence(view, candidate);
            }
        }
        view = view.extend(limitations_view(&self.limitations)).note(
            Tone::Info,
            "Suggestions require human review and are not active policy.",
        );
        if let Some(first) = self.candidates.first().or(self.mined_candidates.first()) {
            view = view.next_action(
                format!(
                    "vee rules approve {} --evidence-digest {} --scope <path> --instruction <guidance> --approver <name> --reason <why>",
                    first.candidate_id, first.evidence_digest
                ),
                "approve_rule_candidate",
                serde_json::json!({
                    "candidate_id": first.candidate_id,
                    "evidence_digest": first.evidence_digest,
                    "scope": "<path>",
                    "instruction": "<guidance>",
                    "approver": "<name>",
                    "reason": "<why>",
                }),
            );
        }
        view
    }
}

impl ToView for MiningReport {
    fn to_view(&self) -> View {
        let mut view = View::new()
            .title(
                format!(
                    "Rules mined from {} ({})",
                    self.repository,
                    self.rules.len()
                ),
                None,
            )
            .fields(vec![
                (
                    "Read".into(),
                    Cell::plain(format!(
                        "{} closed pull requests, {} merged",
                        self.pull_requests_read, self.merged_pull_requests_read
                    )),
                ),
                (
                    "Review comments sent".into(),
                    Cell::plain(self.comments_sent.to_string()),
                ),
                (
                    "Model".into(),
                    Cell::plain(format!(
                        "{} reviewer{}",
                        self.reviewer_id,
                        self.model
                            .as_deref()
                            .map(|model| format!(" ({model})"))
                            .unwrap_or_default()
                    )),
                ),
                (
                    "Team instructions".into(),
                    if self.instructions_digest.is_some() {
                        Cell::plain("used")
                    } else {
                        Cell::muted("none")
                    },
                ),
                (
                    "Proposals dropped".into(),
                    Cell::plain(self.rules_dropped.to_string()),
                ),
            ]);
        if self.truncated {
            view = view.note(
                Tone::Warning,
                "Some review comments were left out to stay within the bounds; mine fewer pull requests to read them all.",
            );
        }
        let candidates = self.candidates();
        if candidates.is_empty() {
            view = view.paragraph(Cell::muted(
                "No convention was asked for on at least two pull requests.",
            ));
        }
        for candidate in &candidates {
            view = candidate_with_evidence(view, candidate);
        }
        view = view.note(
            Tone::Info,
            "Mined rules are proposals: they never affect the gate until a person approves them.",
        );
        if let Some(first) = candidates.first() {
            view = view.next_action(
                format!(
                    "vee rules approve {} --evidence-digest {} --scope <path> --instruction <guidance> --approver <name> --reason <why>",
                    first.candidate_id, first.evidence_digest
                ),
                "approve_rule_candidate",
                serde_json::json!({
                    "candidate_id": first.candidate_id,
                    "evidence_digest": first.evidence_digest,
                    "scope": "<path>",
                    "instruction": "<guidance>",
                    "approver": "<name>",
                    "reason": "<why>",
                }),
            );
        }
        view
    }
}

/// A candidate's suggestion, the comments or signals it rests on, and its
/// evidence digest.
fn candidate_with_evidence(view: View, candidate: &RuleCandidate) -> View {
    view.paragraph(
        Cell::id(&candidate.candidate_id).then(Span::new(&candidate.suggestion, Style::Plain)),
    )
    .list(
        candidate
            .feedback
            .iter()
            .map(|example| {
                let place = example
                    .pull_request
                    .as_ref()
                    .map(|pull| format!("#{}", pull.number))
                    .unwrap_or_default();
                let mut cell =
                    Cell::plain(format!("{} {place}", example.source_kind.replace('_', " ")));
                if !example.reviewer.is_empty() {
                    cell = cell.then(Span::new(format!("by {}", example.reviewer), Style::Muted));
                }
                if !example.reason.is_empty() {
                    cell = cell.then(Span::new(
                        format!("“{}”", summary(&example.reason, SUMMARY_WIDTH)),
                        Style::Plain,
                    ));
                }
                cell
            })
            .collect(),
    )
    .paragraph(
        Cell::muted("evidence digest").then(Span::new(&candidate.evidence_digest, Style::Id)),
    )
}

fn approval_status(status: &str) -> Cell {
    let tone = match status {
        "active" => Tone::Success,
        "expired" => Tone::Warning,
        _ => Tone::Neutral,
    };
    Cell::badge(tone, status)
}

fn before_after(
    baseline: &EffectivenessWindow,
    later: &EffectivenessWindow,
    value: impl Fn(&EffectivenessWindow) -> String,
) -> Cell {
    Cell::plain(format!("{} → {}", value(baseline), value(later)))
}

impl ToView for RuleEffectivenessReport {
    fn to_view(&self) -> View {
        let mut view = View::new().title(
            format!("Rule effectiveness ({})", self.approvals.len()),
            None,
        );
        if self.approvals.is_empty() {
            return view
                .paragraph(Cell::muted("No rule approvals to evaluate."))
                .extend(limitations_view(&self.limitations))
                .next_action(
                    "vee rules candidates",
                    "list_rule_candidates",
                    serde_json::json!({}),
                );
        }
        view = view
            .table(
                &[
                    "Approval",
                    "Version",
                    "Status",
                    "Accuracy labels",
                    "False-positive rate",
                    "Actionability labels",
                    "Not-actionable rate",
                ],
                self.approvals
                    .iter()
                    .map(|item| {
                        let (before, after) = (&item.baseline, &item.after_activation);
                        vec![
                            Cell::id(&item.approval_id),
                            Cell::plain(format!("v{}", item.version)),
                            approval_status(&item.status),
                            before_after(before, after, |window| {
                                window.accuracy_denominator.to_string()
                            }),
                            before_after(before, after, |window| rate(window.false_positive_rate)),
                            before_after(before, after, |window| {
                                window.actionability_denominator.to_string()
                            }),
                            before_after(before, after, |window| rate(window.not_actionable_rate)),
                        ]
                    })
                    .collect(),
            )
            .paragraph(Cell::muted(
                "Each column reads baseline → after activation.",
            ));
        let disputed: Vec<Cell> = self
            .approvals
            .iter()
            .filter(|item| {
                item.baseline.disputed_occurrences + item.after_activation.disputed_occurrences > 0
            })
            .map(|item| {
                Cell::id(&item.approval_id).then(Span::new(
                    format!(
                        "{} → {} disputed occurrences excluded",
                        item.baseline.disputed_occurrences,
                        item.after_activation.disputed_occurrences
                    ),
                    Style::Plain,
                ))
            })
            .collect();
        if !disputed.is_empty() {
            view = view.section("Disputed feedback").list(disputed);
        }
        view.extend(limitations_view(&self.limitations)).note(
            Tone::Info,
            "Observational comparison only; it does not establish that guidance caused an outcome.",
        )
    }
}

impl ToView for OwnershipReport {
    fn to_view(&self) -> View {
        let mut view = View::new()
            .title(
                format!("Owners ({} paths)", self.results.len()),
                Some(if self.coverage_complete {
                    Cell::badge(Tone::Success, "complete")
                } else {
                    Cell::badge(Tone::Warning, "incomplete")
                }),
            )
            .fields(vec![
                (
                    "Ownership rules".into(),
                    match &self.codeowners_path {
                        Some(path) => Cell::code(path).then(Span::new(
                            self.codeowners_digest.as_deref().unwrap_or("no digest"),
                            Style::Id,
                        )),
                        None => Cell::muted("none found"),
                    },
                ),
                ("Repository".into(), Cell::code(&self.repository_root)),
                ("Report digest".into(), Cell::id(&self.digest)),
            ]);
        if self.advisory_only {
            view = view.note(
                Tone::Info,
                "Advisory only: ownership is routing context, not authorization or gate approval.",
            );
        }
        if self.results.is_empty() {
            view = view.paragraph(Cell::muted("No paths resolved."));
        } else {
            view = view.table(
                &["Path", "Status", "Owners", "Rule"],
                self.results
                    .iter()
                    .map(|result| {
                        let rule = match (&result.matching_pattern, result.matching_rule_line) {
                            (Some(pattern), Some(line)) => Cell::code(pattern)
                                .then(Span::new(format!("line {line}"), Style::Muted)),
                            (Some(pattern), None) => Cell::code(pattern),
                            (None, _) => Cell::muted("no matching rule"),
                        };
                        vec![
                            Cell::code(&result.path),
                            tone::status_text(&result.status),
                            if result.owners.is_empty() {
                                Cell::muted("none")
                            } else {
                                Cell::plain(result.owners.join(", "))
                            },
                            rule,
                        ]
                    })
                    .collect(),
            );
        }
        view.extend(limitations_view(&self.limitations))
    }
}

fn pack_status(status: &str) -> Cell {
    let tone = match status {
        "ok" => Tone::Success,
        "changed" => Tone::Warning,
        "invalid" => Tone::Danger,
        _ => Tone::Neutral,
    };
    Cell::badge(tone, status)
}

impl ToView for PackList {
    fn to_view(&self) -> View {
        let mismatched = self.packs.iter().filter(|pack| pack.status != "ok").count();
        let badge = match (self.packs.is_empty(), mismatched) {
            (true, _) => None,
            (false, 0) => Some(Cell::badge(Tone::Success, "all match their pins")),
            (false, count) => Some(Cell::badge(
                Tone::Danger,
                format!("{count} differ from their pins"),
            )),
        };
        let mut view = View::new().title(format!("Pinned packs ({})", self.packs.len()), badge);
        if self.packs.is_empty() {
            return view.paragraph(Cell::muted("No packs are pinned in .vee.yaml."));
        }
        view = view.table(
            &["Status", "Pack", "Path", "Provider", "Pinned digest"],
            self.packs
                .iter()
                .map(|pack| {
                    let name = match &pack.name {
                        Some(name) => Cell::strong(name),
                        None => Cell::muted("unknown"),
                    };
                    vec![
                        pack_status(&pack.status),
                        name.then(match &pack.version {
                            Some(version) => Span::new(version, Style::Plain),
                            None => Span::new("?", Style::Muted),
                        }),
                        Cell::code(&pack.path),
                        Cell::plain(&pack.provider),
                        Cell::id(&pack.pinned_digest),
                    ]
                })
                .collect(),
        );
        for pack in &self.packs {
            if let Some(problem) = &pack.problem {
                let tone = if pack.status == "invalid" {
                    Tone::Danger
                } else {
                    Tone::Warning
                };
                view = view.note(
                    tone,
                    Cell::code(&pack.path).then(Span::new(problem, Style::Plain)),
                );
            }
        }
        if mismatched > 0 {
            view = view
                .paragraph(Cell::muted(
                    "Configuration loading fails until a human re-pins each changed or invalid pack.",
                ))
                .next_step("vee packs add <pack-directory> --replace");
        }
        view
    }
}

impl ToView for AcceptanceReport {
    fn to_view(&self) -> View {
        let mut view = View::new()
            .title(
                format!("Acceptance traceability for review {}", self.review_id),
                None,
            )
            .fields(vec![
                ("Snapshot".into(), Cell::code(&self.snapshot_id)),
                (
                    "Work item".into(),
                    match &self.work_item {
                        Some(item) => {
                            Cell::code(&item.url).then(Span::new(&item.content_digest, Style::Id))
                        }
                        None => Cell::muted("none"),
                    },
                ),
                (
                    "Changed paths".into(),
                    Cell::plain(self.changed_paths.len().to_string()),
                ),
                (
                    "Impact snapshot".into(),
                    self.impact_snapshot_id
                        .clone()
                        .map(Cell::code)
                        .unwrap_or_default(),
                ),
                (
                    "Impact coverage".into(),
                    match self.impact_coverage_complete {
                        Some(true) => Cell::badge(Tone::Success, "complete"),
                        Some(false) => Cell::badge(Tone::Warning, "incomplete"),
                        None => Cell::default(),
                    },
                ),
            ])
            .section(format!("Criteria ({})", self.criteria.len()));
        if self.criteria.is_empty() {
            view = view.paragraph(Cell::muted(
                "No supported acceptance criteria were extracted.",
            ));
        } else {
            view = view.table(
                &["Criterion", "Line", "Status", "Paths", "Tests", "Text"],
                self.criteria
                    .iter()
                    .map(|criterion| {
                        vec![
                            Cell::id(&criterion.id),
                            Cell::plain(criterion.source_line.to_string()),
                            tone::status_text(&criterion.status),
                            Cell::plain(criterion.candidate_changed_paths.len().to_string()),
                            Cell::plain(criterion.candidate_test_references.len().to_string()),
                            Cell::plain(summary(&criterion.text, SUMMARY_WIDTH)),
                        ]
                    })
                    .collect(),
            );
            for criterion in &self.criteria {
                view = view
                    .section(format!("Criterion {}", criterion.id))
                    .paragraph(Cell::plain(&criterion.text));
                let mut evidence: Vec<Cell> = criterion
                    .candidate_changed_paths
                    .iter()
                    .map(|path| Cell::muted("changed").then(Span::new(path, Style::Code)))
                    .collect();
                evidence.extend(criterion.candidate_test_references.iter().map(|reference| {
                    Cell::muted("likely test")
                        .then(Span::new(
                            format!("{}:{}", reference.test_path, reference.evidence_line),
                            Style::Code,
                        ))
                        .then(Span::new(
                            format!(
                                "{} for {} ({})",
                                reference.symbol, reference.changed_path, reference.certainty
                            ),
                            Style::Plain,
                        ))
                }));
                view = if evidence.is_empty() {
                    view.paragraph(Cell::muted("No candidate changed paths."))
                } else {
                    view.list(evidence)
                };
            }
        }
        view = view.section(format!(
            "Snapshot-bound verification runs ({})",
            self.verification_runs.len()
        ));
        if self.verification_runs.is_empty() {
            view = view.paragraph(Cell::muted(
                "No verification runs recorded for this snapshot.",
            ));
        } else {
            view = view.table(
                &["Run", "Profile", "Status", "Targets"],
                self.verification_runs
                    .iter()
                    .map(|run| {
                        vec![
                            Cell::id(&run.run_id),
                            Cell::plain(&run.profile_id),
                            verification_status(run.status),
                            if run.targets.is_empty() {
                                Cell::muted("none")
                            } else {
                                Cell::code(run.targets.join(", "))
                            },
                        ]
                    })
                    .collect(),
            );
        }
        if !self.impact_analyzers.is_empty() {
            view = view.section("Impact analyzers").table(
                &["Analyzer", "Version", "Status"],
                self.impact_analyzers
                    .iter()
                    .map(|analyzer| {
                        vec![
                            Cell::plain(&analyzer.id),
                            analyzer
                                .version
                                .clone()
                                .map_or_else(|| Cell::muted("unknown"), Cell::plain),
                            tone::status_text(&analyzer.status),
                        ]
                    })
                    .collect(),
            );
        }
        view = view.extend(limitations_view(&self.limitations));
        if !self.criteria.is_empty() {
            view = view.next_step(format!(
                "vee acceptance validate --review {} --mapping <mapping-file>",
                self.review_id
            ));
        }
        view
    }
}

const GUIDANCE_NOTE: &str =
    "Approved guidance is an advisory reviewer input; it never changes gate policy.";

/// A unix timestamp, or `fallback` when there is none.
fn unix_or(value: Option<i64>, fallback: &str) -> Cell {
    value.map_or_else(
        || Cell::muted(fallback),
        |value| Cell::plain(value.to_string()),
    )
}

fn approval_event(event: &str) -> Cell {
    let tone = match event {
        "activated" => Tone::Success,
        _ => Tone::Neutral,
    };
    Cell::badge(tone, event)
}

impl ToView for RuleApproval {
    fn to_view(&self) -> View {
        let mut view = View::new()
            .title(
                format!("Rule guidance v{} for {}", self.version, self.category),
                Some(approval_status(self.status.as_str())),
            )
            .fields(vec![
                ("Approval".into(), Cell::id(&self.approval_id)),
                ("Candidate".into(), Cell::id(&self.candidate_id)),
                ("Scope".into(), Cell::code(&self.scope)),
                ("Feedback label".into(), feedback_label(self.feedback_label)),
                ("Approver".into(), Cell::plain(&self.approver)),
                ("Reason".into(), Cell::plain(&self.approval_reason)),
                ("Created".into(), Cell::plain(&self.created_at)),
                (
                    "Activated (unix)".into(),
                    unix_or(self.activated_at_unix, "not activated"),
                ),
                (
                    "Expires (unix)".into(),
                    unix_or(self.expires_at_unix, "never"),
                ),
                (
                    "Supersedes".into(),
                    self.supersedes_approval_id
                        .clone()
                        .map(Cell::id)
                        .unwrap_or_default(),
                ),
                ("Evidence digest".into(), Cell::id(&self.evidence_digest)),
                (
                    "Source feedback".into(),
                    Cell::plain(self.source_feedback_ids.len().to_string()),
                ),
            ])
            .section("Instruction")
            .paragraph(Cell::plain(&self.instruction))
            .section(format!("Audit events ({})", self.events.len()));
        if self.events.is_empty() {
            view = view.paragraph(Cell::muted("No audit events recorded."));
        } else {
            view = view.table(
                &["Event", "Actor", "Recorded", "Reason"],
                self.events
                    .iter()
                    .map(|event| {
                        vec![
                            approval_event(&event.event),
                            Cell::plain(&event.actor),
                            Cell::plain(&event.created_at),
                            Cell::plain(summary(&event.reason, SUMMARY_WIDTH)),
                        ]
                    })
                    .collect(),
            );
        }
        view = view.note(Tone::Info, GUIDANCE_NOTE);
        if self.status == RuleApprovalStatus::Active {
            view.next_action(
                format!("vee rules effectiveness --approval-id {}", self.approval_id),
                "rule_effectiveness",
                serde_json::json!({"approval_id": self.approval_id}),
            )
        } else {
            view.next_action(
                "vee rules list",
                "list_rule_approvals",
                serde_json::json!({}),
            )
        }
    }
}

impl ToView for RuleApprovalList {
    fn to_view(&self) -> View {
        let active = self
            .approvals
            .iter()
            .filter(|approval| approval.status == RuleApprovalStatus::Active)
            .count();
        let badge = (!self.approvals.is_empty()).then(|| {
            Cell::badge(
                if active > 0 {
                    Tone::Success
                } else {
                    Tone::Neutral
                },
                format!("{active} active"),
            )
        });
        let view = View::new().title(format!("Rule approvals ({})", self.approvals.len()), badge);
        if self.approvals.is_empty() {
            return view
                .paragraph(Cell::muted("No rule guidance approvals."))
                .next_action(
                    "vee rules candidates",
                    "list_rule_candidates",
                    serde_json::json!({}),
                );
        }
        view.table(
            &[
                "Approval",
                "Version",
                "Status",
                "Category",
                "Label",
                "Scope",
                "Approver",
                "Instruction",
            ],
            self.approvals
                .iter()
                .map(|approval| {
                    vec![
                        Cell::id(&approval.approval_id),
                        Cell::plain(format!("v{}", approval.version)),
                        approval_status(approval.status.as_str()),
                        Cell::plain(&approval.category),
                        Cell::plain(serde_name(&approval.feedback_label)),
                        Cell::code(&approval.scope),
                        Cell::plain(&approval.approver),
                        Cell::plain(summary(&approval.instruction, SUMMARY_WIDTH)),
                    ]
                })
                .collect(),
        )
        .note(Tone::Info, GUIDANCE_NOTE)
        .next_action(
            "vee rules effectiveness",
            "rule_effectiveness",
            serde_json::json!({}),
        )
    }
}

impl ToView for PackSummary {
    fn to_view(&self) -> View {
        let list = |items: &[String]| {
            if items.is_empty() {
                Cell::muted("none")
            } else {
                Cell::plain(items.join(", "))
            }
        };
        let mut view = View::new()
            .title(
                format!("Pack {} {}", self.name, self.version),
                Some(if self.pinned {
                    Cell::badge(Tone::Success, "pinned")
                } else {
                    Cell::badge(Tone::Info, "exported")
                }),
            )
            .fields(vec![
                ("Location".into(), Cell::code(&self.path)),
                ("Digest".into(), Cell::id(&self.digest)),
                ("Reviewers".into(), list(&self.reviewers)),
                ("Verification".into(), list(&self.verification_profiles)),
                ("Policy profiles".into(), list(&self.policy_profiles)),
                (
                    "Policy".into(),
                    if self.includes_policy {
                        Cell::plain("included")
                    } else {
                        Cell::muted("not included")
                    },
                ),
                ("Approved rules".into(), Cell::plain(self.rules.to_string())),
            ]);
        for warning in &self.warnings {
            view = view.note(Tone::Warning, warning.as_str());
        }
        view.next_step("vee packs list")
    }
}
