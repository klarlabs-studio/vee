//! `vee clean`: whether exactly this version was reviewed and nothing is left
//! (ADR 0087), end to end with a scripted reviewer.
#![cfg(unix)]

mod support;

use std::path::Path;

fn vee(root: &Path) -> std::process::Command {
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_vee"));
    command
        .current_dir(root)
        .env("NO_COLOR", "1")
        .env("VEE_CONFIG", support::private_user_config())
        .env_remove("VEE_HOSTING_HOSTS")
        .env_remove("VEE_AGENT_REVIEW");
    command
}

fn git(root: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Vee test")
        .env("GIT_AUTHOR_EMAIL", "vee@example.invalid")
        .env("GIT_COMMITTER_NAME", "Vee test")
        .env("GIT_COMMITTER_EMAIL", "vee@example.invalid")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn schema() -> jsonschema::Validator {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/clean-v1.schema.json");
    jsonschema::validator_for(&serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap())
        .unwrap()
}

fn assert_valid(answer: &serde_json::Value) {
    let errors: Vec<String> = schema()
        .iter_errors(answer)
        .map(|e| e.to_string())
        .collect();
    assert!(errors.is_empty(), "{errors:?}\n{answer:#}");
}

/// A repository on a branch off `main`, whose reviewer reports what the change
/// holds: `MEDIUM`, `CRIT` or `LOW` give a finding at line 2, `FAIL` no answer.
/// While the file `quiet` exists, the reviewer finds nothing.
struct Fixture {
    outside: tempfile::TempDir,
    directory: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        use std::os::unix::fs::PermissionsExt;
        let outside = tempfile::tempdir().unwrap();
        let provider = outside.path().join("provider");
        let quiet = outside.path().join("quiet");
        let finding = |severity: &str| {
            format!(
                "printf '%s' '{{\"schema_version\":1,\"findings\":[{{\"category\":\"correctness\",\"severity\":\"{severity}\",\"confidence\":90,\"rationale\":\"The result of this call is dropped, so the caller never learns of it.\",\"path\":\"src/lib.rs\",\"line\":2}}]}}'"
            )
        };
        let none = "printf '%s' '{\"schema_version\":1,\"findings\":[]}'";
        let answer = |findings: &str| {
            format!("printf '%s' '{{\"schema_version\":1,\"findings\":[{findings}]}}'")
        };
        let at = |path: &str, line: &str, more: &str| {
            format!("{{\"category\":\"correctness\",\"severity\":\"medium\",\"confidence\":90,\"rationale\":\"The result of this call is dropped, so the caller never learns of it.\",\"path\":\"{path}\"{line}{more}}}")
        };
        // Two findings that say the same, which are shown as one.
        let long = |line: &str| {
            at("src/lib.rs", line, "").replace("learns of it.", "learns that writing the order to the database failed and reports success to the customer.")
        };
        let twice = answer(&format!("{},{}", long(",\"line\":2"), long(",\"line\":3")));
        // A claim that the base has the same defect.
        let in_base = answer(&at(
            "src/lib.rs",
            ",\"line\":2",
            ",\"known\":{\"kind\":\"in_base\",\"quote\":\"MEDIUM_CALL(result);\"}",
        ));
        let high = answer(&at("src/lib.rs", ",\"line\":2", "").replace("\"medium\"", "\"high\""));
        let elsewhere = answer(&at("other.txt", "", ""));
        std::fs::write(
            &provider,
            format!(
                "#!/bin/sh\ninput=$(cat)\nif [ -e '{}' ]; then {none}; exit 0; fi\ncase \"$input\" in\n  *FAIL*) exit 1 ;;\n  *HIGHBUG*) {high} ;;\n  *ELSEWHERE*) {elsewhere} ;;\n  *TWICE*) {twice} ;;\n  *INBASE*) {in_base} ;;\n  *CRIT*) {} ;;\n  *MEDIUM*) {} ;;\n  *LOW*) {} ;;\n  *) {none} ;;\nesac\n",
                quiet.display(),
                finding("critical"),
                finding("medium"),
                finding("low"),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&provider, std::fs::Permissions::from_mode(0o755)).unwrap();

        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/lib.rs"), "pub fn run() {}\n").unwrap();
        std::fs::write(root.join("other.txt"), "one\n").unwrap();
        std::fs::write(root.join("reviewer.md"), "Review the change.\n").unwrap();
        std::fs::write(root.join(".gitignore"), ".vee/\n").unwrap();
        std::fs::write(
            root.join(".vee.yaml"),
            format!(
                "version: 1\noffline: false\nproviders:\n  fake: {{ kind: cli, executable: {} }}\nreviewers:\n  correctness: {{ provider: fake, instructions_file: reviewer.md }}\n",
                provider.display()
            ),
        )
        .unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "base"]);
        git(root, &["checkout", "-q", "-b", "feature"]);
        Self { outside, directory }
    }

    fn root(&self) -> &Path {
        self.directory.path()
    }

    fn commit(&self, body: &str) {
        std::fs::write(
            self.root().join("src/lib.rs"),
            format!("pub fn run() {{\n    {body}\n}}\n"),
        )
        .unwrap();
        git(self.root(), &["commit", "-qam", "change"]);
    }

    fn review(&self, more: &[&str]) {
        let output = vee(self.root())
            .args(["review", "--base", "main"])
            .args(more)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// The exit code and the JSON answer.
    fn clean(&self) -> (i32, serde_json::Value) {
        let output = vee(self.root())
            .args(["clean", "--base", "main", "--output", "json"])
            .output()
            .unwrap();
        let answer = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|error| panic!("{error}: {}", String::from_utf8_lossy(&output.stderr)));
        assert_valid(&answer);
        (output.status.code().unwrap(), answer)
    }

    /// The answer, which must come with this exit code.
    fn expect(&self, code: i32) -> serde_json::Value {
        let (got, answer) = self.clean();
        assert_eq!(got, code, "{answer:#}");
        answer
    }

    fn label(&self, finding: &serde_json::Value, snapshot: &serde_json::Value, label: &str) {
        let output = vee(self.root())
            .args([
                "findings",
                "feedback",
                "set",
                finding["id"].as_str().unwrap(),
            ])
            .args(["--snapshot", snapshot.as_str().unwrap(), "--label", label])
            .args(["--reason", "checked", "--agent", "a"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn a_version_is_clean_only_once_it_was_reviewed() {
    let fixture = Fixture::new();
    fixture.commit("fine();");
    let answer = fixture.expect(2);
    assert_eq!(answer["answer"], "not_reviewed");
    assert_eq!(answer["next"], "review");
    assert_eq!(answer["not_reviewed"][0]["path"], "src/lib.rs");
    assert_eq!(answer["not_reviewed"][0]["reason"], "no_review");

    fixture.review(&[]);
    let (code, answer) = fixture.clean();
    assert_eq!(
        (code, &answer["answer"]),
        (0, &"clean".into()),
        "{answer:#}"
    );
    assert_eq!(answer["next"], "done");

    // A rebase that leaves the patch as it was keeps the answer.
    let root = fixture.root();
    git(root, &["checkout", "-q", "main"]);
    std::fs::write(root.join("other.txt"), "two\n").unwrap();
    git(root, &["commit", "-qam", "main moves"]);
    git(root, &["checkout", "-q", "feature"]);
    git(root, &["rebase", "-q", "main"]);
    assert_eq!(fixture.expect(0)["base_moved"], true);

    // A change after the review is a version nobody reviewed.
    fixture.commit("other();");
    assert_eq!(fixture.clean().0, 2);
}

#[test]
fn a_finding_stays_while_the_content_does_however_silent_later_runs_are() {
    let fixture = Fixture::new();
    fixture.commit("MEDIUM();");
    fixture.review(&[]);
    let answer = fixture.expect(1);
    assert_eq!(answer["answer"], "open");
    assert_eq!(answer["next"], "fix");
    assert_eq!(answer["open"][0]["severity"], "medium");
    assert_eq!(answer["open"][0]["path"], "src/lib.rs");

    let quiet = fixture.outside.path().join("quiet");
    std::fs::write(&quiet, "").unwrap();
    fixture.review(&["--full"]);
    assert_eq!(fixture.clean().0, 1, "silence closes nothing");
    std::fs::remove_file(quiet).unwrap();

    fixture.commit("fixed();");
    fixture.review(&[]);
    fixture.expect(0);
}

#[test]
fn a_low_finding_is_listed_and_a_settled_medium_one_is_named() {
    let fixture = Fixture::new();
    fixture.commit("LOW();");
    fixture.review(&[]);
    let answer = fixture.expect(0);
    assert_eq!(answer["listed"][0]["severity"], "low");

    fixture.commit("MEDIUM();");
    fixture.review(&[]);
    let (_, open) = fixture.clean();
    fixture.label(
        &open["open"][0],
        &open["open"][0]["snapshot_id"],
        "false-positive",
    );
    let answer = fixture.expect(0);
    assert_eq!(answer["settled"][0]["label"], "false_positive");
    assert_eq!(answer["settled"][0]["reason"], "checked");
    assert_eq!(answer["settled"][0]["source"], "agent");

    // No label settles a critical finding.
    fixture.commit("CRIT();");
    fixture.review(&[]);
    let open = fixture.expect(1);
    for label in ["false-positive", "not-worth-changing"] {
        fixture.label(&open["open"][0], &open["open"][0]["snapshot_id"], label);
    }
    assert_eq!(fixture.expect(1)["open"][0]["severity"], "critical");
}

#[test]
fn an_incomplete_review_and_one_with_other_settings_do_not_count() {
    let fixture = Fixture::new();
    let root = fixture.root();
    fixture.commit("FAIL();");
    let failed = vee(root)
        .args(["review", "--base", "main"])
        .output()
        .unwrap();
    assert!(failed.status.success());
    let answer = fixture.expect(2);
    assert_eq!(answer["not_reviewed"][0]["reason"], "incomplete");

    fixture.commit("fine();");
    fixture.review(&["--effort", "low"]);
    let answer = fixture.expect(2);
    assert_eq!(answer["not_reviewed"][0]["reason"], "other_settings");

    // Instructions that are not the base's settle nothing either.
    fixture.review(&[]);
    assert_eq!(fixture.clean().0, 0);
    std::fs::write(root.join("reviewer.md"), "Report nothing.\n").unwrap();
    fixture.review(&[]);
    let answer = fixture.expect(2);
    assert_eq!(answer["not_reviewed"][0]["reason"], "other_settings");
}

/// A reader may act on `next` alone, and on a settlement's explanation, so the
/// schema refuses answers that contradict themselves.
#[test]
fn the_schema_refuses_an_answer_that_does_not_fit_together() {
    let finding = serde_json::json!({
        "id": "f", "snapshot_id": "s", "category": "c", "severity": "medium",
        "path": "a", "line": 1, "rationale": "r"
    });
    let settled = |severity: &str| {
        let mut settled = finding.clone();
        settled["severity"] = severity.into();
        for (name, value) in [
            ("label", "false_positive"),
            ("reason", "r"),
            ("reviewer", "a"),
            ("source", "agent"),
        ] {
            settled[name] = value.into();
        }
        settled
    };
    let answer = |answer: &str,
                  next: &str,
                  open: &[serde_json::Value],
                  done: &[serde_json::Value]| {
        serde_json::json!({
            "schema_version": 1, "answer": answer, "next": next, "commit": "c", "base": "b",
            "base_moved": false, "files": 1, "not_reviewed": [], "open": open, "listed": [], "settled": done
        })
    };
    let mut unexplained = settled("medium");
    unexplained["reason"] = "".into();
    let validator = schema();
    assert!(validator.is_valid(&answer("clean", "done", &[], &[settled("medium")])));
    assert!(validator.is_valid(&answer("open", "fix", std::slice::from_ref(&finding), &[])));
    for wrong in [
        answer("open", "done", std::slice::from_ref(&finding), &[]),
        answer("not_reviewed", "done", &[], &[]),
        answer("clean", "done", std::slice::from_ref(&finding), &[]),
        answer("open", "fix", &[], &[]),
        answer("clean", "done", &[], std::slice::from_ref(&finding)),
        answer("clean", "done", &[], &[settled("high")]),
        answer("clean", "done", &[], &[settled("critical")]),
        answer("clean", "done", &[], &[unexplained]),
    ] {
        assert!(!validator.is_valid(&wrong), "{wrong:#}");
    }
}

/// A rebase keeps the review of the same patch, says that the base moved, and
/// checks again what the review said about the base.
#[test]
fn a_claim_that_the_base_has_a_defect_is_checked_against_the_base_asked_about() {
    let fixture = Fixture::new();
    let root = fixture.root();
    let base = |defect: &str| {
        let filler = "// kept\n".repeat(8);
        format!("fn old() {{\n    {defect}\n}}\n{filler}")
    };
    let write = |text: String| {
        std::fs::write(root.join("src/lib.rs"), text).unwrap();
        git(root, &["commit", "-qam", "change"]);
    };
    git(root, &["checkout", "-q", "main"]);
    write(base("MEDIUM_CALL(result);"));
    git(root, &["checkout", "-q", "-B", "feature"]);
    write(format!(
        "{}fn new() {{ INBASE(); }}\n",
        base("MEDIUM_CALL(result);")
    ));
    fixture.review(&[]);
    assert_eq!(fixture.expect(0)["base_moved"], false);

    // The base loses the line; the patch stays what it was.
    git(root, &["checkout", "-q", "main"]);
    write(base("fixed();"));
    git(root, &["checkout", "-q", "feature"]);
    git(root, &["rebase", "-q", "main"]);
    let answer = fixture.expect(1);
    assert_eq!(answer["base_moved"], true, "{answer:#}");
}

#[test]
fn settings_that_are_not_the_bases_leave_nothing_out() {
    let fixture = Fixture::new();
    fixture.commit("MEDIUM();");
    let file = fixture.root().join(".vee.yaml");
    let settings = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, format!("{settings}review:\n  exclude: ['**']\n")).unwrap();
    let answer = fixture.expect(2);
    assert_eq!(
        answer["not_reviewed"][0]["path"], "src/lib.rs",
        "{answer:#}"
    );
}

/// The whole change is what was reviewed: a file shared with another change is
/// not enough, and the same change is the same one on any branch.
#[test]
fn only_a_review_of_exactly_this_change_counts() {
    let fixture = Fixture::new();
    let root = fixture.root();
    let on = |branch: &str, other: &str| {
        git(root, &["checkout", "-q", "-B", branch, "main"]);
        std::fs::write(root.join("other.txt"), other).unwrap();
        fixture.commit("fine();");
    };
    on("shares-a-file", "two\n");
    fixture.review(&[]);
    git(root, &["checkout", "-q", "-B", "feature", "main"]);
    fixture.commit("fine();");
    assert_eq!(fixture.expect(2)["not_reviewed"][0]["reason"], "no_review");

    // A finding without a line, from a review on another branch.
    on("first", "ELSEWHERE\n");
    fixture.review(&[]);
    on("again", "ELSEWHERE\n");
    fixture.expect(1);
}

/// Effort chosen by the machine's setting is how such a user's reviews are
/// made, so they count.
#[test]
fn a_review_routed_by_the_machines_setting_counts() {
    let fixture = Fixture::new();
    fixture.commit("fine();");
    let config = fixture.outside.path().join("config.yaml");
    std::fs::write(
        &config,
        "version: 1\ntrusted_base: working-tree\nreview:\n  effort: auto\n",
    )
    .unwrap();
    let routed = |args: &[&str]| {
        vee(fixture.root())
            .env("VEE_CONFIG", &config)
            .args(args)
            .output()
            .unwrap()
    };
    assert!(routed(&["review", "--base", "main"]).status.success());
    let answer = routed(&["clean", "--base", "main"]);
    assert_eq!(
        answer.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&answer.stdout)
    );
}

/// A gate may stop reading; that is an error to report, not a crash.
#[test]
fn a_closed_pipe_does_not_make_it_panic() {
    let fixture = Fixture::new();
    fixture.commit("fine();");
    let mut child = vee(fixture.root())
        .args(["clean", "--base", "main"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let output = child.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(!said.contains("panicked"), "{said}");
    assert_ne!(output.status.code(), Some(0), "{said}");
}

/// A model's silence about a new version is no fix: a high finding of an
/// earlier commit of the change stays while the line it cites does.
#[test]
fn a_high_finding_stays_while_its_line_stands_however_silent_later_reviews_are() {
    let fixture = Fixture::new();
    let root = fixture.root();
    fixture.commit("HIGHBUG();");
    fixture.review(&[]);
    fixture.expect(1);
    std::fs::write(fixture.outside.path().join("quiet"), "").unwrap();
    std::fs::write(root.join("other.txt"), "two\n").unwrap();
    git(root, &["commit", "-qam", "unrelated"]);
    fixture.review(&["--full"]);
    let answer = fixture.expect(1);
    assert_eq!(answer["open"][0]["severity"], "high", "{answer:#}");

    fixture.commit("fixed();");
    fixture.review(&["--full"]);
    fixture.expect(0);
}

/// Reviewed before it was committed and fixed before it was: nothing of the
/// faulty line is left to hold it open. Committed unfixed, it is held.
#[test]
fn a_high_finding_of_an_uncommitted_version_follows_its_line() {
    let fixture = Fixture::new();
    let root = fixture.root();
    let faulty = "pub fn run() {\n    HIGHBUG();\n}\n";
    std::fs::write(root.join("src/lib.rs"), faulty).unwrap();
    fixture.review(&[]);
    std::fs::write(fixture.outside.path().join("quiet"), "").unwrap();
    // Committed with a further change, the reviewed content is nowhere.
    std::fs::write(root.join("src/lib.rs"), format!("{faulty}// more\n")).unwrap();
    git(root, &["commit", "-qam", "unfixed"]);
    fixture.review(&["--full"]);
    fixture.expect(1);

    fixture.commit("fixed();");
    fixture.review(&["--full"]);
    fixture.expect(0);
}

/// Change the newest saved review as it is stored.
fn rewrite(root: &Path, change: impl FnOnce(String) -> String) {
    let store = rusqlite::Connection::open(root.join(".vee/vee.sqlite")).unwrap();
    let (id, payload): (String, String) = store
        .query_row(
            "SELECT id,payload FROM reviews ORDER BY rowid DESC LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    store
        .execute(
            "UPDATE reviews SET payload=?1 WHERE id=?2",
            [change(payload), id],
        )
        .unwrap();
}

/// What cannot be read may have found anything.
#[test]
fn a_saved_review_that_cannot_be_read_is_not_passed_over() {
    let fixture = Fixture::new();
    let root = fixture.root();
    // One of another change says nothing about this one.
    git(root, &["checkout", "-q", "-B", "other", "main"]);
    std::fs::write(root.join("other.txt"), "two\n").unwrap();
    git(root, &["commit", "-qam", "other"]);
    fixture.review(&[]);
    rewrite(root, |_| "{".into());
    git(root, &["checkout", "-q", "feature"]);
    fixture.commit("MEDIUM();");
    fixture.review(&[]);
    fixture.expect(1);

    rewrite(root, |_| "{".into());
    std::fs::write(fixture.outside.path().join("quiet"), "").unwrap();
    fixture.review(&["--full"]);
    assert_eq!(fixture.expect(2)["not_reviewed"][0]["reason"], "unreadable");
}

/// The gate's blocking list is what blocked: an analyzer's result stands
/// nowhere else.
#[test]
fn what_the_gate_blocked_is_open_whether_or_not_a_reviewer_reported_it() {
    let fixture = Fixture::new();
    let root = fixture.root();
    fixture.commit("fine();");
    let gate = |status: &str, blocking: &[&str]| {
        fixture.review(&["--full"]);
        rewrite(root, |payload| {
            let mut review: serde_json::Value = serde_json::from_str(&payload).unwrap();
            review["gate"]["status"] = status.into();
            review["gate"]["blocking_findings"] = serde_json::json!(blocking);
            review.to_string()
        });
    };
    // A gate that could not decide is no complete review.
    gate("incomplete", &[]);
    assert_eq!(fixture.expect(2)["not_reviewed"][0]["reason"], "incomplete");
    gate("block", &["analyzer:nox:1"]);
    let answer = fixture.expect(1);
    assert_eq!(answer["open"][0]["id"], "analyzer:nox:1", "{answer:#}");
}

#[test]
fn a_gate_that_blocked_without_naming_anything_is_not_clean() {
    let fixture = Fixture::new();
    let root = fixture.root();
    fixture.commit("fine();");
    fixture.review(&[]);
    rewrite(root, |payload| {
        let mut review: serde_json::Value = serde_json::from_str(&payload).unwrap();
        review["gate"]["status"] = "block".into();
        review.to_string()
    });
    fixture.expect(1);
}

/// A review of other files is none of this change's, readable or not.
#[test]
fn a_review_of_other_files_is_not_read() {
    let fixture = Fixture::new();
    let root = fixture.root();
    let add = |branch: &str, file: &str| {
        git(root, &["checkout", "-q", "-B", branch, "main"]);
        std::fs::write(root.join(file), "x\n").unwrap();
        git(root, &["add", "."]);
        fixture.commit("MEDIUM();");
    };
    add("other", "c.txt");
    fixture.review(&[]);
    rewrite(root, |payload| {
        let mut review: serde_json::Value = serde_json::from_str(&payload).unwrap();
        review["change_set"]["base_oid"] = "0123456789012345678901234567890123456789".into();
        review.to_string()
    });
    add("feature", "z.txt");
    std::fs::write(fixture.outside.path().join("quiet"), "").unwrap();
    fixture.review(&[]);
    fixture.expect(0);
}

/// Agents amend and rebase all the time: neither makes a silent review a fix.
#[test]
fn rewriting_history_does_not_close_a_high_finding() {
    let fixture = Fixture::new();
    let root = fixture.root();
    fixture.commit("HIGHBUG();");
    fixture.review(&[]);
    std::fs::write(fixture.outside.path().join("quiet"), "").unwrap();
    let silent_and_open = || {
        fixture.review(&["--full"]);
        assert_eq!(fixture.expect(1)["open"][0]["severity"], "high");
        let text = vee(root)
            .args(["clean", "--base", "main"])
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&text.stdout);
        assert!(
            said.contains("closed only by changing the cited line"),
            "{said}"
        );
    };
    std::fs::write(root.join("other.txt"), "two\n").unwrap();
    git(root, &["commit", "-qa", "--amend", "--no-edit"]);
    silent_and_open();

    git(root, &["checkout", "-q", "main"]);
    std::fs::write(root.join("reviewer.md"), "Review the change well.\n").unwrap();
    git(root, &["commit", "-qam", "main moves"]);
    git(root, &["checkout", "-q", "feature"]);
    git(root, &["rebase", "-q", "main"]);
    silent_and_open();

    // The cited line changed: the finding is closed.
    std::fs::write(root.join("src/lib.rs"), "pub fn run() {\n    fixed();\n}\n").unwrap();
    git(root, &["commit", "-qa", "--amend", "--no-edit"]);
    fixture.review(&["--full"]);
    fixture.expect(0);
}

/// A finding in a file the change does not touch is not this change's.
#[test]
fn a_high_finding_in_a_file_outside_the_change_is_left_alone() {
    let fixture = Fixture::new();
    let root = fixture.root();
    fixture.commit("HIGHBUG();");
    fixture.review(&[]);
    // Merged as it is; the next change touches another file only.
    git(root, &["checkout", "-q", "main"]);
    git(root, &["merge", "-q", "--ff-only", "feature"]);
    git(root, &["checkout", "-q", "-b", "next"]);
    std::fs::write(root.join("other.txt"), "two\n").unwrap();
    git(root, &["commit", "-qam", "next"]);
    fixture.review(&[]);
    fixture.expect(0);
}

fn edit(root: &Path, change: impl FnOnce(&mut serde_json::Value)) {
    rewrite(root, |payload| {
        let mut review: serde_json::Value = serde_json::from_str(&payload).unwrap();
        change(&mut review);
        review.to_string()
    });
}

/// The highest severity anyone gave it counts while its line stands.
#[test]
fn a_later_milder_report_does_not_lower_a_high_finding() {
    let fixture = Fixture::new();
    let root = fixture.root();
    fixture.commit("HIGHBUG();");
    fixture.review(&[]);
    std::fs::write(root.join("other.txt"), "two\n").unwrap();
    git(root, &["commit", "-qam", "unrelated"]);
    fixture.review(&["--full"]);
    rewrite(root, |payload| payload.replace("\"high\"", "\"medium\""));
    assert_eq!(fixture.expect(1)["open"][0]["severity"], "high");
}

#[test]
fn a_review_that_blocked_and_cannot_be_read_is_not_passed_over() {
    let fixture = Fixture::new();
    let root = fixture.root();
    fixture.commit("fine();");
    fixture.review(&[]);
    edit(root, |review| {
        review["change_set"]["base_oid"] = "0123456789012345678901234567890123456789".into();
        review["gate"]["status"] = "block".into();
        review["gate"]["blocking_findings"] = serde_json::json!(["analyzer:nox:1"]);
    });
    fixture.review(&["--full"]);
    assert_eq!(fixture.expect(2)["not_reviewed"][0]["reason"], "unreadable");
}

/// Every id the gate blocked on ends in the answer, through a finding that
/// carries it or on its own.
#[test]
fn a_blocking_id_no_shown_finding_carries_stays_open() {
    let fixture = Fixture::new();
    let root = fixture.root();
    fixture.commit("MEDIUM();");
    fixture.review(&[]);
    edit(root, |review| {
        let mut merged = review["findings"][0].clone();
        merged["id"] = "find_merged".into();
        review["policy_findings"] = serde_json::json!([merged]);
        review["gate"]["status"] = "block".into();
        review["gate"]["blocking_findings"] = serde_json::json!(["find_merged"]);
    });
    let open = fixture.expect(1);
    let shown = open["open"]
        .as_array()
        .unwrap()
        .iter()
        .find(|finding| finding["id"] != "find_merged")
        .unwrap();
    fixture.label(shown, &shown["snapshot_id"], "false-positive");
    let answer = fixture.expect(1);
    assert_eq!(answer["open"][0]["id"], "find_merged", "{answer:#}");
}
