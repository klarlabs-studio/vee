//! Vee does its whole job alone: with only the system's programs on PATH, an
//! empty home and none of the tools it can work with. Those are the user's
//! choice, and one that is missing is named.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};

const SYSTEM_PATH: &str = "/usr/bin:/bin";
/// Tools of the same makers, and scanners Vee can use when they are there.
const NOT_NEEDED: &[&str] = &[
    "nox", "warden", "mnemos", "kiln", "netrun", "rollops", "scout", "roady", "tokenops",
    "coverctl", "relicta", "gitleaks", "semgrep", "trivy", "ollama",
];

struct Machine {
    directory: tempfile::TempDir,
}

impl Machine {
    fn new() -> Self {
        for tool in NOT_NEEDED {
            for directory in SYSTEM_PATH.split(':') {
                let found = Path::new(directory).join(tool);
                assert!(!found.exists(), "{} would prove nothing", found.display());
            }
        }
        let machine = Self {
            directory: tempfile::tempdir().unwrap(),
        };
        for directory in ["home", "repository"] {
            std::fs::create_dir(machine.directory.path().join(directory)).unwrap();
        }
        machine.git(&["init", "-q", "-b", "main"]);
        machine
    }

    fn repository(&self) -> std::path::PathBuf {
        self.directory.path().join("repository")
    }

    fn command(&self, program: &str) -> Command {
        let mut command = Command::new(program);
        command
            .current_dir(self.repository())
            .env_clear()
            .env("PATH", SYSTEM_PATH)
            .env("HOME", self.directory.path().join("home"))
            // Port 9 (discard) has no Ollama.
            .env("OLLAMA_HOST", "127.0.0.1:9")
            .env("NO_COLOR", "1");
        // A coverage build writes its profile to this path, and otherwise into
        // the reviewed repository.
        if let Some(profile) = std::env::var_os("LLVM_PROFILE_FILE") {
            command.env("LLVM_PROFILE_FILE", profile);
        }
        command
    }

    fn vee(&self, args: &[&str]) -> Output {
        self.command(env!("CARGO_BIN_EXE_vee"))
            .args(args)
            .output()
            .unwrap()
    }

    fn git(&self, args: &[&str]) {
        let output = self
            .command("git")
            .args(["-c", "user.name=Vee test"])
            .args(["-c", "user.email=vee@example.invalid"])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}: {}", text(&output));
    }

    fn write(&self, path: &str, content: &str) {
        let path = self.repository().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    /// Give the user a reviewer of their own, a program that reports each line
    /// containing BUG, as any agent could, and commit the first version.
    fn with_a_reviewer(self, policy: &str) -> Self {
        let reviewer = self.directory.path().join("reviewer");
        std::fs::write(
            &reviewer,
            "#!/bin/sh\ninput=$(cat)\ncase \"$input\" in\n  *BUG*) printf '%s' '{\"schema_version\":1,\"findings\":[{\"category\":\"correctness\",\"severity\":\"high\",\"confidence\":95,\"rationale\":\"The result is dropped here.\",\"path\":\"app.py\",\"line\":2}]}' ;;\n  *) printf '%s' '{\"schema_version\":1,\"findings\":[]}' ;;\nesac\n",
        )
        .unwrap();
        std::fs::set_permissions(&reviewer, std::fs::Permissions::from_mode(0o755)).unwrap();
        let config = self.directory.path().join("home/.config/vee");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(
            config.join("config.yaml"),
            format!(
                "version: 1\ntrusted_base: {{ ref: main }}\nproviders:\n  default: {{ kind: cli, executable: {} }}\n",
                reviewer.display()
            ),
        )
        .unwrap();
        self.write(".gitignore", ".vee/\n");
        self.write("reviewer.md", "Review the change.\n");
        self.write(
            ".vee.yaml",
            &format!("version: 1\nreviewers:\n  correctness: {{ provider: default, instructions_file: reviewer.md }}\n{policy}"),
        );
        self.write("app.py", "a = 1\n");
        self.git(&["add", "."]);
        self.git(&["commit", "-qm", "base"]);
        self
    }

    fn review(&self) -> (Option<i32>, serde_json::Value) {
        let output = self.vee(&["review", "--base", "main", "--gate", "--output", "json"]);
        let review = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|_| panic!("no review: {}", text(&output)));
        (output.status.code(), review)
    }
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn vee_does_its_whole_job_without_any_other_tool() {
    // Without anything to review with, it says what would do.
    let empty = Machine::new();
    let init = empty.vee(&["init", "--no-input"]);
    assert!(!init.status.success());
    let said = text(&init);
    for choice in ["Ollama", "Codex", "Claude Code", "ANTHROPIC_API_KEY"] {
        assert!(said.contains(choice), "{choice} is not offered: {said}");
    }

    let machine = Machine::new().with_a_reviewer(
        "verification:\n  tests:\n    executable: /bin/sh\n    args: [-c, \"grep -q 'a = ' app.py\"]\npolicy:\n  required_verifications: [tests]\n",
    );
    let doctor = machine.vee(&["doctor"]);
    assert_eq!(doctor.status.code(), Some(0), "{}", text(&doctor));

    // It finds the defect, blocks, keeps the finding, and passes the fix.
    machine.write("app.py", "a = 1\nBUG()\n");
    let verified = machine.vee(&["verify", "--profile", "tests", "--base", "main"]);
    assert_eq!(verified.status.code(), Some(0), "{}", text(&verified));
    let (code, review) = machine.review();
    assert_eq!(code, Some(1), "{review:#}");
    assert_eq!(review["gate"]["status"], "block", "{review:#}");
    assert_eq!(review["findings"].as_array().unwrap().len(), 1);
    assert!(machine.repository().join(".vee/vee.sqlite").is_file());

    machine.write("app.py", "a = 1\nresult = compute()\n");
    let verified = machine.vee(&["verify", "--profile", "tests", "--base", "main"]);
    assert_eq!(verified.status.code(), Some(0), "{}", text(&verified));
    let (code, review) = machine.review();
    assert_eq!(code, Some(0), "{review:#}");
    assert_eq!(review["gate"]["status"], "pass", "{review:#}");
}

/// A scanner the user requires and does not have. The review still runs and
/// reports what it finds; the gate says which check is missing and never
/// passes without it.
#[test]
fn a_required_scanner_that_is_missing_is_named() {
    let machine = Machine::new().with_a_reviewer(
        "verification:\n  nox:\n    executable: nox\n    args: [scan, .]\n    sarif: { block_levels: [error] }\npolicy:\n  required_verifications: [nox]\n",
    );
    machine.write("app.py", "a = 1\nb = 2\n");
    let verified = machine.vee(&["verify", "--profile", "nox", "--base", "main"]);
    assert_eq!(verified.status.code(), Some(2), "{}", text(&verified));
    assert!(
        text(&verified).contains("\"nox\" was not found"),
        "{}",
        text(&verified)
    );

    let review = machine.vee(&["review", "--base", "main", "--gate"]);
    let said = text(&review);
    assert_eq!(review.status.code(), Some(2), "{said}");
    assert!(said.contains("vee verify --profile nox"), "{said}");
    let (_, review) = machine.review();
    assert_eq!(review["gate"]["status"], "incomplete", "{review:#}");
    assert_eq!(review["analysis_complete"], true, "{review:#}");
}
