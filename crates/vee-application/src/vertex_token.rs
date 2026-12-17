//! A fresh Vertex AI access token for reviews that outlive one (ADR 0071).
//!
//! A Google access token lasts an hour. When the operator sets
//! `VEE_VERTEX_TOKEN_FROM_GCLOUD=true`, Vee asks `gcloud auth
//! print-access-token` for `GOOGLE_VERTEX_ACCESS_TOKEN` and asks again once
//! the token it holds is 45 minutes old, so each provider request carries a
//! live token. gcloud keeps the credential and refreshes it itself.

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Set to `true` in Vee's environment to mint Vertex tokens with gcloud.
pub(crate) const FROM_GCLOUD: &str = "VEE_VERTEX_TOKEN_FROM_GCLOUD";

/// How long a minted token is reused: well inside its one-hour lifetime,
/// so a request that starts just before the limit still finishes in time.
const REUSE_FOR: Duration = Duration::from_secs(45 * 60);

/// The longest a token may be; Google's are a few hundred bytes.
const MAX_TOKEN_BYTES: usize = 8192;

/// How long gcloud may take to print a token. It runs under the lock every
/// request waits on, so a gcloud that hangs must not stall the review.
const MINT_TIMEOUT: Duration = Duration::from_secs(30);

/// gcloud's launcher: a batch file on Windows, which `Command` runs only
/// when it is named with its extension.
const GCLOUD: &str = if cfg!(windows) {
    "gcloud.cmd"
} else {
    "gcloud"
};

pub(crate) struct Minted {
    token: String,
    at: Instant,
}

static MINTED: Mutex<Option<Minted>> = Mutex::new(None);

/// `name` from Vee's own environment, for a provider's `env_allowlist`.
/// `GOOGLE_VERTEX_ACCESS_TOKEN` comes from gcloud when the operator asks
/// for it; a failure is reported and leaves the variable unset, so the
/// request fails with Vertex's 401 rather than a stale token.
/// Whether [`operator_env`] would give `name` a value, without minting a
/// token: the check before any request must not run gcloud.
pub(crate) fn operator_env_is_set(name: &str) -> bool {
    (name == vee_core::VERTEX_ACCESS_TOKEN && minting_enabled(|name| std::env::var(name).ok()))
        || std::env::var(name).is_ok()
}

pub(crate) fn operator_env(name: &str) -> Option<String> {
    if name == vee_core::VERTEX_ACCESS_TOKEN && minting_enabled(|name| std::env::var(name).ok()) {
        return match reuse_or_mint(&MINTED, Instant::now(), || mint_with(Path::new(GCLOUD))) {
            Ok(token) => Some(token),
            Err(error) => {
                eprintln!("warning: {error}");
                None
            }
        };
    }
    std::env::var(name).ok()
}

/// The token to send with a request that was prepared with `prepared`.
/// Requests are prepared when a review starts and may wait in the queue
/// past the token's hour, so under the gcloud opt-in each one takes the
/// token held when it is sent, minted again once it is 45 minutes old.
pub(crate) fn at_send(prepared: String) -> Result<String, String> {
    token_at_send(
        &MINTED,
        Instant::now(),
        minting_enabled(|name| std::env::var(name).ok()),
        prepared,
        || mint_with(Path::new(GCLOUD)),
    )
}

pub(crate) fn token_at_send(
    minted: &Mutex<Option<Minted>>,
    now: Instant,
    enabled: bool,
    prepared: String,
    mint: impl FnOnce() -> Result<String, String>,
) -> Result<String, String> {
    if !enabled {
        return Ok(prepared);
    }
    reuse_or_mint(minted, now, mint)
}

fn minting_enabled(get: impl Fn(&str) -> Option<String>) -> bool {
    get(FROM_GCLOUD).is_some_and(|value| value.trim() == "true")
}

fn reuse_or_mint(
    minted: &Mutex<Option<Minted>>,
    now: Instant,
    mint: impl FnOnce() -> Result<String, String>,
) -> Result<String, String> {
    let mut minted = minted
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(held) = minted.as_ref() {
        if now.saturating_duration_since(held.at) < REUSE_FOR {
            return Ok(held.token.clone());
        }
    }
    let token = mint()?;
    *minted = Some(Minted {
        token: token.clone(),
        at: now,
    });
    Ok(token)
}

