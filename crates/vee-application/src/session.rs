//! Review sessions: several saved reviews read together, such as the commits
//! or branches one coding-agent session produced.
//!
//! Each change keeps its own gate, so a session never hides a failing change
//! behind passing ones, and a change that moved after its review makes the
//! session incomplete rather than passing on a stale verdict
//! (`docs/research/review-literature.md`, section 6).

use super::*;

/// Version of the review session document (`review-session-v1`).
pub const REVIEW_SESSION_SCHEMA_VERSION: u32 = 1;
/// Reviews one session may combine.
pub const MAX_SESSION_REVIEWS: usize = 20;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionReview {
    /// The checkout the review was read from, as named in the request;
    /// absent for this repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    pub review_id: String,
    pub scope: String,
    pub snapshot_id: String,
    /// The latest gate decision: `pass`, `block`, or `incomplete`.
    pub gate: String,
    /// Whether the checkout still matches the reviewed snapshot.
    pub snapshot_current: bool,
    /// Change risk, when the snapshot is current.
    pub risk_tier: Option<RiskTier>,
    /// Open findings, by severity.
    pub open_findings: std::collections::BTreeMap<String, u32>,
    pub approval_eligible: bool,
    /// Why the change does not pass, from its gate and approval stages.
    pub reasons: Vec<String>,
    /// A reviewer's note on this change (`--note`), carried into exports.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl SessionReview {
    /// How the session names this change: `REPO:REVIEW_ID`, or the review ID.
    pub fn key(&self) -> String {
        match &self.repository {
            Some(repository) => format!("{repository}:{}", self.review_id),
            None => self.review_id.clone(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReviewSession {
    pub schema_version: u32,
    /// `pass` only when every change passed on a current snapshot; `block`
    /// when any change blocked; otherwise `incomplete`.
    pub verdict: String,
    pub reviews: Vec<SessionReview>,
    pub open_findings: u32,
    /// Changes eligible for approval without a human.
    pub approval_eligible: u32,
    /// The order to read the changes in: blocking first, then incomplete or
    /// moved, then by risk and open findings; ties keep the given order.
    /// Empty in sessions written before it was added.
    #[serde(default)]
    pub reading_order: Vec<String>,
}

/// Most characters one note may hold.
pub const MAX_NOTE_CHARS: usize = 2_000;

/// Attach `REVIEW=TEXT` notes, where REVIEW is a change's key as the
/// session names it. A note for a change not in the session is refused.
pub fn apply_notes(session: &mut ReviewSession, notes: &[String]) -> Result<(), String> {
    for note in notes {
        let (key, text) = note
            .split_once('=')
            .ok_or_else(|| format!("a note is REVIEW=TEXT: {note}"))?;
        let (key, text) = (key.trim(), text.trim());
        if text.is_empty() {
            return Err(format!("the note for {key} is empty"));
        }
        if text.chars().count() > MAX_NOTE_CHARS {
            return Err(format!(
                "the note for {key} is over {MAX_NOTE_CHARS} characters"
            ));
        }
        let review = session
            .reviews
            .iter_mut()
            .find(|review| review.key() == key)
            .ok_or_else(|| format!("{key} is not a change in this session"))?;
        review.note = Some(text.to_owned());
    }
    Ok(())
}

/// The reading order of `reviews`, as keys.
pub fn reading_order(reviews: &[SessionReview]) -> Vec<String> {
    let mut ordered: Vec<&SessionReview> = reviews.iter().collect();
    // A stable sort keeps the given order among equals.
    ordered.sort_by_key(|review| {
        let gate = match (review.gate.as_str(), review.snapshot_current) {
            ("block", _) => 0,
            ("pass", true) => 2,
            _ => 1,
        };
        // An unmeasured risk reads before a measured elevated or low one.
        let risk = match review.risk_tier {
            Some(RiskTier::High) => 0,
            None => 1,
            Some(RiskTier::Elevated) => 2,
            Some(RiskTier::Low) => 3,
        };
        let findings: u32 = review.open_findings.values().sum();
        (gate, risk, std::cmp::Reverse(findings))
    });
    ordered.into_iter().map(SessionReview::key).collect()
}

impl ReviewSession {
    /// The same exit codes as the gate: 0 pass, 1 block, 2 incomplete.
    pub fn exit_code(&self) -> u8 {
        match self.verdict.as_str() {
            "pass" => 0,
            "block" => 1,
            _ => 2,
        }
    }
}

/// One change's line in a session, from its review detail and approval.
pub fn session_review(
    review: &ReviewResult,
    findings: &[vee_core::FindingRecord],
    risk: Option<&ChangeRisk>,
    approval: &ApprovalEligibility,
) -> SessionReview {
    let mut open_findings = std::collections::BTreeMap::<String, u32>::new();
    for record in findings {
        if record.status == vee_core::FindingStatus::Open {
            let severity = match record.finding.severity {
                vee_core::Severity::Critical => "critical",
                vee_core::Severity::High => "high",
                vee_core::Severity::Medium => "medium",
                vee_core::Severity::Low => "low",
                vee_core::Severity::Info => "info",
            };
            *open_findings.entry(severity.to_owned()).or_default() += 1;
        }
    }
    let snapshot_current = approval
        .stages
        .iter()
        .any(|stage| stage.id == "snapshot" && stage.passed);
    let mut reasons: Vec<String> = Vec::new();
    if !snapshot_current {
        reasons.push("The change moved after its review.".into());
    }
    if review.gate.status != vee_core::GateStatus::Pass {
        reasons.extend(review.gate.reasons.iter().cloned());
    }
    reasons.extend(crate::review_scope::NotReviewed::of(review).map(|files| files.line()));
    SessionReview {
        repository: None,
        review_id: review.review_id.clone(),
        scope: review.change_set.scope.clone(),
        snapshot_id: review.snapshot_id.clone(),
        gate: match review.gate.status {
            vee_core::GateStatus::Pass => "pass",
            vee_core::GateStatus::Block => "block",
            vee_core::GateStatus::Incomplete => "incomplete",
        }
        .into(),
        snapshot_current,
        risk_tier: risk.map(|risk| risk.tier),
        open_findings,
        approval_eligible: approval.eligible,
        reasons,
        note: None,
    }
}

/// Combine per-change lines into a session verdict.
pub fn review_session(reviews: Vec<SessionReview>) -> ReviewSession {
    let verdict = if reviews.iter().any(|review| review.gate == "block") {
        "block"
    } else if !reviews.is_empty()
        && reviews
            .iter()
            .all(|review| review.gate == "pass" && review.snapshot_current)
    {
        "pass"
    } else {
        "incomplete"
    };
    ReviewSession {
        schema_version: REVIEW_SESSION_SCHEMA_VERSION,
        verdict: verdict.into(),
        open_findings: reviews
            .iter()
            .flat_map(|review| review.open_findings.values())
            .sum(),
        approval_eligible: reviews
            .iter()
            .filter(|review| review.approval_eligible)
            .count() as u32,
        reading_order: reading_order(&reviews),
        reviews,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(gate: &str, current: bool, eligible: bool) -> SessionReview {
        SessionReview {
            repository: None,
            review_id: format!("rev_{gate}"),
            scope: "commit".into(),
            snapshot_id: "sha256:snap".into(),
            gate: gate.into(),
            snapshot_current: current,
            risk_tier: Some(RiskTier::Low),
            open_findings: std::collections::BTreeMap::from([("high".into(), 1)]),
            approval_eligible: eligible,
            reasons: Vec::new(),
            note: None,
        }
    }

    #[test]
    fn notes_attach_to_the_changes_they_name() {
        let mut other = line("pass", true, true);
        other.repository = Some("../api".into());
        let mut session = review_session(vec![line("block", true, false), other]);
        apply_notes(
            &mut session,
            &[
                "rev_block=Check the retry loop first.".into(),
                "../api:rev_pass= Looks fine = ship ".into(),
            ],
        )
        .unwrap();
        assert_eq!(
            session.reviews[0].note.as_deref(),
            Some("Check the retry loop first.")
        );
        assert_eq!(
            session.reviews[1].note.as_deref(),
            Some("Looks fine = ship")
        );
        assert!(apply_notes(&mut session, &["rev_missing=x".into()])
            .unwrap_err()
            .contains("rev_missing"));
        assert!(apply_notes(&mut session, &["no separator".into()]).is_err());
        assert!(apply_notes(&mut session, &["rev_block=".into()]).is_err());
        assert!(apply_notes(
            &mut session,
            &[format!("rev_block={}", "x".repeat(MAX_NOTE_CHARS + 1))]
        )
        .is_err());
    }

    #[test]
    fn the_reading_order_puts_what_needs_a_person_first() {
        let named = |id: &str, gate: &str, current: bool, risk: Option<RiskTier>, findings: u32| {
            let mut review = line(gate, current, false);
            review.review_id = id.into();
            review.risk_tier = risk;
            review.open_findings = std::collections::BTreeMap::from([("low".into(), findings)]);
            review
        };
        let mut other = named("rev_api", "pass", true, Some(RiskTier::High), 0);
        other.repository = Some("../api".into());
        let reviews = vec![
            named("rev_quiet", "pass", true, Some(RiskTier::Low), 0),
            named("rev_noisy", "pass", true, Some(RiskTier::Low), 4),
            other,
            named("rev_moved", "pass", false, Some(RiskTier::Low), 0),
            named("rev_blocked", "block", true, Some(RiskTier::Low), 1),
            named("rev_unknown", "pass", true, None, 0),
        ];
        assert_eq!(
            reading_order(&reviews),
            [
                "rev_blocked",
                "rev_moved",
                "../api:rev_api",
                "rev_unknown",
                "rev_noisy",
                "rev_quiet",
            ]
        );
        assert_eq!(review_session(reviews).reading_order[0], "rev_blocked");
    }

    #[test]
    fn a_session_is_only_as_good_as_its_worst_change() {
        assert_eq!(
            review_session(vec![line("pass", true, true)]).verdict,
            "pass"
        );
        let mixed = review_session(vec![line("pass", true, true), line("block", true, false)]);
        assert_eq!(mixed.verdict, "block");
        assert_eq!(mixed.open_findings, 2);
        assert_eq!(mixed.approval_eligible, 1);
        assert_eq!(
            review_session(vec![line("pass", true, true), line("pass", false, false)]).verdict,
            "incomplete",
            "a change that moved after its review cannot pass the session"
        );
        assert_eq!(review_session(Vec::new()).verdict, "incomplete");
        let exit = |lines| review_session(lines).exit_code();
        assert_eq!(exit(vec![line("pass", true, true)]), 0);
        assert_eq!(exit(vec![line("block", true, false)]), 1);
        assert_eq!(exit(vec![line("pass", false, false)]), 2);
    }
}
