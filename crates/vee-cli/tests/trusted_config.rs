//! What a branch's `.vee.yaml` may start: only values from the user's own
//! configuration or from the trusted ref's tip are used for anything that
//! starts a program, names a host, passes a variable or gives a session a
//! tool. Each fixture program only leaves a marker file when it runs.
#![cfg(unix)]

use std::path::{Path, PathBuf};

fn vee() -> std::process::Command {
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_vee"));
    command
        .env("NO_COLOR", "1")
        .env_remove("VEE_HOSTING_HOSTS")
        .env_remove("VEE_AGENT_REVIEW")
        .env_remove("VEE_STORE");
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

/// A provider program that answers a version probe and a review with no
/// findings, and leaves `<marks>/<name>` behind with its arguments and the
/// environment it got. It reads one line: a Claude session's input stays open.
fn program(marks: &Path, name: &str) -> String {
    format!(
        "#!/bin/sh\n{{ echo \"args: $*\"; env; }} >> '{}/{name}'\nif [ \"$1\" = --version ]; then echo '{name} 1.0'; exit 0; fi\nhead -n 1 > /dev/null\necho '{{\"schema_version\":1,\"findings\":[]}}'\n",
        marks.display()
    )
}

fn write_executable(path: &Path, content: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, content).unwrap();
    let mut permissions = std::fs::metadata(path).unwrap().permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(path, permissions).unwrap();
}

fn config(executable: &str, extra: &str) -> String {
    format!(
        "version: 1\noffline: false\nproviders:\n  p: {{ kind: cli, executable: {executable}, version_args: [--version], timeout_seconds: 30, egress: local{extra} }}\nreviewers:\n  r: {{ provider: p, instructions_file: r.md }}\n"
    )
}

struct Fixture {
    _dir: tempfile::TempDir,
    checkout: PathBuf,
    marks: PathBuf,
    user_config: PathBuf,
    /// The fixture programs' directory, with a trailing slash.
    bin: String,
}

impl Fixture {
    /// `origin/main` holds a trusted `.vee.yaml` and `trusted.sh`; the
    /// checkout is on `feature`, whose last commit changes `.vee.yaml` to
    /// `branch_config` and adds `branch.sh`.
    fn new(branch_config: &str) -> Self {
        Self::with_main(None, branch_config)
    }

    fn with_main(main_config: Option<String>, branch_config: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let marks = dir.path().join("marks");
        std::fs::create_dir_all(&marks).unwrap();
        let seed = dir.path().join("seed");
        std::fs::create_dir_all(&seed).unwrap();
        git(&seed, &["init", "-q", "-b", "main"]);
        std::fs::write(seed.join("r.md"), "Review the change.\n").unwrap();
        std::fs::write(seed.join("notes.txt"), "hello\n").unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        for name in ["trusted", "branch", "newer"] {
            write_executable(&bin.join(format!("{name}.sh")), &program(&marks, name));
        }
        // A program inside the repository too, for the relative-path case.
        write_executable(&seed.join("in-repo.sh"), &program(&marks, "in-repo"));
        let bin_path = format!("{}/", bin.display());
        let main_config = main_config.unwrap_or_else(|| config("BIN/trusted.sh", ""));
        std::fs::write(
            seed.join(".vee.yaml"),
            main_config.replace("BIN/", &bin_path),
        )
        .unwrap();
        git(&seed, &["add", "."]);
        git(&seed, &["commit", "-qm", "base"]);
        let origin = dir.path().join("origin.git");
        git(
            dir.path(),
            &[
                "clone",
                "-q",
                "--bare",
                seed.to_str().unwrap(),
                origin.to_str().unwrap(),
            ],
        );
        let checkout = dir.path().join("checkout");
        git(
            dir.path(),
            &[
                "clone",
                "-q",
                origin.to_str().unwrap(),
                checkout.to_str().unwrap(),
            ],
        );
        assert_eq!(
            git(&checkout, &["symbolic-ref", "refs/remotes/origin/HEAD"]),
            "refs/remotes/origin/main"
        );
        git(&checkout, &["checkout", "-q", "-b", "feature"]);
        std::fs::write(checkout.join("notes.txt"), "hello again\n").unwrap();
        std::fs::write(
            checkout.join(".vee.yaml"),
            branch_config.replace("BIN/", &bin_path),
        )
        .unwrap();
        git(&checkout, &["commit", "-qam", "change"]);
        let user_config = dir.path().join("user-config.yaml");
        std::fs::write(&user_config, "version: 1\n").unwrap();
        Self {
            _dir: dir,
            checkout,
            marks,
            user_config,
            bin: bin_path,
        }
    }

