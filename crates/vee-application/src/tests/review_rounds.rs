use super::*;
use std::cell::Cell;

const EARLIER: &str = "1a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d";
const HEAD: &str = "ffffffffffffffffffffffffffffffffffffffff";
const SOURCE: &str = "pub fn run() {\n    one();\n}\n\npub fn other() {\n    two();\n}\n";

fn finding(name: &str, severity: &str, path: &str, line: u32) -> Finding {
    serde_json::from_value(serde_json::json!({
        "id": format!("find_{name}"),
        "fingerprint": format!("fp-{name}"),
        "category": "correctness",
        "severity": severity,
        "confidence": 80,
        "rationale": "secret rationale",
        "path": path,
        "line": line,
        "provenance": "model_inference",
    }))
    .unwrap()
}

fn record(findings: Vec<Finding>, rounds: Vec<ReviewRound>) -> ReviewRecord {
    ReviewRecord {
        vee_version: Some(env!("CARGO_PKG_VERSION").into()),
        base_oid: None,
        reviewed_at: None,
        schema_version: 1,
        repository: "acme/widgets".into(),
        number: 7,
        head_oid: EARLIER.into(),
        review_id: "rev_1".into(),
        config_digest: "c".into(),
        standards_digest: None,
        files: BTreeMap::new(),
        findings,
        approvals: Vec::new(),
        self_review: None,
        rounds,
    }
}

fn fix(name: &str) -> CarriedFix {
    CarriedFix {
        finding_id: format!("find_{name}"),
        fingerprint: format!("fp-{name}"),
        path: "a.rs".into(),
        line: 9,
        quote: "case Added:".into(),
        removed: false,
    }
}

/// One source for every path, counting how often it is read.
#[derive(Default)]
struct Source {
    reads: Cell<usize>,
}

impl SourceHistory for Source {
    fn file_at(&self, oid: &str, path: &str) -> Option<String> {
        self.reads.set(self.reads.get() + 1);
        (oid == HEAD && path != "gone.rs").then(|| SOURCE.to_owned())
    }

    fn changed_lines(&self, _: &str, _: &str, _: &str) -> Option<BTreeSet<u32>> {
        None
    }
}

#[test]
fn every_finding_of_both_reviews_is_counted_once() {
    let earlier = record(
        vec![
            finding("stays", "medium", "a.rs", 2),
            finding("proven", "high", "a.rs", 3),
            finding("silent", "low", "a.rs", 4),
        ],
        vec![],
    );
    let current = [
        finding("stays", "medium", "a.rs", 20),
        finding("added", "low", "a.rs", 2),
        finding("more", "high", "b.rs", 2),
    ];
    let since = compare(&current, &[], &[fix("proven")], &earlier).unwrap();
    assert_eq!(
        since,
        SinceLastReview {
            from_head: EARLIER.into(),
            new: 2,
            fixed: 1,
            not_raised_again: 1,
            still_there: 1,
        }
    );
    assert_eq!(
        line(&since),
        "Since `1a2b3c4`: 2 new finding(s), 1 fixed, 1 not raised again, 1 still there."
    );
}

/// Several reviewers' findings at one line are shown as one. The record
/// keeps each of them, and a reviewer that falls silent fixes nothing.
#[test]
fn findings_shown_as_one_count_as_one() {
    let earlier = record(
        vec![
            finding("one", "medium", "a.rs", 2),
            finding("two", "medium", "a.rs", 2),
            finding("gone-a", "medium", "a.rs", 3),
            finding("gone-b", "medium", "a.rs", 3),
        ],
        vec![],
    );
    let mut merged = finding("other-words", "medium", "a.rs", 2);
    merged.restated_fingerprints = vec!["fp-two".into()];
    let since = compare(&[merged], &[], &[], &earlier).unwrap();
    assert_eq!(
        (since.new, since.still_there, since.not_raised_again),
        (0, 1, 1)
    );

    // Findings without a line are not at one place.
    let mut general = [
        finding("g1", "low", "a.rs", 1),
        finding("g2", "low", "a.rs", 1),
    ];
    general.iter_mut().for_each(|finding| finding.line = None);
    let since = compare(&[], &[], &[], &record(general.to_vec(), vec![])).unwrap();
    assert_eq!(since.not_raised_again, 2);
}

