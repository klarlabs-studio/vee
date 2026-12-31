//! ADR 0085: the reviewer answers closed questions, and code decides the severity.

use vee_core::severity::{decide_severity, Damage, Lowered, Rating, SeverityFacts, When};
use vee_core::Severity::{self, Critical, High, Low, Medium};

fn facts(damage: Damage, when: When) -> SeverityFacts {
    SeverityFacts {
        damage,
        when,
        evidence: None,
        already_possible: false,
        already_possible_reason: None,
    }
}

fn possible(damage: Damage, when: When, reason: &str) -> SeverityFacts {
    SeverityFacts {
        already_possible: true,
        already_possible_reason: Some(reason.to_owned()),
        ..facts(damage, when)
    }
}

#[test]
fn the_table_decides_the_severity() {
    use Damage::*;
    // damage; normal use, chosen by an outsider, unusual
    let table = [
        (DataUnrecoverable, [Critical, Critical, Critical]),
        (Security, [Critical, Critical, High]),
        (WrongResult, [High, High, Medium]),
        (CheckPassesWrongly, [High, High, Medium]),
        (CrashOrNoResult, [High, High, Medium]),
        (Degraded, [Medium, Medium, Medium]),
        (Cosmetic, [Low, Low, Low]),
    ];
    for (damage, expected) in table {
        for (when, severity) in [When::NormalUse, When::ChosenByOutsider, When::Unusual]
            .into_iter()
            .zip(expected)
        {
            let decided = decide_severity(&facts(damage, when));
            assert_eq!(decided.severity, severity, "{damage:?} {when:?}");
            assert_eq!(decided.lowered, None);
        }
    }
}

const REASON: &str = "the same pull request can change the build step";

#[test]
fn harm_the_party_could_do_directly_is_low_and_says_what_it_was() {
    for (damage, when, from) in [
        (Damage::Security, When::ChosenByOutsider, Critical),
        (Damage::DataUnrecoverable, When::Unusual, Critical),
        (Damage::WrongResult, When::Unusual, Medium),
    ] {
        let decided = decide_severity(&possible(damage, when, REASON));
        assert_eq!(decided.severity, Low);
        assert_eq!(
            decided.lowered,
            Some(Lowered {
                from,
                reason: REASON.to_owned()
            })
        );
    }
}

#[test]
fn harm_in_normal_use_is_not_lowered() {
    let decided = decide_severity(&possible(Damage::WrongResult, When::NormalUse, REASON));
    assert_eq!((decided.severity, decided.lowered), (High, None));
}

#[test]
fn a_check_that_passes_wrongly_is_never_lowered() {
    for (when, severity) in [(When::ChosenByOutsider, High), (When::Unusual, Medium)] {
        let decided = decide_severity(&possible(Damage::CheckPassesWrongly, when, REASON));
        assert_eq!((decided.severity, decided.lowered), (severity, None));
    }
}

#[test]
fn already_possible_without_a_reason_lowers_nothing() {
    for reason in [None, Some(""), Some("  \n ")] {
        let answered = SeverityFacts {
            already_possible: true,
            already_possible_reason: reason.map(str::to_owned),
            ..facts(Damage::Security, When::ChosenByOutsider)
        };
        let decided = decide_severity(&answered);
        assert_eq!((decided.severity, decided.lowered), (Critical, None));
    }
}

#[test]
fn a_finding_already_low_is_not_reported_as_lowered() {
    let decided = decide_severity(&possible(Damage::Cosmetic, When::Unusual, REASON));
    assert_eq!((decided.severity, decided.lowered), (Low, None));
}

#[derive(serde::Deserialize)]
struct Case {
    case: String,
    #[serde(flatten)]
    facts: SeverityFacts,
    expected: Severity,
}

