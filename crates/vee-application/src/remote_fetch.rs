//! Fetches from the repository's own remote in CI, authenticated with the
//! hosting token Vee already holds (#148).
//!
//! The review job checks out with `persist-credentials: false`, so its
//! write token is never on disk for later steps. Vee's own fetches (signed
//! reviews, a base commit the checkout lacks) still need it on a private
//! repository. The token reaches git only through `GIT_CONFIG_*` in the
//! environment of that one git process, as an `http.<url>.extraheader`
//! scoped to the remote's URL; never in argv, a file, a log or an error.

use std::path::Path;
use std::process::Command;

use base64::Engine as _;

/// Authentication for fetches from `origin`, when it is the repository on
/// the host CI names.
pub(crate) struct RemoteFetchAuth {
    /// `origin`'s URL, the scope of the header.
    remote_url: String,
    /// The secret forms that must never be shown: the token and the header.
    token: String,
    header: String,
}

impl RemoteFetchAuth {
    /// Authentication for `origin` in `root` with the token in `token_env`,
    /// or `None` when the token is unset or `origin` is not an `https` URL
    /// on `host`. `host` comes from the CI runner, never from the repository.
    pub(crate) fn for_origin(root: &Path, token_env: &str, host: &str) -> Option<Self> {
        let token = std::env::var(token_env)
            .ok()
            .filter(|token| !token.trim().is_empty())?;
        let output = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["remote", "get-url", "origin"])
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let remote_url = String::from_utf8(output.stdout).ok()?.trim().to_owned();
        Self::for_remote(remote_url, token, host)
    }

    fn for_remote(remote_url: String, token: String, host: &str) -> Option<Self> {
        let parsed = url::Url::parse(&remote_url).ok()?;
        // `host` is `name` or `name:port`, as CI gives it; a missing port
        // and 443 are the same, and any other port must match (#152).
        let expected = url::Url::parse(&format!("https://{host}/")).ok()?;
        if parsed.scheme() != "https"
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.host_str().is_none()
            || parsed.host_str() != expected.host_str()
            || parsed.port_or_known_default() != expected.port_or_known_default()
        {
            return None;
        }
        let basic =
            base64::engine::general_purpose::STANDARD.encode(format!("x-access-token:{token}"));
        Some(Self {
            remote_url,
            token,
            header: format!("AUTHORIZATION: basic {basic}"),
        })
    }

    /// Give `command`, a git process, the header for `origin`'s URL only,
    /// after any `GIT_CONFIG_*` entries it already has.
    fn apply(&self, command: &mut Command) {
        let index = std::env::var("GIT_CONFIG_COUNT")
            .ok()
            .and_then(|count| count.parse::<usize>().ok())
            .unwrap_or(0);
        command
            .env("GIT_CONFIG_COUNT", (index + 1).to_string())
            .env(
                format!("GIT_CONFIG_KEY_{index}"),
                format!("http.{}.extraheader", self.remote_url),
            )
            .env(format!("GIT_CONFIG_VALUE_{index}"), &self.header);
    }

    /// `text` with the token and the header taken out.
    pub(crate) fn redact(&self, text: &str) -> String {
        let basic = self
            .header
            .strip_prefix("AUTHORIZATION: basic ")
            .unwrap_or(&self.header);
        text.replace(&self.header, "[redacted]")
            .replace(basic, "[redacted]")
            .replace(&self.token, "[redacted]")
    }
}

/// The `git fetch` process for [`fetch`].
fn git_fetch_command(root: &Path, auth: Option<&RemoteFetchAuth>, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    command.arg("-C").arg(root).arg("fetch").args(args);
    // Never ask on a terminal: a CI job has none, and a prompt would hang.
    command.env("GIT_TERMINAL_PROMPT", "0");
    // git's messages in English, so that a missing ref is recognised (#152).
    command.env("LC_ALL", "C");
    if let Some(auth) = auth {
        auth.apply(&mut command);
    }
    command
}