/// Runs `<program> auth print-access-token`. Its error output is dropped:
/// it may name accounts or paths, and the token is never echoed.
fn mint_with(program: &Path) -> Result<String, String> {
    mint_within(program, MINT_TIMEOUT)
}

fn mint_within(program: &Path, timeout: Duration) -> Result<String, String> {
    use std::io::Read;
    let mut command = Command::new(program);
    command
        .args(["auth", "print-access-token"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Its own group, so a timeout reaches gcloud's Python as well.
        command.process_group(0);
    }
    let mut child = command.spawn().map_err(|_| {
        format!(
            "{FROM_GCLOUD} is set, but gcloud could not be run to mint a Vertex AI access token"
        )
    })?;
    // Read on another thread, so a full pipe cannot stall the wait below.
    let mut stdout = child.stdout.take().expect("stdout is piped");
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut output = Vec::new();
        let read = (&mut stdout)
            .take(MAX_TOKEN_BYTES as u64 + 1)
            .read_to_end(&mut output);
        let _ = sender.send(read.map(|_| output));
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => {
                kill_tree(&mut child);
                return Err(format!(
                    "gcloud auth print-access-token did not answer within {} seconds",
                    timeout.as_secs_f32().ceil() as u64
                ));
            }
        }
    };
    if !status.success() {
        return Err(
            "gcloud auth print-access-token failed; sign gcloud in (for example with google-github-actions/auth and setup-gcloud)".into(),
        );
    }
    // A process gcloud left behind may hold the pipe open; do not wait on it.
    let output = receiver
        .recv_timeout(Duration::from_secs(1))
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default();
    String::from_utf8(output)
        .ok()
        .map(|token| token.trim().to_owned())
        .filter(|token| {
            !token.is_empty()
                && token.len() <= MAX_TOKEN_BYTES
                && token.bytes().all(|byte| byte.is_ascii_graphic())
        })
        .ok_or_else(|| "gcloud printed no usable access token".into())
}

