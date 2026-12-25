//! Who gave a label (#165): a person (`--reviewer`) or an agent
//! (`--agent`), declared, never both. Agents' labels are kept apart; what
//! Vee learns from (the category history here) counts only people's, and
//! neither a duplicate nor "true, but not worth a change" counts as
//! accepted or rejected. Several labels of one review go in together, or
//! none.

#![cfg(unix)]

use std::fs;
use std::path::Path;
use std::process::Command;

fn vee() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_vee"));
    command
        .env("NO_COLOR", "1")
        .env_remove("VEE_STORE")
        .env_remove("VEE_AGENT_REVIEW");
    command
}

struct Fixture {
    _dir: tempfile::TempDir,
}

impl Fixture {
    fn root(&self) -> &Path {
        self._dir.path()
    }

    /// A repository whose reviewer reports two findings in one category.
    fn new() -> Self {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let git = |args: &[&str]| {
            assert!(Command::new("git")
                .arg("-C")
                .arg(root)
                .args(args)
                .status()
                .unwrap()
                .success());
        };
        git(&["init", "-q"]);
        git(&["config", "user.email", "vee@example.invalid"]);
        git(&["config", "user.name", "Vee test"]);
        fs::write(root.join(".gitignore"), "/.vee/\n/provider\n/reviewer.md\n").unwrap();
        fs::write(root.join("src.rs"), "fn a() {}\nfn b() {}\n").unwrap();
        git(&["add", ".gitignore", "src.rs"]);
        git(&["commit", "-qm", "baseline"]);
        fs::write(root.join("src.rs"), "fn a() { 1 }\nfn b() { 2 }\n").unwrap();
        fs::write(root.join("reviewer.md"), "Review the changed code.\n").unwrap();
        let provider = root.join("provider");
        fs::write(
            &provider,
            "#!/bin/sh\ncat >/dev/null\nprintf '%s' '{\"schema_version\":1,\"findings\":[{\"category\":\"style\",\"severity\":\"low\",\"confidence\":90,\"rationale\":\"Name the first value.\",\"path\":\"src.rs\",\"line\":1},{\"category\":\"style\",\"severity\":\"low\",\"confidence\":90,\"rationale\":\"Name the second value.\",\"path\":\"src.rs\",\"line\":2}]}'\n",
        )
        .unwrap();
        let mut permissions = fs::metadata(&provider).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&provider, permissions).unwrap();
        fs::write(
            root.join(".vee.yaml"),
            format!(
                "version: 1\nreview:\n  include: ['*.rs']\nproviders:\n  fake: {{ kind: cli, executable: {} }}\nreviewers:\n  correctness: {{ provider: fake, instructions_file: reviewer.md }}\n",
                provider.display()
            ),
        )
        .unwrap();
        Self { _dir: dir }
    }

    fn review(&self) -> serde_json::Value {
        let output = vee()
            .args(["review", "--working-tree", "--output", "json"])
            .current_dir(self.root())
            .output()
            .unwrap();
        serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)))
    }

    fn vee(&self, args: &[&str]) -> std::process::Output {
        vee().args(args).current_dir(self.root()).output().unwrap()
    }
}

