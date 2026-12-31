//! ADR 0085: the reviewer answers closed questions, and code decides the severity.

use vee_core::severity::{decide_severity, Damage, Lowered, SeverityFacts, When};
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