/// Ends gcloud and everything it started. On Windows `gcloud.cmd` runs
/// Python as a child of `cmd.exe`; killing only `cmd.exe` would leave Python
/// holding stdout, and with it the reader thread, alive.
fn kill_tree(child: &mut std::process::Child) {
    #[cfg(unix)]
    // SAFETY: kill(2) takes no pointers; the child leads its own group.
    unsafe {
        libc::kill(-(child.id() as i32), libc::SIGKILL);
    }
    #[cfg(windows)]
    {
        // The system's own taskkill, not one found on PATH.
        let system = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        let _ = Command::new(Path::new(&system).join("System32").join("taskkill.exe"))
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minting_is_the_operators_explicit_choice() {
        assert!(!minting_enabled(|_| None));
        assert!(!minting_enabled(|_| Some("1".into())));
        assert!(minting_enabled(|_| Some("true".into())));
    }

    #[test]
    fn a_token_is_reused_until_it_is_45_minutes_old_then_minted_again() {
        let minted = Mutex::new(None);
        let start = Instant::now();
        let first = reuse_or_mint(&minted, start, || Ok("first".into())).unwrap();
        assert_eq!(first, "first");
        let reused = reuse_or_mint(&minted, start + Duration::from_secs(44 * 60), || {
            panic!("a 44-minute-old token is reused")
        })
        .unwrap();
        assert_eq!(reused, "first");
        let fresh = reuse_or_mint(&minted, start + Duration::from_secs(46 * 60), || {
            Ok("second".into())
        })
        .unwrap();
        assert_eq!(fresh, "second", "a review past the hour gets a live token");
    }

    #[test]
    fn a_failed_mint_keeps_no_token() {
        let minted = Mutex::new(None);
        let error = reuse_or_mint(&minted, Instant::now(), || Err("no".into())).unwrap_err();
        assert_eq!(error, "no");
        assert!(minted.lock().unwrap().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn gcloud_is_asked_for_the_token_and_its_answer_is_checked() {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        let script = |name: &str, body: &str| {
            let path = directory.path().join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
            path
        };
        let good = script(
            "gcloud-good",
            r#"[ "$1 $2" = "auth print-access-token" ] && echo ya29.fresh-token || exit 9"#,
        );
        assert_eq!(mint_with(&good).unwrap(), "ya29.fresh-token");
        let signed_out = script(
            "gcloud-out",
            "echo 'ERROR: account me@example.com' >&2; exit 1",
        );
        let error = mint_with(&signed_out).unwrap_err();
        assert!(error.contains("sign gcloud in"), "{error}");
        assert!(!error.contains("me@example.com"), "{error}");
        let garbage = script("gcloud-garbage", "printf 'two words\\n'");
        assert!(mint_with(&garbage).is_err());
        assert!(mint_with(&directory.path().join("missing")).is_err());
    }

    /// A hung gcloud (a credential helper waiting for input, a metadata
    /// server probe off GCP) must not hold the lock every reviewer waits on.
    #[cfg(unix)]
    #[test]
    fn a_gcloud_that_hangs_is_given_up_on() {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("gcloud-hangs");
        std::fs::write(&path, "#!/bin/sh\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        let started = Instant::now();
        let error = mint_within(&path, Duration::from_millis(300)).unwrap_err();
        assert!(error.contains("did not answer"), "{error}");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
    }

    /// A timeout ends what gcloud started too, not only gcloud itself.
    #[cfg(unix)]
    #[test]
    fn a_gcloud_given_up_on_leaves_nothing_running() {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        let late = directory.path().join("late");
        let path = directory.path().join("gcloud-forks");
        std::fs::write(
            &path,
            format!(
                "#!/bin/sh\n(sleep 1; echo late > '{}') &\nexec sleep 30\n",
                late.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(mint_within(&path, Duration::from_millis(300)).is_err());
        std::thread::sleep(Duration::from_secs(3));
        assert!(!late.exists(), "gcloud's child outlived the timeout");
    }

    /// `gcloud.cmd` runs its work in a child of `cmd.exe`; a timeout must
    /// end that child as well.
    #[cfg(windows)]
    #[test]
    fn a_gcloud_given_up_on_leaves_nothing_running() {
        let directory = tempfile::tempdir().unwrap();
        let late = directory.path().join("late.txt");
        std::fs::write(
            directory.path().join("later.cmd"),
            "@echo off\r\nping -n 4 127.0.0.1 >nul\r\necho late> \"%~dp0late.txt\"\r\n",
        )
        .unwrap();
        let path = directory.path().join("gcloud.cmd");
        std::fs::write(
            &path,
            "@echo off\r\nstart \"\" /b \"%~dp0later.cmd\"\r\nping -n 60 127.0.0.1 >nul\r\n",
        )
        .unwrap();
        let error = mint_within(&path, Duration::from_millis(1500)).unwrap_err();
        assert!(error.contains("did not answer"), "{error}");
        std::thread::sleep(Duration::from_secs(6));
        assert!(!late.exists(), "gcloud's child outlived the timeout");
    }

    /// Requests are prepared at the start of a review and may be sent much
    /// later. Each one takes the token held when it is sent, minted again
    /// once 45 minutes old, not the token it was prepared with.
    #[test]
    fn a_request_prepared_early_is_sent_with_a_live_token() {
        let minted = Mutex::new(None);
        let start = Instant::now();
        // Preparation, as review.rs does through operator_env.
        let prepared = reuse_or_mint(&minted, start, || Ok("first".into())).unwrap();
        let soon = token_at_send(
            &minted,
            start + Duration::from_secs(10 * 60),
            true,
            prepared.clone(),
            || panic!("a 10-minute-old token is reused"),
        )
        .unwrap();
        assert_eq!(soon, "first");
        let late = token_at_send(
            &minted,
            start + Duration::from_secs(70 * 60),
            true,
            prepared.clone(),
            || Ok("second".into()),
        )
        .unwrap();
        assert_eq!(
            late, "second",
            "a request queued past the hour gets a live token"
        );
        // Without the opt-in the operator's own token is sent as prepared.
        let own = token_at_send(
            &minted,
            start + Duration::from_secs(70 * 60),
            false,
            "own".into(),
            || panic!("nothing is minted without the opt-in"),
        )
        .unwrap();
        assert_eq!(own, "own");
        // A failed mint at send time fails the request, not with a stale token.
        let stale = Mutex::new(None);
        reuse_or_mint(&stale, start, || Ok("first".into())).unwrap();
        assert!(token_at_send(
            &stale,
            start + Duration::from_secs(70 * 60),
            true,
            prepared,
            || Err("gcloud failed".into())
        )
        .is_err());
    }
}