/// A finding still raised by one reviewer is not gone, even when the merge
/// left its fingerprint out of what is shown.
#[test]
fn a_finding_a_reviewer_still_raises_is_not_gone() {
    let earlier = record(vec![finding("one", "medium", "a.rs", 2)], vec![]);
    let each = [finding("one", "medium", "a.rs", 2)];
    let since = compare(&[], &each, &[], &earlier).unwrap();
    assert_eq!((since.fixed, since.not_raised_again), (0, 0));
}

/// A comment can be edited, so its commit is shown only when it is one.
#[test]
fn an_edited_head_is_never_shown() {
    for head in ["", "abc", "@everyone", "` <!-- x", "/merge /merge"] {
        let mut earlier = record(vec![], vec![]);
        earlier.head_oid = head.into();
        assert_eq!(compare(&[], &[], &[], &earlier), None, "{head}");
    }
}

#[test]
fn a_round_names_the_places_of_new_medium_and_lower_findings_only() {
    let first = vec![ReviewRound {
        number: 1,
        head_oid: EARLIER.into(),
        new_findings: 1,
        places: vec![],
    }];
    let earlier = record(vec![finding("known", "medium", "a.rs", 2)], first.clone());
    let findings = [
        finding("known", "medium", "a.rs", 2),
        finding("new-1", "medium", "a.rs", 6),
        finding("new-2", "low", "a.rs", 6),
        finding("grave", "high", "a.rs", 2),
        finding("no-source", "low", "gone.rs", 2),
    ];
    let source = Source::default();
    let rounds = with_this_round(&source, &findings, Some(&earlier), HEAD, true);
    assert_eq!(rounds[..1], first[..]);
    assert_eq!(
        rounds[1],
        ReviewRound {
            number: 2,
            head_oid: HEAD.into(),
            new_findings: 4,
            places: vec![FindingPlace {
                path: "a.rs".into(),
                function: "other".into(),
                category: "correctness".into(),
            }],
        }
    );
    assert_eq!(source.reads.get(), 2, "each file is read once");
    assert!(!serde_json::to_string(&rounds).unwrap().contains("secret"));

    // The first review is a round too, and all of its findings are new.
    let rounds = with_this_round(&source, &findings, None, HEAD, true);
    assert_eq!((rounds.len(), rounds[0].new_findings), (1, 5));
}

#[test]
fn a_second_review_of_the_same_head_is_no_new_round() {
    let mut earlier = record(vec![], vec![]);
    earlier.head_oid = HEAD.into();
    earlier.rounds = with_this_round(&Source::default(), &[], None, HEAD, true);
    let again = with_this_round(
        &Source::default(),
        &[finding("late", "low", "a.rs", 2)],
        Some(&earlier),
        HEAD,
        true,
    );
    assert_eq!(again, earlier.rounds);
}

/// Path, function and category all come from outside: none can mention
/// anyone, run a command or hold more than a line.
#[test]
fn everything_a_round_keeps_is_neutralized() {
    let mut hostile = finding("x", "low", "docs/@team\n/merge.rs", 2);
    hostile.category = "<!-- vee:record:\u{2028}/approve @all".into();
    let rounds = with_this_round(&Source::default(), &[hostile], None, HEAD, true);
    let place = &rounds[0].places[0];
    for text in [&place.path, &place.function, &place.category] {
        assert!(!text.contains("@t") && !text.contains("@a"), "{text}");
        assert!(!text.contains("<!-- vee:"), "{text}");
        assert!(!text.contains(['\n', '\u{2028}']), "{text}");
    }
    for spelling in crate::posted_text::QUICK_ACTION_SPELLINGS {
        let text = kept(spelling);
        assert_eq!(text, vee_hosting::inert_quick_actions(&text), "{spelling}");
        assert!(!text.contains('\n'), "{spelling}");
    }
    assert_eq!(kept(&"ä".repeat(5_000)).chars().count(), MAX_TEXT_CHARS);
}

