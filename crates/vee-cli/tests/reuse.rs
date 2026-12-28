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

/// #225: two problems at one place are two findings, whatever they share.
#[test]
fn two_problems_at_one_line_are_two_findings() {
    let fixture = Fixture::new();
    let provider = fixture.path("provider");
    let at_line = |rationale: &str| {
        format!(
            r#"{{"category":"security","severity":"high","confidence":95,"rationale":"{rationale}","path":"a.rs","line":1}}"#
        )
    };
    fs::write(
        &provider,
        format!(
            "#!/bin/sh\n[ \"$1\" = --version ] && {{ echo fake 1.0; exit 0; }}\ncat >/dev/null\nprintf '%s' '{{\"schema_version\":1,\"findings\":[{},{}]}}'\n",
            at_line("The log writer blocks forever when the destination is a named pipe without a reader, because the open has no cancellation."),
            at_line("An existing symbolic link at that path lets an untrusted step overwrite another file with command output and change its permissions."),
        ),
    )
    .unwrap();
    executable(&provider);
    let output = fixture.vee(
        &fixture.root(),
        &["review", "--base", "main", "--output", "json"],
    );
    let review: serde_json::Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("{error}: {}", text(&output)));
    let findings = review["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 2, "{review}");
    assert_ne!(findings[0]["id"], findings[1]["id"]);
}

/// A provider that reports a finding in `a.rs` once, resting on `b.rs`, and
/// then only answers what it is asked: `fixed`, with the quote in `answer`, or
/// nothing. It keeps its last request.
fn reports_once(fixture: &Fixture) {
    let provider = fixture.path("provider");
    fs::write(
        &provider,
        format!(
            r#"#!/bin/sh
[ "$1" = --version ] && {{ echo fake 1.0; exit 0; }}
input=$(cat)
printf '%s' "$input" > '{dir}/request'
echo call >> '{dir}/calls'
if [ "$(wc -l < '{dir}/calls')" -eq 1 ]; then
  printf '%s' '{{"schema_version":1,"findings":[{{"category":"correctness","severity":"high","confidence":95,"rationale":"The limit is too low for this caller.","path":"a.rs","line":1,"cited_lines":[{{"path":"b.rs","quote":"fn one() {{ 2 }}"}}]}}]}}'
elif [ -f '{dir}/answer' ]; then
  id=$(printf '%s' "$input" | grep -o '"id":"find_[^"]*"' | head -1 | cut -d'"' -f4)
  printf '{{"schema_version":1,"findings":[],"carried_verdicts":[{{"finding_id":"%s","verdict":"fixed","quote":"%s"}}]}}' "$id" "$(cat '{dir}/answer')"
else
  printf '%s' '{{"schema_version":1,"findings":[]}}'
fi
"#,
            dir = fixture.dir.path().display()
        ),
    )
    .unwrap();
    executable(&provider);
}

