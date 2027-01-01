use super::*;
use vee_core::SnapshotFile;

const SOURCE: &str = "pub fn run() {\n    one();\n}\n";

fn finding(name: &str, path: &str) -> Finding {
    serde_json::from_value(serde_json::json!({
        "id": format!("find_{name}"),
        "fingerprint": format!("fp-{name}"),
        "category": "correctness",
        "severity": "medium",
        "confidence": 80,
        "rationale": "r",
        "path": path,
        "line": 2,
        "provenance": "model_inference",
    }))
    .unwrap()
}

/// A review of `paths` with `content` at head `number`.
fn change(number: u32, content: &str, paths: &[&str]) -> ChangeSet {
    let files = paths
        .iter()
        .map(|path| SnapshotFile {
            path: (*path).into(),
            mode: 0o100_644,
            content_digest: content.into(),
            status: "modified".into(),
        })
        .collect();
    ChangeSet::from_entries(None, Some(format!("{number:040x}")), "commit_range", files)
}

fn reviewed<'a>(change_set: &'a ChangeSet, findings: &'a [Finding]) -> Reviewed<'a> {
    Reviewed {
        change_set,
        findings,
        each: &[],
        fixes: &[],
    }
}

fn said(history: &[Reviewed]) -> Vec<String> {
    compare_rounds(history, |_, _| Some(SOURCE.to_owned()), 3)
}

#[test]
fn the_first_review_of_a_change_says_nothing() {
    let first = change(1, "a", &["a.rs"]);
    let findings = [finding("x", "a.rs")];
    assert!(said(&[reviewed(&first, &findings)]).is_empty());
}

/// A finding on a file the last review did not cover is not called gone, and
/// one that comes back is not new again.
#[test]
fn only_what_a_review_covered_is_compared() {
    let (one, two, three) = (
        change(1, "a", &["a.rs", "b.rs"]),
        change(2, "b", &["a.rs"]),
        change(3, "c", &["a.rs", "b.rs"]),
    );
    let both = [finding("x", "a.rs"), finding("y", "b.rs")];
    let narrow = [finding("x", "a.rs")];
    let history = [reviewed(&one, &both), reviewed(&two, &narrow)];
    assert_eq!(
        said(&history),
        ["Since `0000000`: 0 new finding(s), 0 fixed, 0 not raised again, 1 still there."]
    );
    // `y` returns twice; it was there in the first round, so no function
    // reaches three reviews with new findings.
    let history = [
        reviewed(&one, &both),
        reviewed(&two, &narrow),
        reviewed(&three, &both),
    ];
    // Nor is it new to the line shown.
    assert_eq!(
        said(&history),
        ["Since `0000000`: 0 new finding(s), 0 fixed, 0 not raised again, 2 still there."]
    );
}

#[test]
fn a_second_review_of_the_same_content_is_no_round() {
    let changes = [
        change(1, "a", &["a.rs"]),
        change(2, "b", &["a.rs"]),
        change(3, "c", &["a.rs"]),
    ];
    let findings = [
        [finding("1", "a.rs")],
        [finding("2", "a.rs")],
        [finding("3", "a.rs")],
    ];
    let mut history: Vec<Reviewed> = changes
        .iter()
        .zip(&findings)
        .map(|(change, findings)| reviewed(change, findings))
        .collect();
    let third = said(&history);
    assert_eq!(third.len(), 2, "{third:?}");
    assert!(third[1].contains("reviews 1, 2 and 3 of this branch"));
    history.push(reviewed(&changes[2], &findings[2]));
    assert_eq!(said(&history), third[1..]);
}

/// What counts is the content: not the scope it was asked for in, and a
/// review that had no file to look at says nothing.
#[test]
fn only_other_content_is_another_round() {
    let first = change(1, "a", &["a.rs"]);
    let mut same = change(1, "a", &["a.rs"]);
    same.scope = "base_and_worktree".into();
    same.digest = "another".into();
    let nothing = change(2, "a", &[]);
    let findings = [finding("x", "a.rs")];
    assert!(said(&[reviewed(&first, &findings), reviewed(&same, &findings)]).is_empty());
    assert!(said(&[reviewed(&first, &findings), reviewed(&nothing, &[])]).is_empty());
    let second = change(2, "b", &["a.rs"]);
    let history = [
        reviewed(&first, &findings),
        reviewed(&nothing, &[]),
        reviewed(&second, &findings),
    ];
    assert!(said(&history)[0].contains("1 still there"));
}

/// The working tree has a file's permissions, a commit the mode git records.
#[test]
fn a_worktree_file_and_the_committed_one_are_one_content() {
    let committed = change(1, "a", &["a.rs"]);
    let findings = [finding("x", "a.rs")];
    for mode in [0o600, 0o644, 0o664] {
        let mut worktree = change(1, "a", &["a.rs"]);
        worktree.files[0].mode = mode;
        let history = [
            reviewed(&committed, &findings),
            reviewed(&worktree, &findings),
        ];
        assert!(said(&history).is_empty(), "{mode:o}");
    }
    // Being executable, or a link, is something git records.
    for mode in [0o755, 0o120_000] {
        let mut other = change(1, "a", &["a.rs"]);
        other.files[0].mode = mode;
        let history = [reviewed(&committed, &findings), reviewed(&other, &findings)];
        assert_eq!(said(&history).len(), 1, "{mode:o}");
    }
}

#[test]
fn what_a_repeated_review_found_is_known() {
    let (one, two) = (change(1, "a", &["a.rs"]), change(2, "b", &["a.rs"]));
    let first = [finding("x", "a.rs")];
    let again = [finding("y", "a.rs")];
    let both = [finding("x", "a.rs"), finding("y", "a.rs")];
    let history = [
        reviewed(&one, &first),
        reviewed(&one, &again),
        reviewed(&two, &both),
    ];
    assert_eq!(
        said(&history),
        ["Since `0000000`: 0 new finding(s), 0 fixed, 0 not raised again, 2 still there."]
    );
}

#[test]
fn older_rounds_may_be_missing_unless_the_branch_began_later() {
    let (early, late) = ("2027-01-01 10:00:00", "2027-01-02 10:00:00");
    let more = MAX_SEARCHED + 1;
    assert!(!may_miss_rounds(MAX_SEARCHED, Some(late), None));
    assert!(!may_miss_rounds(more, Some(early), Some(late)));
    assert!(may_miss_rounds(more, Some(late), Some(early)));
    assert!(may_miss_rounds(more, Some(early), Some(early)));
    assert!(may_miss_rounds(more, Some(early), None));
    assert!(may_miss_rounds(more, None, Some(late)));
}
