use super::*;

fn fix(quote: &str, removed: bool) -> CarriedFix {
    CarriedFix {
        finding_id: "f".into(),
        fingerprint: "fp".into(),
        path: "a.rs".into(),
        line: 2,
        quote: quote.into(),
        removed,
    }
}

/// A fix counts for the commit asked about only while what proved it is so
/// there: the branch may have gone back to the faulty one.
#[test]
fn a_fix_counts_only_while_its_proof_holds() {
    let lines = |text: &str| Some(text.lines().map(normalized).collect::<BTreeSet<_>>());
    let added = fix("check(result)?;", false);
    assert!(fix_holds(&added, lines("  check(result)?;\n").as_ref()));
    assert!(!fix_holds(&added, lines("run();\n").as_ref()));
    assert!(!fix_holds(&added, None));

    let removed = fix("unsafe_call();", true);
    assert!(fix_holds(&removed, lines("run();\n").as_ref()));
    assert!(!fix_holds(
        &removed,
        lines("x(); unsafe_call();\n").as_ref()
    ));
    assert!(fix_holds(&removed, None));
}
