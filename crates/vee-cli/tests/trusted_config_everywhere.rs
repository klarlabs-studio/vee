//! The trusted source on every system CI runs on. `trusted_config.rs` covers
//! far more, with shell scripts and so on unix only.
//!
//! No script here: the program the branch names is `git init <folder>`, and
//! the folder shows that it ran.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Fixture {
    directory: tempfile::TempDir,
    /// The commit `origin/main` names, whose provider is `vee --version`.
    trusted: String,
}

impl Fixture {
    /// The checkout is on `feature`, which names its own provider program.
    fn new() -> Self {
        let mut fixture = Self {
            directory: tempfile::tempdir().unwrap(),
            trusted: String::new(),
        };
        std::fs::create_dir(fixture.checkout()).unwrap();
        fixture.git(&["init", "-q"]);
        fixture.git(&["symbolic-ref", "HEAD", "refs/heads/main"]);
        fixture.write("r.md", "Review the change.\n");
        fixture.write("notes.txt", "hello\n");
        let vee = env!("CARGO_BIN_EXE_vee");
        fixture.configure(vee, "--version", "--version");
        fixture.commit();
        fixture.trusted = fixture.git(&["rev-parse", "HEAD"]);
        fixture.git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        let head = "refs/remotes/origin/HEAD";
        fixture.git(&["symbolic-ref", head, "refs/remotes/origin/main"]);

        fixture.git(&["checkout", "-q", "-b", "feature"]);
        fixture.write("notes.txt", "hello again\n");
        let start = |marker: &str| {
            let folder = fixture.path(marker);
            // A version check needs one line of output and no hint on stderr,
            // which git gives when nothing names the first branch.
            format!("init, --initial-branch=main, '{}'", folder.display())
        };
        fixture.configure("git", &start("probed"), &start("reviewed"));
        fixture.commit();
        fixture
    }

    fn path(&self, name: &str) -> PathBuf {
        self.directory.path().join(name)
    }

    fn checkout(&self) -> PathBuf {
        self.path("checkout")
    }

    fn write(&self, name: &str, content: &str) {
        std::fs::write(self.checkout().join(name), content).unwrap();
    }

    fn configure(&self, program: &str, version_args: &str, args: &str) {
        self.write(
            ".vee.yaml",
            &format!(
                "version: 1\nproviders:\n  p: {{ kind: cli, executable: '{program}', version_args: [{version_args}], args: [{args}], timeout_seconds: 60, egress: local }}\nreviewers:\n  r: {{ provider: p, instructions_file: r.md }}\n"
            ),
        );
    }

    fn git(&self, args: &[&str]) -> String {
        let output = Command::new("git")
            .arg("-C")
            .arg(self.checkout())
            .args(["-c", "user.name=Vee test"])
            .args(["-c", "user.email=vee@example.invalid"])
            .args(["-c", "core.autocrlf=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}: {}", text(&output));
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    fn commit(&self) {
        self.git(&["add", "."]);
        self.git(&["commit", "-qm", "change"]);
    }

    /// Vee in the checkout, with nothing of the developer's own settings.
    fn vee(&self, trusted_base: Option<&str>, args: &[&str]) -> Output {
        let user_config = self.path("user-config.yaml");
        std::fs::write(&user_config, "version: 1\n").unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_vee"));
        command
            .args(args)
            .current_dir(self.checkout())
            .env("NO_COLOR", "1")
            .env("VEE_CONFIG", user_config)
            .env_remove("VEE_STORE")
            .env_remove("VEE_AGENT_REVIEW")
            .env_remove("VEE_TRUSTED_BASE");
        if let Some(reference) = trusted_base {
            command.env("VEE_TRUSTED_BASE", reference);
        }
        command.output().unwrap()
    }

    fn ran(&self, marker: &str) -> bool {
        is_repository(&self.path(marker))
    }
}

fn is_repository(folder: &Path) -> bool {
    folder.join(".git").is_dir()
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn a_branch_does_not_decide_which_program_starts() {
    let fixture = Fixture::new();
    let source = format!("refs/remotes/origin/main at {}", &fixture.trusted[..7]);

    let doctor = fixture.vee(None, &["doctor", "--output", "json"]);
    let said = text(&doctor);
    assert!(!fixture.ran("probed"), "{said}");
    let report: serde_json::Value = serde_json::from_slice(&doctor.stdout).unwrap();
    let steps = report["next_steps"].to_string();
    for part in ["providers.p", "not trusted and not probed", &source] {
        assert!(steps.contains(part), "{part} is missing: {said}");
    }

    let review = ["review", "--commit", "HEAD", "--output", "json"];
    let output = fixture.vee(None, &review);
    let said = text(&output);
    assert!(!fixture.ran("probed") && !fixture.ran("reviewed"), "{said}");
    assert!(
        said.contains("sets providers.p.") && said.contains(&source),
        "{said}"
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let version = report["reviewer_outcomes"][0]["provider_version"].as_str();
    assert!(version.unwrap_or_default().starts_with("vee "), "{said}");

    // The program is real: it runs once the user trusts the branch.
    let said = text(&fixture.vee(Some("feature"), &["doctor", "--output", "json"]));
    assert!(fixture.ran("probed"), "{said}");
    // In the same folder again, git would warn on stderr.
    std::fs::rename(fixture.path("probed"), fixture.path("probed-by-doctor")).unwrap();
    let said = text(&fixture.vee(Some("feature"), &review));
    assert!(fixture.ran("reviewed"), "{said}");
}
