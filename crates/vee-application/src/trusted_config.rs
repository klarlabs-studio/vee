//! Where the settings come from that start programs, name hosts, pass
//! variables or give a session tools (alpha.8).
//!
//! A repository's `.vee.yaml` in the reviewed tree may belong to someone
//! else's branch. Those settings are read from the committed `.vee.yaml` at
//! the tip of a trusted ref instead, chosen from sources the reviewed tree
//! cannot set, in this order:
//!
//! 1. in `vee ci`, the base commit of the CI event;
//! 2. `VEE_TRUSTED_BASE` in the environment Vee runs in (a ref);
//! 3. `trusted_base` in the operator's own configuration: a ref, optionally
//!    pinned to its remote's URL, or `working-tree` to vouch for this
//!    checkout (refused by `vee ci`, `vee hosting webhook-serve` and `vee mcp serve`);
//! 4. `refs/remotes/origin/HEAD`, the default branch as the remote reported
//!    it.
//!
//! With none of them, only the operator's own configuration may set those
//! settings.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use vee_core::TrustedBaseSetting;

/// The environment variable that names the trusted ref.
pub const TRUSTED_BASE_ENV: &str = "VEE_TRUSTED_BASE";

static CI_BASE: OnceLock<(String, String)> = OnceLock::new();
static REFUSE_WORKING_TREE: AtomicBool = AtomicBool::new(false);
static NOTICE_SHOWN: Mutex<bool> = Mutex::new(false);

/// In `vee ci`: trust the base commit of the CI event, named `label`.
pub fn trust_ci_base(oid: &str, label: &str) {
    let _ = CI_BASE.set((oid.to_owned(), label.to_owned()));
}

/// `vee ci`, `vee hosting webhook-serve` and `vee mcp serve` do not accept `working-tree`.
pub fn refuse_working_tree() {
    REFUSE_WORKING_TREE.store(true, Ordering::SeqCst);
}

/// The trusted source for the checkout at `root`, given the operator's
/// configuration file.
pub(crate) struct Resolved {
    pub source: String,
    pub yaml: Option<String>,
    pub missing: Option<String>,
    /// The operator vouched for this checkout: nothing is guarded.
    pub working_tree: bool,
}

impl Resolved {
    pub(crate) fn as_source(&self) -> Option<vee_core::TrustedSource<'_>> {
        (!self.working_tree).then(|| vee_core::TrustedSource {
            source: &self.source,
            yaml: self.yaml.as_deref(),
            missing: self.missing.as_deref(),
        })
    }
}