fn check(fixtures: &str, count: usize) {
    let cases: Vec<Case> = serde_json::from_str(fixtures).expect("fixtures parse");
    assert_eq!(cases.len(), count);
    let wrong: Vec<String> = cases
        .iter()
        .filter_map(|case| {
            let got = decide_severity(&case.facts).severity;
            (got != case.expected)
                .then(|| format!("{}: {got:?}, expected {:?}", case.case, case.expected))
        })
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Both sides of #173: what the same party could do directly, and a trusted
/// job that runs untrusted content.
#[test]
fn test_code_is_rated_by_what_it_gives_an_outside_party() {
    check(include_str!("fixtures/severity_test_code.json"), 6);
}

/// Invented everyday defects, with hand-filled facts.
#[test]
fn example_findings_get_their_expected_severity() {
    check(include_str!("fixtures/severity_cases.json"), 21);
}

/// A shop's price list is overwritten after a lookup that fails now and then. It
/// can be built again, so it is medium, although one might call it high. No rule
/// was added for it (ADR 0085).
#[test]
fn a_recoverable_overwrite_after_a_rare_failure_is_medium() {
    let decided = decide_severity(&facts(Damage::WrongResult, When::Unusual));
    assert_eq!(decided.severity, Medium);
}

fn reviewed(finding_fields: &str) -> vee_core::Finding {
    let output = format!(
        r#"{{"schema_version":1,"findings":[{{"category":"c","severity":"medium","rationale":"r"{finding_fields}}}]}}"#
    );
    vee_core::parse_provider_findings(output.as_bytes(), std::path::Path::new("/"))
        .expect("findings parse")
        .remove(0)
}

#[test]
fn a_reviewers_facts_decide_the_severity() {
    let finding = reviewed(
        r#","facts":{"damage":"security","when":"normal_use","evidence":"e","already_possible":null,"already_possible_reason":null}"#,
    );
    assert_eq!(finding.severity, Critical);
    assert!(matches!(
        finding.rating,
        Some(Rating::Facts { lowered: None, .. })
    ));
    assert_eq!(finding.rating.and_then(|rating| rating.note()), None);
}

#[test]
fn a_lowered_finding_says_what_it_was_and_why() {
    let finding = reviewed(
        r#","facts":{"damage":"security","when":"chosen_by_outsider","already_possible":true,"already_possible_reason":"the same change can edit the step"}"#,
    );
    assert_eq!(finding.severity, Low);
    assert_eq!(
        finding.rating.and_then(|rating| rating.note()).as_deref(),
        Some("Lowered from critical: the reviewer says the same party could do this directly: the same change can edit the step")
    );
}

#[test]
fn without_usable_facts_the_reviewers_severity_stays_and_says_so() {
    for fields in [
        "",
        r#","facts":null"#,
        r#","facts":{"damage":"catastrophic","when":"normal_use"}"#,
        r#","facts":{"damage":"security"}"#,
        r#","facts":"security""#,
    ] {
        let finding = reviewed(fields);
        assert_eq!(finding.severity, Medium, "{fields}");
        assert_eq!(finding.rating, Some(Rating::Reviewer), "{fields}");
        assert_eq!(
            finding.rating.and_then(|rating| rating.note()).as_deref(),
            Some("Severity is the reviewer's own, not decided from facts.")
        );
    }
}

#[test]
fn a_finding_recorded_before_keeps_its_severity_and_serializes_as_it_did() {
    let recorded = r#"{"id":"f","fingerprint":"p","category":"c","severity":"critical","confidence":null,"rationale":"r","path":null,"line":null,"provenance":"model_inference"}"#;
    let finding: vee_core::Finding = serde_json::from_str(recorded).expect("parses");
    assert_eq!((finding.severity, &finding.rating), (Critical, &None));
    let written = serde_json::to_value(&finding).expect("serializes");
    assert!(written.get("rating").is_none());
}

#[test]
fn a_long_reason_is_cut() {
    let long = "x".repeat(2000);
    let finding = reviewed(&format!(
        r#","facts":{{"damage":"security","when":"unusual","already_possible":true,"already_possible_reason":"{long}","evidence":"{long}"}}"#
    ));
    let Some(Rating::Facts { facts, lowered }) = finding.rating else {
        panic!("facts expected");
    };
    assert_eq!(facts.evidence.map(|text| text.len()), Some(500));
    assert_eq!(lowered.map(|lowered| lowered.reason.len()), Some(500));
}
