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
        std::fs::write(
            &provider,
            format!(
                "#!/bin/sh\ninput=$(cat)\nif [ -e '{}' ]; then {none}; exit 0; fi\ncase \"$input\" in\n  *FAIL*) exit 1 ;;\n  *CRIT*) {} ;;\n  *MEDIUM*) {} ;;\n  *LOW*) {} ;;\n  *) {none} ;;\nesac\n",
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
    fixture.expect(0);

    // A change after the review is a version nobody reviewed.
    fixture.commit("other();");
    assert_eq!(fixture.clean().0, 2);
}

#[test]
fn a_finding_stays_until_its_line_changes_however_silent_later_runs_are() {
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
