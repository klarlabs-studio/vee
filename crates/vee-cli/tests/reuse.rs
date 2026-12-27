//! A local review of a change that was reviewed before (ADR 0083): the same
//! content is not sent to the model again, whatever commit it is in, and the
//! output says so. A provider without its key sends nothing.

#![cfg(unix)]

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Fixture {
    dir: tempfile::TempDir,
}

/// The rest of every file, so that changes at its two ends do not meet.
const REST: &str = "// 2\n// 3\n// 4\n// 5\n// 6\n// 7\n// 8\n// 9\n";

const POLICY: &str = "policy: { block_severities: [high], minimum_confidence: 80 }\n";

impl Fixture {
    /// `main` with three files; `work` changes the first two of them.
    fn new() -> Self {
        let fixture = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        let root = fixture.root();
        fs::create_dir(&root).unwrap();
        fs::write(
            fixture.path("user-config.yaml"),
            "version: 1\ntrusted_base: working-tree\n",
        )
        .unwrap();
        let provider = fixture.path("provider");
        fs::write(
            &provider,
            format!(
                "#!/bin/sh\n[ \"$1\" = --version ] && {{ echo fake 1.0; exit 0; }}\ncat >/dev/null\necho call >> '{}'\nprintf '%s' '{{\"schema_version\":1,\"findings\":[{{\"category\":\"correctness\",\"severity\":\"low\",\"confidence\":90,\"rationale\":\"The first value is never read.\",\"path\":\"a.rs\",\"line\":1}}]}}'\n",
                fixture.path("calls").display()
            ),
        )
        .unwrap();
        executable(&provider);
        fixture.git(&["init", "-q", "-b", "main"]);
        fs::write(root.join(".gitignore"), "/.vee/\n").unwrap();
        fs::write(root.join("reviewer.md"), "Review the changed code.\n").unwrap();
        fixture.configure(POLICY);
        for name in ["a.rs", "b.rs", "other.rs"] {
            fs::write(root.join(name), format!("fn one() {{}}\n{REST}")).unwrap();
        }
        fixture.commit("baseline");
        fixture.git(&["checkout", "-q", "-b", "work"]);
        fs::write(root.join("a.rs"), format!("fn one() {{ 1 }}\n{REST}")).unwrap();
        fs::write(root.join("b.rs"), format!("fn one() {{ 2 }}\n{REST}")).unwrap();
        fixture.commit("change");
        fixture
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn root(&self) -> PathBuf {
        self.path("repository")
    }

    fn configure(&self, more: &str) {
        fs::write(
            self.root().join(".vee.yaml"),
            format!(
                "version: 1\nreview:\n  include: ['*.rs']\nproviders:\n  fake: {{ kind: cli, executable: '{}', version_args: [--version] }}\nreviewers:\n  correctness: {{ provider: fake, instructions_file: reviewer.md }}\n{more}",
                self.path("provider").display()
            ),
        )
        .unwrap();
    }

    fn git_in(&self, directory: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .arg("-C")
            .arg(directory)
            .args([
                "-c",
                "user.email=vee@example.invalid",
                "-c",
                "user.name=Vee test",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}: {}", text(&output));
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    fn git(&self, args: &[&str]) -> String {
        self.git_in(&self.root(), args)
    }

    fn commit(&self, message: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", message]);
    }

    fn calls(&self) -> usize {
        fs::read_to_string(self.path("calls")).map_or(0, |calls| calls.lines().count())
    }

    fn vee(&self, directory: &Path, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_vee"))
            .args(args)
            .current_dir(directory)
            .env("NO_COLOR", "1")
            .env("VEE_CONFIG", self.path("user-config.yaml"))
            .env_remove("VEE_STORE")
            .env_remove("OPENAI_API_KEY")
            .output()
            .unwrap()
    }

    /// The text of a review against `main`, and the model calls it made.
    fn review(&self, more: &[&str]) -> (String, usize) {
        let before = self.calls();
        let output = self.vee(
            &self.root(),
            &[&["review", "--base", "main"], more].concat(),
        );
        assert!(output.status.success(), "{}", text(&output));
        (text(&output), self.calls() - before)
    }
}

fn executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let mut permissions = fs::metadata(path).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).unwrap();
}

/// Everything a person sees, on one line, so wrapping does not matter.
fn text(output: &Output) -> String {
    [&output.stdout, &output.stderr]
        .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn the_same_change_in_another_commit_is_not_reviewed_again() {
    let fixture = Fixture::new();
    let (first, calls) = fixture.review(&[]);
    assert_eq!(calls, 1, "{first}");
    assert!(!first.contains("Reused"), "{first}");

    fixture.git(&["commit", "-q", "--amend", "-m", "another message"]);
    let (again, calls) = fixture.review(&[]);
    assert_eq!(calls, 0, "{again}");
    // Nobody takes it for a new review.
    let version = format!("by vee {}", env!("CARGO_PKG_VERSION"));
    for part in ["Reused", " UTC ", &version, "no new cost"] {
        assert!(again.contains(part), "{part:?} is missing: {again}");
    }
    assert!(again.contains("The first value is never read."), "{again}");
    assert!(!again.contains("the base has moved"), "{again}");

    // A reuse of the reuse still names the review that asked the model.
    let source = |text: &str| {
        let at = text
            .find("(review rev_")
            .unwrap_or_else(|| panic!("{text}"));
        text[at..].split(')').next().unwrap().to_owned()
    };
    fixture.git(&["commit", "-q", "--amend", "-m", "a third message"]);
    let (third, calls) = fixture.review(&[]);
    assert_eq!(calls, 0, "{third}");
    assert_eq!(source(&third), source(&again));
}

#[test]
fn a_review_counts_after_a_rebase_and_says_that_the_base_moved() {
    let fixture = Fixture::new();
    let old_base = fixture.git(&["rev-parse", "main"]);
    fixture.review(&[]);
    fixture.git(&["checkout", "-q", "main"]);
    fs::write(fixture.root().join("other.rs"), "fn one() { 3 }\n").unwrap();
    fs::write(fixture.root().join("new.rs"), "fn new() {}\n").unwrap();
    fixture.commit("somebody else");
    fixture.git(&["checkout", "-q", "work"]);
    fixture.git(&["rebase", "-q", "main"]);

    let (text, calls) = fixture.review(&[]);
    assert_eq!(calls, 0, "{text}");
    let base = format!("against base {}", &old_base[..7]);
    for part in [&base, "the base has moved", "2 other files changed"] {
        assert!(text.contains(part), "{part:?} is missing: {text}");
    }
}

#[test]
fn a_changed_file_is_reviewed_again() {
    let fixture = Fixture::new();
    fixture.review(&[]);
    fs::write(fixture.root().join("b.rs"), "fn one() { 4 }\n").unwrap();
    fixture.commit("more");
    let (text, calls) = fixture.review(&[]);
    assert_eq!(calls, 1, "{text}");
    assert!(text.contains("Reused in part: 1 of 2"), "{text}");
    assert!(!text.contains("no new cost"), "{text}");
}

#[test]
fn a_change_of_the_base_of_a_changed_file_is_reviewed_again() {
    let fixture = Fixture::new();
    fixture.review(&[]);
    fixture.git(&["checkout", "-q", "main"]);
    fs::write(
        fixture.root().join("a.rs"),
        format!("fn one() {{}}\n{REST}fn two() {{}}\n"),
    )
    .unwrap();
    fixture.commit("the same file");
    fixture.git(&["checkout", "-q", "work"]);
    fixture.git(&["rebase", "-q", "main"]);
    let (text, calls) = fixture.review(&[]);
    assert_eq!(calls, 1, "{text}");
}

#[test]
fn another_policy_or_instruction_is_another_review() {
    for change in ["policy", "instructions"] {
        let fixture = Fixture::new();
        fixture.review(&[]);
        match change {
            "policy" => fixture
                .configure("policy: { block_severities: [critical], minimum_confidence: 80 }\n"),
            _ => fs::write(fixture.root().join("reviewer.md"), "Look for races.\n").unwrap(),
        }
        let (text, calls) = fixture.review(&[]);
        assert_eq!(calls, 1, "{change}: {text}");
        assert!(!text.contains("Reused"), "{change}: {text}");
    }
}

/// A new Vee may ask the model differently. The saved review is changed to
/// one of another version, and to one from before reviews named it.
#[test]
fn a_review_by_another_vee_is_not_reused() {
    for update in [
        "json_set(payload, '$.vee_version', '0.0.1')",
        "json_remove(payload, '$.vee_version')",
    ] {
        let fixture = Fixture::new();
        fixture.review(&[]);
        let store = rusqlite::Connection::open(fixture.root().join(".vee/vee.sqlite")).unwrap();
        let version: Option<String> = store
            .query_row(
                "SELECT json_extract(payload, '$.vee_version') FROM reviews",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(version.as_deref(), Some(env!("CARGO_PKG_VERSION")));
        store
            .execute(&format!("UPDATE reviews SET payload = {update}"), [])
            .unwrap();
        drop(store);
        fixture.git(&["commit", "-q", "--amend", "-m", "another message"]);
        let (text, calls) = fixture.review(&[]);
        assert_eq!(calls, 1, "{update}: {text}");
    }
}

#[test]
fn full_reviews_everything_again() {
    let fixture = Fixture::new();
    fixture.review(&[]);
    fixture.git(&["commit", "-q", "--amend", "-m", "another message"]);
    let (text, calls) = fixture.review(&["--full"]);
    assert_eq!(calls, 1, "{text}");
    assert!(!text.contains("Reused"), "{text}");
}

/// The way a gate runs it: every time in a new worktree that is thrown away.
#[test]
fn a_review_outlives_its_worktree_in_the_main_store() {
    let fixture = Fixture::new();
    for (round, expected) in [1, 0].into_iter().enumerate() {
        let worktree = fixture.path(&format!("worktree-{round}"));
        let directory = worktree.to_str().unwrap();
        fixture.git(&["worktree", "add", "-q", "--detach", directory, "work"]);
        let before = fixture.calls();
        let output = Command::new(env!("CARGO_BIN_EXE_vee"))
            .args(["review", "--base", "main"])
            .current_dir(&worktree)
            .env("NO_COLOR", "1")
            .env("VEE_CONFIG", fixture.path("user-config.yaml"))
            .env("VEE_STORE", "main")
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", text(&output));
        assert_eq!(
            fixture.calls() - before,
            expected,
            "round {round}: {}",
            text(&output)
        );
        fixture.git(&["worktree", "remove", "--force", directory]);
        fixture.git(&["commit", "-q", "--amend", "-m", "another message"]);
    }
}

/// A loopback server that answers every request with no findings, and keeps
/// what it received.
fn api_server() -> (u16, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let received = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = received.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 8192];
            loop {
                let read = stream.read(&mut buffer).unwrap_or(0);
                request.extend_from_slice(&buffer[..read]);
                let seen = String::from_utf8_lossy(&request).to_ascii_lowercase();
                let whole = seen.split_once("\r\n\r\n").is_some_and(|(head, body)| {
                    let length = head
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length: "))
                        .and_then(|length| length.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    body.len() >= length
                });
                if read == 0 || whole {
                    break;
                }
            }
            log.lock()
                .unwrap()
                .push(String::from_utf8_lossy(&request).into_owned());
            let body =
                r#"{"choices":[{"message":{"content":"{\"schema_version\":1,\"findings\":[]}"}}]}"#;
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (port, received)
}

#[test]
fn an_api_provider_sends_nothing_without_its_key_and_nothing_twice() {
    let fixture = Fixture::new();
    let (port, received) = api_server();
    let path = fixture.root().join(".vee.yaml");
    let config = fs::read_to_string(&path).unwrap();
    let (before, after) = config.split_once("  fake: ").unwrap();
    let rest = after.split_once('\n').unwrap().1;
    fs::write(
        &path,
        format!("{before}  fake: {{ kind: openai_compatible, endpoint: 'http://127.0.0.1:{port}/v1/chat/completions', model: some-model, egress: local, env_allowlist: [OPENAI_API_KEY] }}\n{rest}"),
    )
    .unwrap();
    let review = |key: Option<&str>| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_vee"));
        command
            .args(["review", "--base", "main", "--gate"])
            .current_dir(fixture.root())
            .env("NO_COLOR", "1")
            .env("VEE_CONFIG", fixture.path("user-config.yaml"))
            .env_remove("OPENAI_API_KEY");
        if let Some(key) = key {
            command.env("OPENAI_API_KEY", key);
        }
        command.output().unwrap()
    };
    let requests = || received.lock().unwrap().len();

    for key in [None, Some(""), Some("  ")] {
        let output = review(key);
        assert_eq!(requests(), 0, "{key:?}: {}", text(&output));
        assert_eq!(output.status.code(), Some(2), "{key:?}: {}", text(&output));
        assert!(
            text(&output).contains("OPENAI_API_KEY is not set"),
            "{key:?}: {}",
            text(&output)
        );
        assert!(
            text(&output).contains("nothing was sent"),
            "{key:?}: {}",
            text(&output)
        );
    }

    let output = review(Some("a-key"));
    assert_eq!(output.status.code(), Some(0), "{}", text(&output));
    assert_eq!(requests(), 1);
    fixture.git(&["commit", "-q", "--allow-empty", "-m", "another commit"]);
    let output = review(Some("a-key"));
    assert_eq!(output.status.code(), Some(0), "{}", text(&output));
    assert_eq!(requests(), 1, "{}", text(&output));
    // The key's value is part of the configuration: without it, this is
    // another review, and that one is refused.
    let output = review(None);
    assert_eq!(output.status.code(), Some(2), "{}", text(&output));
    assert_eq!(requests(), 1);

    // Another model is another reviewer.
    let config = fs::read_to_string(&path).unwrap();
    fs::write(
        &path,
        config.replace("model: some-model", "model: another-model"),
    )
    .unwrap();
    let output = review(Some("a-key"));
    assert_eq!(output.status.code(), Some(0), "{}", text(&output));
    assert_eq!(requests(), 2, "{}", text(&output));
}

/// #230: a finding of a file that did not change is taken over without anybody
/// looking at it again, so every output says so.
#[test]
fn a_finding_that_was_taken_over_says_so() {
    let fixture = Fixture::new();
    let (first, _) = fixture.review(&[]);
    assert!(!first.contains("taken over"), "{first}");
    // Only the other file changes; the finding is in `a.rs`.
    let other = format!("fn one() {{ 3 }}\n{REST}");
    fs::write(fixture.root().join("b.rs"), other).unwrap();
    fixture.commit("change b.rs");
    let output = fixture.vee(
        &fixture.root(),
        &["review", "--base", "main", "--output", "json"],
    );
    let second: serde_json::Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("{error}: {}", text(&output)));
    let taken_over = &second["findings"][0];
    assert_eq!(taken_over["path"], "a.rs");
    assert_eq!(
        second["carried"]["finding_ids"],
        serde_json::json!([taken_over["id"]])
    );
    let (shown, calls) = fixture.review(&[]);
    assert_eq!(calls, 0);
    assert!(
        shown.contains("1 finding was taken over from the earlier review")
            && shown.contains("a.rs:1. A full review settles this."),
        "{shown}"
    );
    // A full review looks again.
    let (full, _) = fixture.review(&["--full"]);
    assert!(!full.contains("taken over"), "{full}");
}