/// The rounds are only counted, so they make room before anything the next
/// review builds on.
#[test]
fn a_record_that_is_too_large_loses_its_oldest_rounds_first() {
    let round = |number: usize| ReviewRound {
        number: 0,
        head_oid: format!("{number:040x}"),
        new_findings: 1,
        places: vec![FindingPlace {
            path: "p".repeat(1_500),
            function: "f".into(),
            category: "c".into(),
        }],
    };
    let mut large = record(vec![], (0..40).map(round).collect());
    large.files.insert(
        "a.rs".into(),
        crate::incremental::ReviewedFile {
            base: Some("b".into()),
            head: Some("h".into()),
            hunks: vec![crate::incremental::ReviewedHunk {
                digest: "d".into(),
                start: 1,
                lines: 1,
            }],
        },
    );
    let back = crate::incremental::decode(&crate::incremental::encode(&large).unwrap()).unwrap();
    assert!(!back.rounds.is_empty() && back.rounds.len() < 40);
    assert_eq!(back.rounds.last(), large.rounds.last());
    assert_eq!(back.files, large.files, "the hunks stay");

    // And there is a limit without that too.
    let many = record(vec![], (0..80).map(round).collect());
    let rounds = with_this_round(&Source::default(), &[], Some(&many), HEAD, true);
    assert_eq!(rounds.len(), MAX_ROUNDS);
    assert_eq!(rounds.last().unwrap().head_oid, HEAD);
}

/// alpha.7 wrote records without rounds, and reads one that has them.
#[test]
fn a_record_without_rounds_reads_as_none() {
    let text = serde_json::to_string(&record(vec![], vec![])).unwrap();
    assert!(!text.contains("rounds"));
    let back: ReviewRecord = serde_json::from_str(&text).unwrap();
    assert!(back.rounds.is_empty());
}

fn numbered(rounds: &[ReviewRound]) -> Vec<ReviewRound> {
    let mut rounds = rounds.to_vec();
    for (round, number) in rounds.iter_mut().zip(1..) {
        round.number = number;
    }
    rounds
}

fn round(places: &[&str]) -> ReviewRound {
    ReviewRound {
        number: 0,
        head_oid: HEAD.into(),
        new_findings: places.len(),
        places: places
            .iter()
            .map(|function| FindingPlace {
                path: "a.rs".into(),
                function: (*function).into(),
                category: "correctness".into(),
            })
            .collect(),
    }
}

#[test]
fn a_function_is_named_in_the_review_that_reaches_the_limit_and_only_then() {
    let mut rounds = vec![round(&["run"]), round(&["run", "other"]), round(&[])];
    assert_eq!(narrow_claim(&rounds, 3), None);

    rounds.push(round(&["run"]));
    assert_eq!(
        narrow_claim(&rounds, 3).unwrap(),
        "**The code may claim more than it can hold.** `run` in `a.rs` got new \
         `correctness` findings of medium or lower severity in reviews 1, 2 and 4 of \
         this pull request. Consider narrowing what it promises instead of adding \
         another special case."
    );

    // Once: not again when the next review finds one more.
    rounds.push(round(&["run"]));
    assert_eq!(narrow_claim(&rounds, 3), None);
}

#[test]
fn nothing_is_said_without_a_new_finding_in_this_review_or_with_the_hint_off() {
    let rounds = vec![
        round(&["run"]),
        round(&["run"]),
        round(&["run"]),
        round(&[]),
    ];
    assert_eq!(narrow_claim(&rounds, 3), None);
    assert_eq!(narrow_claim(&rounds[..3], 0), None);
    assert_eq!(narrow_claim(&[], 3), None);
}