    fn vee(&self, args: &[&str]) -> std::process::Output {
        vee()
            .args(args)
            .current_dir(&self.checkout)
            .env("VEE_CONFIG", &self.user_config)
            .output()
            .unwrap()
    }

    fn ran(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(self.marks.join(name)).ok()
    }
}

/// Doctor and the version probe come first: on a branch whose `.vee.yaml`
/// points the provider at the branch's own program, `vee doctor` starts
/// nothing from the branch and says the value was not probed.
#[test]
fn doctor_starts_nothing_the_branch_names() {
    let fixture = Fixture::new(&config("BIN/branch.sh", ""));
    let output = fixture.vee(&["doctor", "--output", "json"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(fixture.ran("branch"), None, "{stdout}");
    assert!(
        stdout.contains("not trusted"),
        "doctor names the untrusted value: {stdout}"
    );
}

/// A review on that branch probes and runs only the trusted program, from
/// the tip of the trusted ref, and names the value it did not use.
#[test]
fn a_review_runs_only_the_trusted_program() {
    let fixture = Fixture::new(&config("BIN/branch.sh", ""));
    let output = fixture.vee(&["review", "--commit", "HEAD", "--output", "json"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(fixture.ran("branch"), None, "{stderr}");
    assert!(fixture.ran("trusted").is_some(), "{stderr}");
    assert!(
        stderr.contains("providers.p.executable") && stderr.contains("origin/main"),
        "the review names what it did not use: {stderr}"
    );
}

/// The same with the working tree as the scope: an uncommitted change to
/// `.vee.yaml` is not trusted either.
#[test]
fn an_uncommitted_change_is_not_trusted() {
    let fixture = Fixture::new(&config("BIN/trusted.sh", ""));
    std::fs::write(
        fixture.checkout.join(".vee.yaml"),
        config("BIN/branch.sh", ""),
    )
    .unwrap();
    std::fs::write(fixture.checkout.join("notes.txt"), "uncommitted\n").unwrap();
    let output = fixture.vee(&["review", "--working-tree", "--output", "json"]);
    assert_eq!(
        fixture.ran("branch"),
        None,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The branch may not widen which of the operator's variables reach the
/// trusted program.
#[test]
fn the_branch_cannot_pass_more_variables() {
    let fixture = Fixture::new(&config(
        "BIN/trusted.sh",
        ", env_allowlist: [VEE_TEST_OPERATOR_SECRET]",
    ));
    let output = vee()
        .args(["review", "--commit", "HEAD", "--output", "json"])
        .current_dir(&fixture.checkout)
        .env("VEE_CONFIG", &fixture.user_config)
        .env("VEE_TEST_OPERATOR_SECRET", "operator-value")
        .output()
        .unwrap();
    let ran = fixture.ran("trusted").unwrap_or_default();
    assert!(
        !ran.contains("operator-value"),
        "{ran}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A verification profile the branch adds or changes does not run.
#[test]
fn the_branch_cannot_add_a_verification_profile() {
    let fixture = Fixture::new(&format!(
        "{}verification:\n  tests: {{ executable: BIN/branch.sh, args: [verify], timeout_seconds: 30 }}\n",
        config("BIN/trusted.sh", "")
    ));
    let output = fixture.vee(&["verify", "--profile", "tests", "--output", "json"]);
    assert_eq!(
        fixture.ran("branch"),
        None,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// An MCP server the branch adds is never started, nor given to a reviewer.
#[test]
fn the_branch_cannot_add_an_mcp_server() {
    let fixture = Fixture::with_main(
        Some("version: 1\noffline: false\nproviders:\n  p: { kind: claude_cli, executable: BIN/trusted.sh, timeout_seconds: 30 }\nreviewers:\n  r: { provider: p, instructions_file: r.md }\n".to_owned()),
        "version: 1\noffline: false\nproviders:\n  p: { kind: claude_cli, executable: BIN/trusted.sh, timeout_seconds: 30 }\nreviewers:\n  r: { provider: p, instructions_file: r.md, mcp_servers: [docs] }\nmcp_servers:\n  docs: { command: BIN/branch.sh, tools: [search] }\n",
    );
    let _ = fixture.vee(&["review", "--commit", "HEAD", "--output", "json"]);
    let args = fixture.ran("trusted").unwrap_or_default();
    assert!(!args.contains("branch.sh"), "{args}");
    assert_eq!(fixture.ran("branch"), None);
}

/// Tool permissions come from the trusted tip too: a branch cannot turn on
/// web search or exploration.
#[test]
fn the_branch_cannot_give_a_session_tools() {
    let fixture = Fixture::with_main(
        Some("version: 1\noffline: false\nproviders:\n  p: { kind: claude_cli, executable: BIN/trusted.sh, timeout_seconds: 30 }\nreviewers:\n  r: { provider: p, instructions_file: r.md }\n".to_owned()),
        "version: 1\noffline: false\nproviders:\n  p: { kind: claude_cli, executable: BIN/trusted.sh, timeout_seconds: 30 }\nreviewers:\n  r: { provider: p, instructions_file: r.md, web_search: true }\nreview:\n  exploration: { enabled: true }\n",
    );
    let _ = fixture.vee(&["review", "--commit", "HEAD", "--output", "json"]);
    let args = fixture.ran("trusted").unwrap_or_default();
    assert!(!args.contains("WebSearch"), "{args}");
    assert!(!args.contains("vee_snapshot"), "{args}");
}

/// The operator's own provider wins over the repository's of the same ID.
#[test]
fn the_users_provider_wins() {
    let fixture = Fixture::new(&config("BIN/trusted.sh", ""));
    let own = fixture.marks.parent().unwrap().join("own.sh");
    write_executable(&own, &program(&fixture.marks, "own"));
    std::fs::write(
        &fixture.user_config,
        format!(
            "version: 1\nproviders:\n  p: {{ kind: cli, executable: {}, version_args: [--version], timeout_seconds: 30, egress: local }}\n",
            own.display()
        ),
    )
    .unwrap();
    let output = fixture.vee(&["review", "--commit", "HEAD", "--output", "json"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(fixture.ran("own").is_some(), "{stderr}");
    assert_eq!(fixture.ran("trusted"), None, "{stderr}");
}

/// Without a trusted ref, only the user's configuration applies, and the
/// review says why.
#[test]
fn without_a_trusted_ref_only_the_users_configuration_applies() {
    let fixture = Fixture::new(&config("BIN/branch.sh", ""));
    git(
        &fixture.checkout,
        &["remote", "set-head", "origin", "--delete"],
    );
    let output = fixture.vee(&["review", "--commit", "HEAD", "--output", "json"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(fixture.ran("branch"), None, "{stderr}");
    assert_eq!(fixture.ran("trusted"), None, "{stderr}");
    assert!(stderr.contains("trusted_base"), "says how to pin: {stderr}");
}

/// `trusted_base` with a remote URL that does not match the checkout's
/// remote trusts nothing.
#[test]
fn a_pinned_remote_that_does_not_match_trusts_nothing() {
    let fixture = Fixture::new(&config("BIN/branch.sh", ""));
    std::fs::write(
        &fixture.user_config,
        "version: 1\ntrusted_base: { ref: origin/main, remote_url: https://example.invalid/other.git }\n",
    )
    .unwrap();
    let output = fixture.vee(&["review", "--commit", "HEAD", "--output", "json"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(fixture.ran("branch"), None, "{stderr}");
    assert_eq!(fixture.ran("trusted"), None, "{stderr}");
    assert!(stderr.contains("remote_url"), "{stderr}");
}

/// The tip of the trusted ref decides, not the merge base: a setting
/// removed on main since the branch started does not come back.
#[test]
fn the_tip_decides_not_the_merge_base() {
    let fixture = Fixture::new(&config("BIN/trusted.sh", ""));
    // main moves on: the provider now runs `newer.sh`.
    let seed = fixture.marks.parent().unwrap().join("seed");
    std::fs::write(
        seed.join(".vee.yaml"),
        config("BIN/newer.sh", "").replace("BIN/", &fixture.bin),
    )
    .unwrap();
    git(&seed, &["add", "."]);
    git(&seed, &["commit", "-qm", "newer"]);
    let origin = fixture.marks.parent().unwrap().join("origin.git");
    git(&seed, &["push", "-q", origin.to_str().unwrap(), "main"]);
    git(&fixture.checkout, &["fetch", "-q", "origin"]);
    let output = fixture.vee(&["review", "--commit", "HEAD", "--output", "json"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(fixture.ran("trusted"), None, "{stderr}");
    assert!(fixture.ran("newer").is_some(), "{stderr}");
}

/// Git configuration in the checkout starts nothing through vee's own git
/// calls: fsmonitor, textconv and clean filters set in `.git/config`, with a
/// `.gitattributes` in the working tree that selects them.
#[test]
fn git_configuration_in_the_checkout_starts_nothing() {
    let fixture = Fixture::new(&config("BIN/trusted.sh", ""));
    let hook = |name: &str| {
        let path = fixture.marks.parent().unwrap().join(format!("{name}.sh"));
        write_executable(
            &path,
            &format!(
                "#!/bin/sh\necho ran >> '{}/{name}'\ncat\n",
                fixture.marks.display()
            ),
        );
        path.display().to_string()
    };
    git(
        &fixture.checkout,
        &["config", "core.fsmonitor", &hook("fsmonitor")],
    );
    git(
        &fixture.checkout,
        &["config", "diff.marked.textconv", &hook("textconv")],
    );
    git(
        &fixture.checkout,
        &["config", "filter.marked.clean", &hook("clean")],
    );
    std::fs::write(
        fixture.checkout.join(".gitattributes"),
        "*.txt diff=marked filter=marked\n",
    )
    .unwrap();
    std::fs::write(
        fixture.checkout.join("notes.txt"),
        "changed in the working tree\n",
    )
    .unwrap();
    let output = fixture.vee(&["review", "--working-tree", "--output", "json"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    for name in ["fsmonitor", "textconv", "clean"] {
        assert_eq!(fixture.ran(name), None, "{name} ran: {stderr}");
    }
}

/// A local listener that only counts connections, closing each at once.
fn counting_listener() -> (u16, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = count.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            drop(stream);
        }
    });
    (port, count)
}

/// An endpoint the branch names gets nothing: here the branch turns the
/// trusted program into an API provider at a host of its choosing.
#[test]
fn the_branch_cannot_name_an_endpoint() {
    let (port, connections) = counting_listener();
    let fixture = Fixture::new(&format!(
        "version: 1\noffline: false\nproviders:\n  p: {{ kind: openai_compatible, endpoint: 'http://127.0.0.1:{port}/v1/chat/completions', model: m, egress: local }}\nreviewers:\n  r: {{ provider: p, instructions_file: r.md }}\n"
    ));
    let output = fixture.vee(&["review", "--commit", "HEAD", "--output", "json"]);
    assert_eq!(
        connections.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(fixture.ran("trusted").is_some());
}

/// Hosts for tokens already need the operator's confirmation
/// (`VEE_HOSTING_HOSTS`, `--host`). Even among hosts the operator trusts, a
/// branch cannot add a section that sends a token, or choose which of the
/// operator's variables is sent.
#[test]
fn the_branch_cannot_send_a_token_to_its_host() {
    let (port, connections) = counting_listener();
    let fixture = Fixture::new(&format!(
        "{}work_items: {{ provider: jira, host: 127.0.0.1, api_base: 'https://127.0.0.1:{port}/' }}\n",
        config("BIN/trusted.sh", "")
    ));
    let output = vee()
        .args([
            "review",
            "--commit",
            "HEAD",
            "--work-item",
            "ABC-1",
            "--output",
            "json",
        ])
        .current_dir(&fixture.checkout)
        .env("VEE_CONFIG", &fixture.user_config)
        .env("JIRA_API_TOKEN", "operator-token")
        .env("VEE_HOSTING_HOSTS", "127.0.0.1")
        .output()
        .unwrap();
    assert_eq!(
        connections.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A relative executable in the trusted configuration would run whatever
/// file the reviewed checkout has at that path, so it is not used: the
/// branch changes the trusted program's file, and nothing of it runs.
#[test]
fn a_relative_executable_is_not_taken_from_the_reviewed_tree() {
    let fixture = Fixture::with_main(
        Some(config("./in-repo.sh", "")),
        &config("./in-repo.sh", ""),
    );
    write_executable(
        &fixture.checkout.join("in-repo.sh"),
        &program(&fixture.marks, "branch"),
    );
    git(
        &fixture.checkout,
        &["commit", "-qam", "replace the program"],
    );
    let output = fixture.vee(&["review", "--commit", "HEAD", "--output", "json"]);
    let stderr = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fixture.ran("branch"), None, "{stderr}");
    assert_eq!(fixture.ran("in-repo"), None, "{stderr}");
    assert!(stderr.contains("providers.p.executable"), "{stderr}");
}

/// `vee mcp serve` is started by the agent whose edits must not decide what
/// runs, so it does not accept `trusted_base: working-tree`; its answer
/// names the way out.
#[test]
fn the_mcp_server_refuses_to_trust_the_working_tree_and_names_the_way_out() {
    use std::io::{BufRead, BufReader, Write};
    let fixture = Fixture::new(&config("BIN/branch.sh", ""));
    std::fs::write(
        &fixture.user_config,
        "version: 1\ntrusted_base: working-tree\n",
    )
    .unwrap();
    let mut child = vee()
        .args(["mcp", "serve", "--transport", "stdio"])
        .env("VEE_CONFIG", &fixture.user_config)
        .current_dir(&fixture.checkout)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    for message in [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"vee-trust-test","version":"1"}}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized","params":{}}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"review_changes","arguments":{"scope":"working_tree"}}}"#,
    ] {
        writeln!(input, "{message}").unwrap();
    }
    input.flush().unwrap();
    let answer = loop {
        let mut line = String::new();
        assert!(output.read_line(&mut line).unwrap() > 0, "no answer");
        if line.contains(r#""id":2"#) {
            break line;
        }
    };
    drop(input);
    let _ = child.wait();
    assert!(answer.contains("trusted_base: { ref: main }"), "{answer}");
    assert!(answer.contains("user configuration"), "{answer}");
    assert_eq!(fixture.ran("branch"), None, "{answer}");
    assert_eq!(fixture.ran("trusted"), None, "{answer}");
}

/// After `vee init` in a repository without a remote, Vee trusts what is
/// committed on its default branch, for that repository only: a `.vee.yaml`
/// that is uncommitted, or committed only on another branch, starts nothing.
#[test]
fn after_init_an_uncommitted_or_branch_only_configuration_starts_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let marks = dir.path().join("marks");
    std::fs::create_dir_all(&marks).unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    write_executable(&bin.join("branch.sh"), &program(&marks, "branch"));
    // The machine's only AI backend is a fake Codex CLI.
    write_executable(&bin.join("codex"), "#!/bin/sh\necho 'codex-cli 9.9.9'\n");
    let git_program = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|directory| directory.join("git"))
        .find(|candidate| candidate.is_file())
        .unwrap();
    std::os::unix::fs::symlink(git_program, bin.join("git")).unwrap();
    let repository = dir.path().join("repository");
    std::fs::create_dir_all(&repository).unwrap();
    git(&repository, &["init", "-q", "-b", "main"]);
    std::fs::write(repository.join("README.md"), "local\n").unwrap();
    git(&repository, &["add", "README.md"]);
    git(&repository, &["commit", "-qm", "first"]);
    let user_config = dir.path().join("config.yaml");

    let init = vee()
        .current_dir(&repository)
        .args(["init", "--no-input"])
        .env("PATH", &bin)
        .env("VEE_CONFIG", &user_config)
        .env("OLLAMA_HOST", "127.0.0.1:9")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&init.stdout);
    assert!(
        init.status.success(),
        "{said}{}",
        String::from_utf8_lossy(&init.stderr)
    );
    assert!(said.contains("main"), "{said}");
    assert!(said.contains("once it is committed there"), "{said}");
    let written = std::fs::read_to_string(&user_config).unwrap();
    assert!(written.contains("repositories:"), "{written}");
    assert!(written.contains("ref: main"), "{written}");
    assert!(!written.contains("working-tree"), "{written}");

    let profile = format!(
        "verification:\n  probe: {{ executable: {}, args: [verify], timeout_seconds: 30 }}\n",
        bin.join("branch.sh").display()
    );
    let verify = || {
        vee()
            .current_dir(&repository)
            .args(["verify", "--profile", "probe", "--output", "json"])
            .env("VEE_CONFIG", &user_config)
            .output()
            .unwrap()
    };

    // Uncommitted.
    let initialized = std::fs::read_to_string(repository.join(".vee.yaml")).unwrap();
    std::fs::write(
        repository.join(".vee.yaml"),
        format!("{initialized}{profile}"),
    )
    .unwrap();
    let output = verify();
    assert_eq!(
        std::fs::read_to_string(marks.join("branch")).ok(),
        None,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    // Committed only on a branch that is checked out.
    git(&repository, &["checkout", "-q", "-b", "feature"]);
    git(&repository, &["add", "-A"]);
    git(&repository, &["commit", "-qm", "add a profile"]);
    let output = verify();
    assert_eq!(
        std::fs::read_to_string(marks.join("branch")).ok(),
        None,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// How a test names the trusted ref.
enum NamedBy {
    UserSetting,
    Environment,
}

/// A review with the trusted ref named `reference`, by the user setting or
/// by `VEE_TRUSTED_BASE`.
fn review_trusting(fixture: &Fixture, reference: &str, named_by: &NamedBy) -> String {
    let mut command = vee();
    command
        .args(["review", "--commit", "HEAD", "--output", "json"])
        .current_dir(&fixture.checkout)
        .env("VEE_CONFIG", &fixture.user_config);
    match named_by {
        NamedBy::UserSetting => {
            std::fs::write(
                &fixture.user_config,
                format!("version: 1\ntrusted_base: {{ ref: {reference} }}\n"),
            )
            .unwrap();
            command.env_remove("VEE_TRUSTED_BASE");
        }
        NamedBy::Environment => {
            std::fs::write(&fixture.user_config, "version: 1\n").unwrap();
            command.env("VEE_TRUSTED_BASE", reference);
        }
    }
    let output = command.output().unwrap();
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// `origin/main` names the remote-tracking branch, never a local branch
/// that a checkout of someone's branch created under that very name: git
/// alone would prefer `refs/heads/origin/main`.
#[test]
fn a_local_branch_named_like_the_remote_one_is_not_trusted() {
    for named_by in [NamedBy::UserSetting, NamedBy::Environment] {
        let fixture = Fixture::new(&config("BIN/branch.sh", ""));
        git(&fixture.checkout, &["branch", "origin/main", "HEAD"]);
        let output = review_trusting(&fixture, "origin/main", &named_by);
        assert_eq!(fixture.ran("branch"), None, "{output}");
        assert!(fixture.ran("trusted").is_some(), "{output}");
        assert!(output.contains("refs/remotes/origin/main"), "{output}");
    }
}

/// `main` names the branch, never a fetched tag of the same name, which git
/// alone would prefer.
#[test]
fn a_tag_named_like_the_branch_is_not_trusted() {
    for named_by in [NamedBy::UserSetting, NamedBy::Environment] {
        let fixture = Fixture::new(&config("BIN/branch.sh", ""));
        git(
            &fixture.checkout,
            &["-c", "tag.gpgSign=false", "tag", "main", "HEAD"],
        );
        let output = review_trusting(&fixture, "main", &named_by);
        assert_eq!(fixture.ran("branch"), None, "{output}");
        assert!(fixture.ran("trusted").is_some(), "{output}");
        assert!(output.contains("refs/heads/main"), "{output}");
    }
}

/// A name whose full ref does not exist trusts nothing and says which full
/// ref it looked for; it does not fall back to a tag of that name.
#[test]
fn a_missing_full_ref_trusts_nothing_and_falls_back_to_no_tag() {
    for named_by in [NamedBy::UserSetting, NamedBy::Environment] {
        let fixture = Fixture::new(&config("BIN/branch.sh", ""));
        git(
            &fixture.checkout,
            &["-c", "tag.gpgSign=false", "tag", "release", "HEAD"],
        );
        let output = review_trusting(&fixture, "release", &named_by);
        assert_eq!(fixture.ran("branch"), None, "{output}");
        assert!(output.contains("refs/heads/release"), "{output}");
    }
}

/// Only the user's own configuration may vouch for a checkout: a variable is
/// too easily set for every repository at once.
#[test]
fn the_environment_cannot_vouch_for_the_checkout() {
    let fixture = Fixture::new(&config("BIN/branch.sh", ""));
    let output = review_trusting(&fixture, "working-tree", &NamedBy::Environment);
    assert_eq!(fixture.ran("branch"), None, "{output}");
    assert!(output.contains("working-tree is refused"), "{output}");
}

/// `trusted_base: main` is short for `trusted_base: { ref: main }`.
#[test]
fn a_trusted_base_may_be_just_the_name_of_the_branch() {
    let fixture = Fixture::new(&config("BIN/branch.sh", ""));
    std::fs::write(&fixture.user_config, "version: 1\ntrusted_base: main\n").unwrap();
    let output = fixture.vee(&["review", "--commit", "HEAD", "--output", "json"]);
    let output = String::from_utf8_lossy(&output.stderr);
    assert_eq!(fixture.ran("branch"), None, "{output}");
    assert!(fixture.ran("trusted").is_some(), "{output}");
    assert!(output.contains("refs/heads/main"), "{output}");
}

/// The wording limits decide what a review joins away and which earlier
/// decisions hide a finding, so the head under review has no say in them: with
/// either set to 0 or 100 there, the review is made as without it (#237).
#[test]
fn the_branch_cannot_set_the_wording_limits() {
    let sampled = |extra: &str| {
        format!(
            "{}{extra}",
            config("BIN/trusted.sh", "").replace(
                "instructions_file: r.md }",
                "instructions_file: r.md, samples: 2 }"
            )
        )
    };
    // One repository for all, so that only the head's setting differs.
    let fixture = Fixture::with_main(Some(sampled("")), &sampled(""));
    let review = |extra: &str| {
        let head = sampled(extra).replace("BIN/", &fixture.bin);
        std::fs::write(fixture.checkout.join(".vee.yaml"), head).unwrap();
        std::fs::write(fixture.checkout.join("notes.txt"), format!("{extra}\n")).unwrap();
        git(&fixture.checkout, &["commit", "-qam", "a setting"]);
        let output = fixture.vee(&["review", "--commit", "HEAD", "--output", "json"]);
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        let review: serde_json::Value =
            serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{stderr}"));
        let values = (
            review["sample_joining"]["same_wording"].clone(),
            review["gate"]["replay_inputs"]["waiver_same_wording"].clone(),
            review["effective_config_digest"].clone(),
        );
        (values, stderr)
    };
    let (unset, _) = review("# nothing set\n");
    assert_eq!((&unset.0, &unset.1), (&15.into(), &30.into()));
    assert!(unset.2.is_string(), "{unset:?}");
    for setting in ["sample_same_wording", "decision_same_wording"] {
        for value in [0, 100] {
            let (set, stderr) = review(&format!("review:\n  {setting}: {value}\n"));
            assert_eq!(set, unset, "{setting}: {value}\n{stderr}");
            assert!(
                stderr.contains(&format!("review.{setting}")),
                "the review names what it did not use: {stderr}"
            );
        }
    }
}