/// Run `git fetch` with `args` in `root`, authenticated by `auth` when
/// given. The error holds git's message, with any secret taken out.
pub(crate) fn fetch(
    root: &Path,
    auth: Option<&RemoteFetchAuth>,
    args: &[&str],
) -> Result<(), String> {
    let output = git_fetch_command(root, auth, args)
        .output()
        .map_err(|error| format!("running git: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    Err(match auth {
        Some(auth) => auth.redact(&message),
        None => message,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn auth(remote: &str, host: &str) -> Option<RemoteFetchAuth> {
        RemoteFetchAuth::for_remote(remote.into(), "ghs_secret-token".into(), host)
    }

    #[test]
    fn only_an_https_origin_on_the_ci_host_gets_the_token() {
        assert!(auth("https://github.com/team/repo.git", "github.com").is_some());
        assert!(auth("https://GitHub.com/team/repo", "github.com").is_some());
        for (remote, host) in [
            ("https://evil.example/team/repo.git", "github.com"),
            (
                "https://github.com.evil.example/team/repo.git",
                "github.com",
            ),
            ("http://github.com/team/repo.git", "github.com"),
            ("git@github.com:team/repo.git", "github.com"),
            ("https://someone@github.com/team/repo.git", "github.com"),
            ("file:///tmp/repo", "github.com"),
        ] {
            assert!(auth(remote, host).is_none(), "{remote}");
        }
    }

    /// GitHub Enterprise on its own port: `GITHUB_SERVER_URL` gives
    /// `host:port`. The port must match; none and 443 are the same (#152).
    #[test]
    fn the_port_of_the_ci_host_must_match_the_origins() {
        for (remote, host) in [
            (
                "https://git.example.com:8443/team/repo.git",
                "git.example.com:8443",
            ),
            ("https://git.example.com/team/repo.git", "git.example.com"),
            (
                "https://git.example.com:443/team/repo.git",
                "git.example.com",
            ),
            (
                "https://git.example.com/team/repo.git",
                "git.example.com:443",
            ),
        ] {
            assert!(auth(remote, host).is_some(), "{remote} on {host}");
        }
        for (remote, host) in [
            (
                "https://git.example.com:9443/team/repo.git",
                "git.example.com:8443",
            ),
            (
                "https://git.example.com/team/repo.git",
                "git.example.com:8443",
            ),
            (
                "https://git.example.com:8443/team/repo.git",
                "git.example.com",
            ),
        ] {
            assert!(auth(remote, host).is_none(), "{remote} on {host}");
        }
    }

    /// git's "couldn't find remote ref" is read in English, whatever the
    /// runner's locale (#152).
    #[test]
    fn git_answers_in_english() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let bare = root.join("remote.git");
        assert!(Command::new("git")
            .args(["init", "-q", "--bare"])
            .arg(&bare)
            .status()
            .unwrap()
            .success());
        let clone = root.join("clone");
        std::fs::create_dir_all(&clone).unwrap();
        for args in [
            vec!["init", "-q"],
            vec!["remote", "add", "origin", bare.to_str().unwrap()],
        ] {
            assert!(Command::new("git")
                .arg("-C")
                .arg(&clone)
                .args(&args)
                .status()
                .unwrap()
                .success());
        }
        let mut command = git_fetch_command(&clone, None, &["origin", "refs/notes/none"]);
        let environment: Vec<(String, Option<String>)> = command
            .get_envs()
            .map(|(name, value)| {
                (
                    name.to_string_lossy().into_owned(),
                    value.map(|value| value.to_string_lossy().into_owned()),
                )
            })
            .collect();
        assert!(environment.contains(&("LC_ALL".into(), Some("C".into()))));
        let output = command.env("LANG", "de_DE.UTF-8").output().unwrap();
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("couldn't find remote ref"),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn the_header_is_scoped_to_the_remote_and_passed_in_the_environment() {
        let auth = auth("https://github.com/team/repo.git", "github.com").unwrap();
        let mut command = Command::new("git");
        command.env_remove("GIT_CONFIG_COUNT");
        auth.apply(&mut command);
        let environment: Vec<(String, String)> = command
            .get_envs()
            .filter_map(|(name, value)| {
                Some((name.to_str()?.to_owned(), value?.to_str()?.to_owned()))
            })
            .collect();
        let value = |name: &str| {
            environment
                .iter()
                .find(|(key, _)| key.starts_with(name))
                .map(|(_, value)| value.clone())
        };
        assert_eq!(
            value("GIT_CONFIG_KEY_").as_deref(),
            Some("http.https://github.com/team/repo.git.extraheader")
        );
        assert!(value("GIT_CONFIG_VALUE_")
            .unwrap()
            .starts_with("AUTHORIZATION: basic "));
        assert!(command
            .get_args()
            .all(|arg| !arg.to_string_lossy().contains("ghs_secret-token")));
    }

    /// A fetch that fails shows git's message, never the token (#148).
    #[test]
    fn a_failing_fetch_never_shows_the_token() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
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
        // Nothing listens on port 9, so the fetch fails.
        git(&[
            "remote",
            "add",
            "origin",
            "https://127.0.0.1:9/team/repo.git",
        ]);
        let auth = RemoteFetchAuth::for_remote(
            "https://127.0.0.1:9/team/repo.git".into(),
            "ghs_secret-token".into(),
            "127.0.0.1:9",
        )
        .unwrap();
        let basic =
            base64::engine::general_purpose::STANDARD.encode("x-access-token:ghs_secret-token");
        let error = fetch(root, Some(&auth), &["--quiet", "origin", "refs/notes/x"]).unwrap_err();
        assert!(!error.is_empty());
        assert!(!error.contains("ghs_secret-token"), "{error}");
        assert!(!error.contains(&basic), "{error}");
        // Even when git's message quotes the secret, it is taken out.
        let quoted = auth.redact(&format!(
            "fatal: header AUTHORIZATION: basic {basic} for ghs_secret-token"
        ));
        assert!(
            !quoted.contains("ghs_secret-token") && !quoted.contains(&basic),
            "{quoted}"
        );
    }
}