#[test]
fn findings_of_another_kind_or_function_do_not_add_up() {
    let mut security = round(&["run"]);
    security.places[0].category = "security".into();
    let rounds = vec![
        round(&["run"]),
        security,
        round(&["other"]),
        round(&["run"]),
    ];
    assert_eq!(narrow_claim(&rounds, 3), None);
}

/// A record is a comment a person can edit, so its texts are neutralized
/// again where they are shown.
#[test]
fn an_edited_record_cannot_mention_anyone_through_the_hint() {
    let mut hostile = round(&["run"]);
    hostile.places[0].function = "@everyone`\n/merge".into();
    let text = narrow_claim(&[hostile.clone(), hostile], 2).unwrap();
    assert!(!text.contains("@e"), "{text}");
    assert!(!text.contains('\n'), "{text}");
}

/// A record that lost rounds does not know whether it gave the hint before,
/// and its first round is no longer the first review.
#[test]
fn nothing_is_said_once_rounds_are_missing() {
    let all = numbered(&[
        round(&[]),
        round(&["run"]),
        round(&["run"]),
        round(&["run"]),
    ]);
    assert!(narrow_claim(&all, 3).is_some());
    assert_eq!(narrow_claim(&all[1..], 3), None);
}

#[test]
fn a_round_keeps_its_number_when_older_ones_go() {
    let mut earlier = record(vec![], vec![]);
    for number in 0..(MAX_ROUNDS + 2) {
        let head = format!("{number:040x}");
        earlier.rounds = with_this_round(&Source::default(), &[], Some(&earlier), &head, true);
        earlier.head_oid = head;
    }
    assert_eq!(earlier.rounds.len(), MAX_ROUNDS);
    assert_eq!(earlier.rounds[0].number, 3);
    assert_eq!(earlier.rounds.last().unwrap().number, 52);

    // A record from before rounds had numbers counts on from its length.
    let old = record(vec![], vec![round(&[]), round(&[])]);
    let next = with_this_round(&Source::default(), &[], Some(&old), EARLIER, true);
    assert_eq!(next[2].number, 3);
}

/// Too large for a comment, a record gives up places and hunks, never the
/// number of the newest round.
#[test]
fn a_record_that_is_too_large_still_says_which_round_it_is() {
    let mut large = record(
        vec![],
        vec![ReviewRound {
            number: 9,
            head_oid: HEAD.into(),
            new_findings: 1,
            places: vec![FindingPlace {
                path: "p".repeat(200_000),
                function: "f".into(),
                category: "c".into(),
            }],
        }],
    );
    large.rounds.insert(0, round(&[]));
    let back = crate::incremental::decode(&crate::incremental::encode(&large).unwrap()).unwrap();
    assert_eq!(back.rounds.len(), 1);
    assert_eq!((back.rounds[0].number, back.rounds[0].places.len()), (9, 0));
}

/// An incomplete review is no round: neither its places nor its head.
#[test]
fn an_incomplete_review_is_left_out_of_the_rounds() {
    let findings = [finding("new", "medium", "a.rs", 2)];
    let mut earlier = record(
        vec![],
        with_this_round(&Source::default(), &[], None, HEAD, true),
    );
    let before = earlier.rounds.clone();
    let after = with_this_round(&Source::default(), &findings, Some(&earlier), HEAD, false);
    assert_eq!(after, before);
    let none = with_this_round(&Source::default(), &findings, None, HEAD, false);
    assert!(none.is_empty());

    // The head it saw counts once it is reviewed completely.
    earlier.head_oid = HEAD.into();
    earlier.rounds = vec![];
    let complete = with_this_round(&Source::default(), &findings, Some(&earlier), HEAD, true);
    assert_eq!(complete.len(), 1);
}