/// #230: the finding is in `a.rs`, its cause in `b.rs`, and only `b.rs` is
/// fixed. The finding is taken over, but not as if nothing had happened: it
/// says where it is from, and the reviewer that reads the fix is asked about it
/// in the same request.
#[test]
fn a_finding_whose_cause_was_in_another_file_is_not_just_repeated() {
    let fixture = Fixture::new();
    reports_once(&fixture);
    let review = || {
        let output = fixture.vee(
            &fixture.root(),
            &["review", "--base", "main", "--output", "json", "--gate"],
        );
        let review: serde_json::Value = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|error| panic!("{error}: {}", text(&output)));
        let shown = fixture.vee(
            &fixture.root(),
            &["reviews", "show", review["review_id"].as_str().unwrap()],
        );
        (output.status.code(), review, text(&shown))
    };
    let fix = |line: &str| {
        fs::write(fixture.root().join("b.rs"), format!("{line}\n{REST}")).unwrap();
        fixture.commit("fix b.rs only");
    };
    let (code, first, shown) = review();
    assert_eq!(code, Some(1), "{shown}");
    let id = first["findings"][0]["id"].clone();
    assert!(!shown.contains("taken over"), "{shown}");

    // Nobody answers. The finding stays and blocks, and says where it is from.
    fix("fn one() { 30 }");
    let (code, second, shown) = review();
    assert_eq!(second["findings"][0]["id"], id);
    assert_eq!(second["carried"]["finding_ids"], serde_json::json!([id]));
    assert!(
        shown.contains("1 finding was taken over from the earlier review")
            && shown.contains("a.rs:1"),
        "{shown}"
    );
    assert!(shown.contains("A full review settles this"), "{shown}");
    assert_eq!(code, Some(1), "{shown}");
    let request: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(fixture.path("request")).unwrap()).unwrap();
    let asked = &request["carried_elsewhere"][0];
    assert_eq!(asked["id"], id);
    assert_eq!(asked["path"], "a.rs");
    assert!(asked["source"].as_str().unwrap().contains("fn one() { 1 }"));
    let sent: Vec<_> = request["context_files"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|file| file.get("context_role").is_none())
        .map(|file| &file["path"])
        .collect();
    assert_eq!(sent, ["b.rs"], "the unchanged file is not sent again");

    // `fixed`, with a line that did not change: it stays.
    fs::write(fixture.path("answer"), "// 5").unwrap();
    fix("fn one() { 40 }");
    assert_eq!(review().1["findings"][0]["id"], id);

    // `fixed`, with a line of the change that the earlier review saw already.
    fix("fn one() { 41 }\nfn seen() { 1 }");
    review();
    fs::write(fixture.path("answer"), "fn seen() { 1 }").unwrap();
    fix("fn one() { 42 }\nfn seen() { 1 }");
    assert_eq!(review().1["findings"][0]["id"], id);

    // `fixed`, with the changed line of the other file: it is gone.
    fs::write(fixture.path("answer"), "fn one() { 50 }").unwrap();
    fix("fn one() { 50 }");
    let (code, last, shown) = review();
    assert_eq!(last["findings"], serde_json::json!([]), "{shown}");
    assert_eq!(last["carried_fixes"][0]["path"], "b.rs");
    assert_eq!(last["carried"]["findings"], 0);
    assert_eq!(code, Some(0));
    assert_eq!(
        fixture.calls(),
        6,
        "asked in the request that is sent anyway"
    );
}

/// #230: `correctness` is asked about its finding in `a.rs` and answers
/// `fixed` with a changed line of `other.rs`, which only `second` was sent.
/// Nobody can close a finding with a line they were not sent.
#[test]
fn a_reviewer_cannot_close_a_finding_with_a_line_it_was_not_sent() {
    let fixture = Fixture::new();
    let provider = fixture.path("provider");
    fs::write(
        &provider,
        format!(
            r#"#!/bin/sh
[ "$1" = --version ] && {{ echo fake 1.0; exit 0; }}
input=$(cat)
case "$input" in
  *'"reviewer_id":"second"'*) printf '%s' '{{"schema_version":1,"findings":[]}}' ;;
  *'"carried_elsewhere":'*)
    id=$(printf '%s' "$input" | grep -o '"id":"find_[^"]*"' | head -1 | cut -d'"' -f4)
    printf '{{"schema_version":1,"findings":[],"carried_verdicts":[{{"finding_id":"%s","verdict":"fixed","quote":"%s"}}]}}' "$id" "$(cat '{dir}/answer')" ;;
  *) printf '%s' '{{"schema_version":1,"findings":[{{"category":"correctness","severity":"high","confidence":95,"rationale":"The limit is too low.","path":"a.rs","line":1}}]}}' ;;
esac
"#,
            dir = fixture.dir.path().display()
        ),
    )
    .unwrap();
    executable(&provider);
    let config = format!(
        "version: 1\nproviders:\n  fake: {{ kind: cli, executable: '{}', version_args: [--version] }}\nreviewers:\n  correctness: {{ provider: fake, instructions_file: reviewer.md, include: [a.rs, b.rs] }}\n  second: {{ provider: fake, instructions_file: reviewer.md, include: ['**'], exclude: [a.rs, b.rs] }}\n{POLICY}",
        provider.display()
    );
    fs::write(fixture.root().join(".vee.yaml"), config).unwrap();
    fixture.commit("two reviewers");
    let review = |b: &str, other: &str, answer: &str| {
        for (name, line) in [("b.rs", b), ("other.rs", other)] {
            fs::write(fixture.root().join(name), format!("{line}\n{REST}")).unwrap();
        }
        fs::write(fixture.path("answer"), answer).unwrap();
        fixture.commit("push");
        let output = fixture.vee(
            &fixture.root(),
            &["review", "--base", "main", "--output", "json", "--gate"],
        );
        let review: serde_json::Value = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|error| panic!("{error}: {}", text(&output)));
        (
            output.status.code(),
            review["findings"].as_array().unwrap().len(),
        )
    };
    assert_eq!(review("fn b() { 1 }", "fn o() { 1 }", ""), (Some(1), 1));
    // It changed, but the reviewer that answers did not get it.
    assert_eq!(
        review("fn b() { 2 }", "fn o() { 2 }", "fn o() { 2 }"),
        (Some(1), 1)
    );
    // The changed line it was sent does close the finding.
    assert_eq!(
        review("fn b() { 3 }", "fn o() { 3 }", "fn b() { 3 }"),
        (Some(0), 0)
    );
}