/// Git, with nothing in the checkout's own configuration that could start a
/// program (see `vee_git::hardened_git`).
fn git(root: &Path, args: &[&str]) -> Option<String> {
    let output = vee_git::hardened_git(root).args(args).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// The key under `repositories` for the repository at `root`.
pub fn repository_key(root: &Path) -> String {
    vee_core::paths::canonicalize(root)
        .unwrap_or_else(|_| root.to_path_buf())
        .display()
        .to_string()
}

/// `trusted_base` for this repository: its own entry under `repositories`,
/// else the one for every repository.
fn user_setting(user_config: Option<&Path>, root: &Path) -> Option<TrustedBaseSetting> {
    let raw = std::fs::read_to_string(user_config?).ok()?;
    let value: serde_yaml::Value = serde_yaml::from_str(&raw).ok()?;
    let own = value
        .get("repositories")
        .and_then(|repositories| repositories.get(repository_key(root)))
        .and_then(|settings| settings.get("trusted_base"));
    serde_yaml::from_value(own.or_else(|| value.get("trusted_base"))?.clone()).ok()
}

/// What `vee init` does about the trusted ref of the repository at `root`.
/// It never writes `working-tree`: that lets the branch under review decide
/// what Vee starts, and `vee mcp serve` refuses it.
pub enum InitTrust {
    /// `origin/HEAD` names the default branch: nothing to write.
    DefaultBranch(String),
    /// No remote, and one clear default branch with a commit: trust it for
    /// this repository.
    WriteBranch(String),
    /// Nothing clear to trust: the person adds the named setting.
    Advise(String),
}

/// The local default branch of a repository without a remote: `main` or
/// `master` if exactly one of them exists, else the only branch; `None`
/// when there is no commit or no clear choice.
fn local_default_branch(root: &Path) -> Option<String> {
    let branches: Vec<String> = git(
        root,
        &["for-each-ref", "--format=%(refname:short)", "refs/heads"],
    )?
    .lines()
    .map(str::to_owned)
    .filter(|branch| !branch.is_empty())
    .collect();
    let usual: Vec<&String> = branches
        .iter()
        .filter(|branch| *branch == "main" || *branch == "master")
        .collect();
    match (usual.as_slice(), branches.as_slice()) {
        ([only], _) => Some((*only).clone()),
        ([], [only]) => Some(only.clone()),
        _ => None,
    }
}

pub fn init_trust(root: &Path) -> InitTrust {
    if let Some(target) = git(root, &["symbolic-ref", "-q", "refs/remotes/origin/HEAD"]) {
        return InitTrust::DefaultBranch(target.trim_start_matches("refs/remotes/").to_owned());
    }
    let key = repository_key(root);
    if git(root, &["remote"]).unwrap_or_default().trim().is_empty() {
        if let Some(branch) = local_default_branch(root) {
            return InitTrust::WriteBranch(branch);
        }
        return InitTrust::Advise(format!(
            "Vee found no commit or no clear default branch here, so it vouches for nothing yet; once the branch you merge into has a commit, add to your user configuration:\nrepositories:\n  '{key}':\n    trusted_base: {{ ref: main }}\n(with your branch's name in place of main)"
        ));
    }
    InitTrust::Advise(format!(
        "Vee found no origin/HEAD here; run `git remote set-head origin --auto`, or add to your user configuration:\nrepositories:\n  '{key}':\n    trusted_base: {{ ref: origin/main }}"
    ))
}

fn missing(reason: String) -> Resolved {
    Resolved {
        source: String::new(),
        yaml: None,
        missing: Some(reason),
        working_tree: false,
    }
}

/// A full commit id: names one commit and nothing else.
fn is_full_commit_id(reference: &str) -> bool {
    matches!(reference.len(), 40 | 64) && reference.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// The remotes of the checkout at `root`.
fn remotes(root: &Path) -> Vec<String> {
    git(root, &["remote"])
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .filter(|remote| !remote.is_empty())
        .collect()
}

/// The full ref a trusted ref names, never git's own guess: git would take
/// a tag or a local branch of the same short name first. `refs/...` stays
/// as given; `<remote>/<branch>` for an existing remote is the
/// remote-tracking branch; any other name is a local branch.
fn full_ref(root: &Path, reference: &str) -> String {
    if reference.starts_with("refs/") {
        return reference.to_owned();
    }
    let remote = remotes(root)
        .into_iter()
        .filter(|remote| {
            reference
                .strip_prefix(remote.as_str())
                .is_some_and(|rest| rest.starts_with('/') && rest.len() > 1)
        })
        .max_by_key(String::len);
    match remote {
        Some(_) => format!("refs/remotes/{reference}"),
        None => format!("refs/heads/{reference}"),
    }
}

/// The remote a full remote-tracking ref belongs to.
fn remote_of(root: &Path, full: &str) -> Option<String> {
    let rest = full.strip_prefix("refs/remotes/")?;
    remotes(root)
        .into_iter()
        .filter(|remote| {
            rest.strip_prefix(remote.as_str())
                .is_some_and(|tail| tail.starts_with('/'))
        })
        .max_by_key(String::len)
}

/// The committed `.vee.yaml` at the tip of `reference`: a full commit id,
/// or a ref resolved by `full_ref` that must exist under exactly that name.
fn at_ref(root: &Path, reference: &str, label: &str) -> Resolved {
    let (named, label) = if is_full_commit_id(reference) {
        (reference.to_owned(), label.to_owned())
    } else {
        let full = full_ref(root, reference);
        // show-ref --verify takes the full name only: no guessing.
        let Some(tip) = git(root, &["show-ref", "--verify", "--hash", "--", &full]) else {
            return missing(format!(
                "the trusted ref {reference} names {full}, which does not exist here"
            ));
        };
        (tip, full)
    };
    let Some(oid) = git(
        root,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &format!("{named}^{{commit}}"),
        ],
    ) else {
        return missing(format!(
            "the trusted ref {label} does not name a commit here"
        ));
    };
    let yaml = git(root, &["cat-file", "blob", &format!("{oid}:.vee.yaml")]);
    Resolved {
        source: format!("{label} at {}", &oid[..oid.len().min(7)]),
        yaml,
        missing: None,
        working_tree: false,
    }
}

pub(crate) fn resolve(root: &Path, user_config: Option<&Path>) -> Resolved {
    if let Some((oid, label)) = CI_BASE.get() {
        return at_ref(root, oid, label);
    }
    if let Ok(reference) = std::env::var(TRUSTED_BASE_ENV) {
        let reference = reference.trim();
        if reference == "working-tree" {
            return missing(format!(
                "{TRUSTED_BASE_ENV}=working-tree is refused; only trusted_base in your own configuration may vouch for a checkout"
            ));
        }
        if !reference.is_empty() {
            return at_ref(root, reference, reference);
        }
    }
    // A mistyped VEE_CONFIG would otherwise read as "no trusted ref".
    if let Some(named) = std::env::var_os("VEE_CONFIG") {
        let named = std::path::PathBuf::from(named);
        if !named.exists() {
            return missing(format!(
                "VEE_CONFIG names {}, which does not exist",
                named.display()
            ));
        }
    }
    // This crate's own tests read no user configuration (see
    // `default_user_config_location`) and use repositories without a
    // remote: they trust their checkout. The `vee` binary never takes this
    // path; its tests in `vee-cli/tests/trusted_config.rs` cover the rest.
    if cfg!(test) && user_config.is_none() {
        return Resolved {
            source: "this checkout (test)".into(),
            yaml: None,
            missing: None,
            working_tree: true,
        };
    }
    match user_setting(user_config, root) {
        Some(TrustedBaseSetting::Keyword(keyword)) if keyword == "working-tree" => {
            if REFUSE_WORKING_TREE.load(Ordering::SeqCst) {
                return missing(
                    "trusted_base: working-tree is not accepted by `vee mcp serve`, `vee ci` or `vee hosting webhook-serve`: they run for an agent or a pull request whose edits must not decide what Vee starts. To trust what is committed on your main branch, set `trusted_base: { ref: main }` in your user configuration".into(),
                );
            }
            return Resolved {
                source: "this checkout (trusted_base: working-tree in your configuration)".into(),
                yaml: None,
                missing: None,
                working_tree: true,
            };
        }
        Some(TrustedBaseSetting::Keyword(other)) => {
            return at_ref(root, other.trim(), other.trim());
        }
        Some(TrustedBaseSetting::Ref {
            reference,
            remote_url,
        }) => {
            if let Some(expected) = remote_url {
                let actual = remote_of(root, &full_ref(root, &reference)).and_then(|remote| {
                    git(root, &["config", "--get", &format!("remote.{remote}.url")])
                });
                if actual.as_deref() != Some(expected.as_str()) {
                    return missing(format!(
                        "trusted_base names {reference} with remote_url {expected}, but this checkout's remote is {}",
                        actual.as_deref().unwrap_or("not set")
                    ));
                }
            }
            return at_ref(root, &reference, &reference);
        }
        None => {}
    }
    match git(root, &["symbolic-ref", "-q", "refs/remotes/origin/HEAD"]) {
        Some(target) if target.starts_with("refs/remotes/origin/") => {
            at_ref(root, &target, &target)
        }
        _ => missing(
            "Vee found no trusted ref here: no origin/HEAD, and no trusted_base in your configuration".into(),
        ),
    }
}

/// Say once per process what the reviewed tree set that was not used, or
/// that no trusted ref was found. Names neither flags nor settings that
/// would widen trust.
pub(crate) fn notice(trust: &vee_core::ConfigTrust) -> Option<String> {
    if let Some(reason) = &trust.missing {
        return Some(format!(
            "{reason}. Settings that start programs, name hosts or pass variables come only from your own configuration; to trust the default branch, set trusted_base in it, e.g. `trusted_base: {{ ref: origin/main }}`."
        ));
    }
    let first = trust.untrusted.first()?;
    let more = match trust.untrusted.len() - 1 {
        0 => String::new(),
        n => format!(" (and {n} more)"),
    };
    Some(format!(
        "`.vee.yaml` in this change sets {first}{more}; Vee used the values from {source} instead. Settings that start programs, name hosts or pass variables take effect once the change is merged, or when a person on their own machine allows them. The review ran with the trusted settings.",
        source = if trust.source.is_empty() {
            "your own configuration"
        } else {
            trust.source.as_str()
        }
    ))
}

/// The message for the review document, which an agent reads: only when
/// the change set guarded settings that were not used. It names neither a
/// flag nor a setting that would widen trust.
pub(crate) fn agent_notice(trust: &vee_core::ConfigTrust) -> Option<String> {
    if trust.untrusted.is_empty() {
        return None;
    }
    notice(&vee_core::ConfigTrust {
        missing: None,
        ..trust.clone()
    })
}

pub(crate) fn show_notice(trust: &vee_core::ConfigTrust) {
    let Some(text) = notice(trust) else {
        return;
    };
    let mut shown = NOTICE_SHOWN
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if !*shown {
        *shown = true;
        eprintln!("vee: {text}");
    }
}

/// When loading failed: still say that no trusted ref was found, if so.
pub(crate) fn show_missing(resolved: &Resolved) {
    if let Some(reason) = &resolved.missing {
        show_notice(&vee_core::ConfigTrust {
            missing: Some(reason.clone()),
            ..Default::default()
        });
    }
}
