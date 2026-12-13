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

struct Minted {
    token: String,
    at: Instant,
}

static MINTED: Mutex<Option<Minted>> = Mutex::new(None);

/// `name` from Vee's own environment, for a provider's `env_allowlist`.
/// `GOOGLE_VERTEX_ACCESS_TOKEN` comes from gcloud when the operator asks
/// for it; a failure is reported and leaves the variable unset, so the
/// request fails with Vertex's 401 rather than a stale token.
pub(crate) fn operator_env(name: &str) -> Option<String> {
    if name == vee_core::VERTEX_ACCESS_TOKEN && minting_enabled(|name| std::env::var(name).ok()) {
        return match reuse_or_mint(&MINTED, Instant::now(), || mint_with(Path::new("gcloud"))) {
            Ok(token) => Some(token),
            Err(error) => {
                eprintln!("warning: {error}");
                None
            }
        };
    }
    std::env::var(name).ok()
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
    let output = Command::new(program)
        .args(["auth", "print-access-token"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|_| {
            format!("{FROM_GCLOUD} is set, but gcloud could not be run to mint a Vertex AI access token")
        })?;
    if !output.status.success() {
        return Err(
            "gcloud auth print-access-token failed; sign gcloud in (for example with google-github-actions/auth and setup-gcloud)".into(),
        );
    }
    String::from_utf8(output.stdout)
        .ok()
        .map(|token| token.trim().to_owned())
        .filter(|token| {
            !token.is_empty()
                && token.len() <= MAX_TOKEN_BYTES
                && token.bytes().all(|byte| byte.is_ascii_graphic())
        })
        .ok_or_else(|| "gcloud printed no usable access token".into())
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
}