/// #230: the questions keep to the limit on files, and a finding nobody is
/// asked about stays.
#[test]
fn a_finding_nobody_can_be_asked_about_stays() {
    let fixture = Fixture::new();
    reports_once(&fixture);
    let config = fs::read_to_string(fixture.root().join(".vee.yaml"))
        .unwrap()
        .replace("review:\n", "review:\n  max_context_files: 2\n");
    fs::write(fixture.root().join(".vee.yaml"), config).unwrap();
    fixture.commit("two files at most");
    let review = || {
        let output = fixture.vee(
            &fixture.root(),
            &["review", "--base", "main", "--output", "json"],
        );
        let review: serde_json::Value = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|error| panic!("{error}: {}", text(&output)));
        let request: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(fixture.path("request")).unwrap()).unwrap();
        (review["findings"].as_array().unwrap().len(), request)
    };
    let change = |names: &[&str], value: u32| {
        for name in names {
            let line = format!("fn one() {{ {value} }}\n{REST}");
            fs::write(fixture.root().join(name), line).unwrap();
        }
        fixture.commit("change");
    };
    assert_eq!(review().0, 1);
    // One file is read again, so there is room for the question.
    change(&["b.rs"], 30);
    let (findings, request) = review();
    assert_eq!(findings, 1);
    assert!(request["carried_elsewhere"].is_array());
    // Two are, and there is none.
    change(&["b.rs", "other.rs"], 40);
    let (findings, request) = review();
    assert_eq!(findings, 1);
    assert!(request.get("carried_elsewhere").is_none());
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

/// #233: the finding is in `a.rs`, and removing a line of `b.rs` fixes it.
#[test]
fn removing_a_line_in_another_file_can_settle_a_finding() {
    let fixture = Fixture::new();
    reports_once(&fixture);
    let write = |text: &str, message: &str| {
        fs::write(fixture.root().join("b.rs"), format!("{text}{REST}")).unwrap();
        fixture.commit(message);
    };
    let review = || -> serde_json::Value {
        let output = fixture.vee(
            &fixture.root(),
            &["review", "--base", "main", "--output", "json"],
        );
        let review: serde_json::Value = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|error| panic!("{error}: {}", text(&output)));
        // The next review builds only on one that was completed.
        assert_eq!(review["analysis_complete"], true, "{}", text(&output));
        review
    };
    let request = || -> serde_json::Value {
        serde_json::from_str(&fs::read_to_string(fixture.path("request")).unwrap()).unwrap()
    };
    write("reset_limits(all);\nfn one() { 2 }\n", "reset the limits");
    assert_eq!(review()["findings"].as_array().unwrap().len(), 1);
    fs::write(fixture.path("answer"), "reset_limits(all);").unwrap();

    // The line only moved: it is not sent, and quoting it settles nothing.
    write(
        "fn one() { 2 }\n  reset_limits(\n    all);\n",
        "move the line",
    );
    assert_eq!(review()["findings"].as_array().unwrap().len(), 1);
    assert!(request().get("removed_since_earlier_review").is_none());

    // It goes back to one line. Quoting it now would prove something, as a
    // line the change added, so nobody answers this time.
    fs::remove_file(fixture.path("answer")).unwrap();
    write("fn one() { 3 }\nreset_limits(all);\n", "one line again");
    assert_eq!(review()["findings"].as_array().unwrap().len(), 1);

    // Then it is gone.
    fs::write(fixture.path("answer"), "reset_limits(all);").unwrap();
    write("fn one() { 3 }\n", "do not reset the limits");
    let last = review();
    assert_eq!(
        request()["removed_since_earlier_review"][0]["lines"],
        serde_json::json!([{"line": 2, "text": "reset_limits(all);"}])
    );
    assert_eq!(last["findings"], serde_json::json!([]), "{last}");
    assert_eq!(last["carried_fixes"][0]["path"], "b.rs");
    assert_eq!(last["carried_fixes"][0]["removed"], true);
}