fn text(output: &std::process::Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn a_label_is_given_by_a_person_or_an_agent_never_both() {
    let fixture = Fixture::new();
    let review = fixture.review();
    let finding = review["findings"][0]["id"].as_str().unwrap();
    let snapshot = review["snapshot_id"].as_str().unwrap();
    let set = |by: &[&str]| {
        let mut args = vec![
            "findings",
            "feedback",
            "set",
            finding,
            "--snapshot",
            snapshot,
            "--label",
            "confirmed",
            "--reason",
            "checked",
            "--output",
            "json",
        ];
        args.extend_from_slice(by);
        fixture.vee(&args)
    };
    let both = set(&["--reviewer", "dev", "--agent", "triage"]);
    assert!(!both.status.success(), "{}", text(&both));
    let neither = set(&[]);
    assert!(!neither.status.success(), "{}", text(&neither));
    let agent = set(&["--agent", "triage"]);
    assert!(agent.status.success(), "{}", text(&agent));
    let stored: serde_json::Value = serde_json::from_slice(&agent.stdout).unwrap();
    assert_eq!(stored["source"], "agent");
    assert_eq!(stored["reviewer"], "triage");
    let person = set(&["--reviewer", "dev"]);
    let stored: serde_json::Value = serde_json::from_slice(&person.stdout).unwrap();
    assert_eq!(stored["source"], "person");
}

/// The category history learns from people's labels only, and counts
/// neither a duplicate nor "not worth a change".
#[test]
fn history_learns_only_from_peoples_labels_that_judge_the_finding() {
    let fixture = Fixture::new();
    let first = fixture.review();
    let one = first["findings"][0]["id"].as_str().unwrap().to_owned();
    let two = first["findings"][1]["id"].as_str().unwrap().to_owned();
    let snapshot = first["snapshot_id"].as_str().unwrap().to_owned();
    for (finding, label, by, extra) in [
        (&one, "false-positive", ["--agent", "triage"], None),
        (&one, "not-worth-changing", ["--reviewer", "dev"], None),
        (&two, "duplicate", ["--reviewer", "dev"], Some(one.as_str())),
    ] {
        let mut args = vec![
            "findings",
            "feedback",
            "set",
            finding,
            "--snapshot",
            &snapshot,
            "--label",
            label,
            "--reason",
            "checked",
        ];
        args.extend_from_slice(&by);
        if let Some(other) = extra {
            args.extend_from_slice(&["--duplicate-of", other]);
        }
        let output = fixture.vee(&args);
        assert!(output.status.success(), "{label}: {}", text(&output));
    }
    let second = fixture.review();
    assert_eq!(
        second["finding_history"][&one]["accepted"], 0,
        "{}",
        second["finding_history"]
    );
    assert_eq!(
        second["finding_history"][&one]["rejected"], 0,
        "{}",
        second["finding_history"]
    );
}

#[test]
fn a_batch_stores_every_label_or_none_and_names_the_bad_entry() {
    let fixture = Fixture::new();
    let review = fixture.review();
    let one = review["findings"][0]["id"].as_str().unwrap();
    let two = review["findings"][1]["id"].as_str().unwrap();
    let snapshot = review["snapshot_id"].as_str().unwrap();
    let batch = fixture.root().join("batch.json");
    fs::write(
        &batch,
        serde_json::json!([
            {"id": one, "snapshot": snapshot, "label": "confirmed", "reason": "checked"},
            {"id": "no-such-finding", "snapshot": snapshot, "label": "confirmed", "reason": "checked"}
        ])
        .to_string(),
    )
    .unwrap();
    let batch_arg = batch.to_str().unwrap();
    let bad = fixture.vee(&[
        "findings", "feedback", "batch", "--input", batch_arg, "--agent", "triage",
    ]);
    assert!(!bad.status.success());
    assert!(text(&bad).contains("entry 2"), "{}", text(&bad));
    let listed = fixture.vee(&["findings", "feedback", "list", "--output", "json"]);
    let listed: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap();
    assert_eq!(listed["feedback"], serde_json::json!([]), "nothing stored");
    fs::write(
        &batch,
        serde_json::json!([
            {"id": one, "snapshot": snapshot, "label": "confirmed", "reason": "checked"},
            {"id": two, "snapshot": snapshot, "label": "duplicate", "reason": "same", "duplicate_of": one}
        ])
        .to_string(),
    )
    .unwrap();
    let good = fixture.vee(&[
        "findings", "feedback", "batch", "--input", batch_arg, "--agent", "triage", "--output",
        "json",
    ]);
    assert!(good.status.success(), "{}", text(&good));
    let stored: serde_json::Value = serde_json::from_slice(&good.stdout).unwrap();
    assert_eq!(stored.as_array().unwrap().len(), 2);
    assert_eq!(stored[1]["duplicate_of"], one);
    assert!(stored
        .as_array()
        .unwrap()
        .iter()
        .all(|label| label["source"] == "agent"));
}

/// The document says it too: `duplicate_of` comes with `duplicate` and
/// with no other label.
#[test]
fn the_feedback_schema_ties_duplicate_of_to_the_duplicate_label() {
    let schema: serde_json::Value = serde_json::from_str(include_str!(
        "../../../schemas/finding-feedback-v1.schema.json"
    ))
    .unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let label = |label: &str, duplicate_of: Option<&str>| {
        let mut document = serde_json::json!({
            "schema_version": 1, "feedback_id": "f", "finding_id": "a", "snapshot_id": "s",
            "label": label, "reason": "r", "reviewer": "dev", "source": "person",
            "created_at": "2026-12-25 10:00:00"
        });
        if let Some(other) = duplicate_of {
            document["duplicate_of"] = other.into();
        }
        validator.is_valid(&document)
    };
    assert!(label("duplicate", Some("b")));
    assert!(!label("duplicate", None));
    assert!(!label("confirmed", Some("b")));
    assert!(label("confirmed", None));
}
