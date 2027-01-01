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

static RUN_MODE: OnceLock<Option<vee_core::Mode>> = OnceLock::new();

/// `--mode` of this run.
pub fn set_run_mode(mode: Option<vee_core::Mode>) {
    let _ = RUN_MODE.set(mode);
}

pub(crate) fn run_mode() -> Option<vee_core::Mode> {
    RUN_MODE.get().copied().flatten()
}

pub(crate) fn in_ci() -> bool {
    CI_BASE.get().is_some()
}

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
    /// The trusted ref's commit.
    pub commit: Option<String>,
    /// Why its `.vee.yaml`, which it has, could not be read.
    pub unreadable: Option<String>,
    /// The packs `yaml` pins, as committed at `commit`.
    pub packs: Vec<vee_core::packs::LoadedPack>,
}

impl Resolved {
    pub(crate) fn as_source(&self) -> Option<vee_core::TrustedSource<'_>> {
        (!self.working_tree).then(|| vee_core::TrustedSource {
            source: &self.source,
            yaml: self.yaml.as_deref(),
            missing: self.missing.as_deref(),
            packs: &self.packs,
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
        commit: None,
        unreadable: None,
        packs: Vec::new(),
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
    let source = format!("{label} at {}", &oid[..oid.len().min(7)]);
    let (yaml, unreadable) = match text_at(root, &oid, ".vee.yaml") {
        Ok(text) => (text, None),
        Err(why) => (None, Some(format!(".vee.yaml of {source}: {why}"))),
    };
    Resolved {
        source,
        yaml,
        unreadable,
        missing: None,
        working_tree: false,
        commit: Some(oid),
        packs: Vec::new(),
    }
}

pub(crate) fn resolve(root: &Path, user_config: Option<&Path>) -> Resolved {
    let mut resolved = resolve_ref(root, user_config);
    resolved.packs = pinned_packs(root, &resolved);
    resolved
}

/// The packs the trusted `.vee.yaml` pins that can be had from its commit;
/// [`hold_files`] says why another could not.
fn pinned_packs(root: &Path, resolved: &Resolved) -> Vec<vee_core::packs::LoadedPack> {
    #[derive(serde::Deserialize)]
    struct Pins {
        #[serde(default)]
        packs: Vec<vee_core::packs::PackReference>,
    }
    let (Some(commit), Some(yaml)) = (resolved.commit.as_deref(), resolved.yaml.as_deref()) else {
        return Vec::new();
    };
    serde_yaml::from_str::<Pins>(yaml)
        .map(|pins| pins.packs)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|reference| {
            let manifest = base_pack(root, commit, &reference).ok()?;
            Some(vee_core::packs::LoadedPack {
                reference,
                manifest,
            })
        })
        .collect()
}

fn resolve_ref(root: &Path, user_config: Option<&Path>) -> Resolved {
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
            commit: None,
            unreadable: None,
            packs: Vec::new(),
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
                commit: None,
                unreadable: None,
                packs: Vec::new(),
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

/// What a hardened Git command wrote, byte for byte; `None` when it failed.
fn git_bytes(root: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let output = vee_git::hardened_git(root).args(args).output().ok()?;
    output.status.success().then_some(output.stdout)
}

/// The pack `reference` pins, from its files as committed at `commit`, and
/// only if they are the ones pinned.
fn base_pack(
    root: &Path,
    commit: &str,
    reference: &vee_core::packs::PackReference,
) -> Result<vee_core::packs::PolicyPack, String> {
    let directory = reference
        .path
        .trim_start_matches("./")
        .trim_end_matches('/');
    let listing = git_bytes(
        root,
        &[
            "ls-tree",
            "-r",
            "-z",
            "-l",
            "--full-tree",
            commit,
            "--",
            directory,
        ],
    )
    .ok_or("git could not look it up")?;
    let mut entries = Vec::new();
    for entry in listing
        .split(|byte| *byte == 0)
        .filter(|one| !one.is_empty())
    {
        let entry = std::str::from_utf8(entry).map_err(|_| "a file name is not UTF-8")?;
        let (meta, path) = entry.split_once('\t').ok_or("git could not look it up")?;
        let mut fields = meta.split_whitespace();
        let (Some(mode), Some("blob"), Some(oid), Some(size)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            return Err("it holds something that is not a file".into());
        };
        if mode == "120000" {
            return Err("it holds a symbolic link".into());
        }
        let name = path
            .strip_prefix(directory)
            .and_then(|rest| rest.strip_prefix('/'))
            .ok_or("it is not a folder there")?;
        let entry = vee_core::packs::PackEntry {
            name: name.to_owned(),
            size: size.parse().map_err(|_| "git could not look it up")?,
            at: oid.to_owned(),
        };
        vee_core::packs::list_entry(&mut entries, entry)?;
    }
    if entries.is_empty() {
        return Err("it is not there".into());
    }
    let files = vee_core::packs::assemble_pack(entries, |oid| {
        git_bytes(root, &["cat-file", "blob", oid]).ok_or_else(|| "git could not read it".into())
    })?;
    if vee_core::packs::files_digest(&files) != reference.digest {
        return Err("its files do not match the digest pinned there".into());
    }
    vee_core::packs::manifest_of(&files)
}

/// The text of the file at `path` as committed at `commit`: `None` when the
/// commit has no such file, an error when it has one that cannot be read.
fn text_at(root: &Path, commit: &str, path: &str) -> Result<Option<String>, String> {
    let path = path.trim_start_matches("./");
    let entry = git_bytes(root, &["ls-tree", "-z", "--full-tree", commit, "--", path])
        .ok_or("git could not look it up")?;
    let entry = String::from_utf8_lossy(&entry);
    let mut fields = entry.split_whitespace();
    let Some(mode) = fields.next() else {
        return Ok(None);
    };
    let (Some(kind), Some(oid)) = (fields.next(), fields.next()) else {
        return Err("git could not look it up".into());
    };
    if mode == "120000" {
        return Err("it is a symbolic link there".into());
    }
    if kind != "blob" {
        return Err("it is not a file there".into());
    }
    let bytes = git_bytes(root, &["cat-file", "blob", oid]).ok_or("git could not read it")?;
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| "it is not UTF-8 text".into())
}

/// What a reviewer is told when the instructions the trusted ref has for it
/// cannot be read: never the checkout's text. The review is incomplete.
const UNREAD_INSTRUCTIONS: &str = "Review the change for defects.\n";

/// Give `config` what the gate reads from the trusted ref besides
/// `.vee.yaml` (ADR 0088): the base reviewers' instructions and the committed
/// protected policy.
pub(crate) fn hold_files(
    root: &Path,
    resolved: &Resolved,
    config: &mut vee_core::RepositoryConfig,
) {
    config.trust.unreadable.extend(resolved.unreadable.clone());
    let Some(commit) = resolved.commit.as_deref() else {
        return;
    };
    let source = &resolved.source;
    let here = |path: &str| std::fs::read_to_string(root.join(path)).ok();
    // A reviewer of a pack the change removed reads from the trusted commit
    // too, and loses the context files that went with the folder.
    let removed: Vec<String> = config
        .trust
        .removed_packs
        .keys()
        .map(|path| format!("{}/", path.trim_end_matches('/')))
        .collect();
    let gone = |path: &str| removed.iter().any(|folder| path.starts_with(folder));
    let mut instruction_files = config.trust.reviewer_files.clone();
    for (id, reviewer) in &mut config.reviewers {
        if gone(&reviewer.instructions_file) {
            instruction_files.insert(id.clone(), reviewer.instructions_file.clone());
        }
        reviewer
            .context_files
            .retain(|file| !gone(file) || root.join(file).is_file());
    }
    for (id, path) in instruction_files {
        let base = match text_at(root, commit, &path) {
            Ok(Some(base)) => {
                if here(&path).as_deref() != Some(base.as_str()) {
                    config.trust.gate.push(format!("{path} (reviewer {id})"));
                }
                base
            }
            Ok(None) => continue,
            Err(why) => {
                let what = format!("{path} (reviewer {id}) of {source}: {why}");
                config.trust.unreadable.push(what);
                UNREAD_INSTRUCTIONS.to_owned()
            }
        };
        config.trust.instructions.insert(id, base);
    }
    // The base's packs still count: their policy where the change pins
    // something else, and their profiles also where it defines its own.
    for reference in config.trust.base_packs.clone() {
        // Where the pins agree, loading has read and verified these files.
        let loaded = config
            .loaded_packs
            .iter()
            .find(|pack| {
                pack.reference.path == reference.path && pack.reference.digest == reference.digest
            })
            .map(|pack| pack.manifest.clone());
        if let Some(pack) = loaded {
            config.hold_pack_profiles(&pack);
            continue;
        }
        match base_pack(root, commit, &reference) {
            Ok(pack) => config.hold_pack(&pack),
            Err(why) => config
                .trust
                .unreadable
                .push(format!("pack {} of {source}: {why}", reference.path)),
        }
    }
    const PROTECTED: &str = ".vee/policy.yaml";
    match text_at(root, commit, PROTECTED) {
        Ok(Some(base)) => {
            if here(PROTECTED).as_deref() != Some(base.as_str()) {
                config.trust.gate.push(PROTECTED.to_owned());
            }
            config.trust.protected_policy = Some(base);
        }
        Ok(None) => {}
        Err(why) => config
            .trust
            .unreadable
            .push(format!("{PROTECTED} of {source}: {why}")),
    }
}

/// The instructions of reviewer `id`: the trusted ref's where it has them,
/// else the checkout's file.
pub(crate) fn reviewer_instructions(
    root: &Path,
    config: &vee_core::RepositoryConfig,
    id: &str,
    reviewer: &vee_core::ReviewerConfig,
) -> Result<Vec<u8>, String> {
    match config.trust.instructions.get(id) {
        Some(text) => Ok(text.clone().into_bytes()),
        None => crate::source::read_repository_file(root, Path::new(&reviewer.instructions_file)),
    }
}

/// Say once per process what could not be read, what the reviewed tree set
/// that was not used, or that no trusted ref was found. Names neither flags
/// nor settings that would widen trust.
pub(crate) fn notice(trust: &vee_core::ConfigTrust) -> Option<String> {
    let unread = (!trust.unreadable.is_empty()).then(|| {
        format!(
            "These of the trusted ref could not be read, so the review is incomplete: {}.",
            trust.unreadable.join("; ")
        )
    });
    match (unread, settings_notice(trust)) {
        (Some(unread), Some(rest)) => Some(format!("{unread} {rest}")),
        (unread, rest) => unread.or(rest),
    }
}

fn settings_notice(trust: &vee_core::ConfigTrust) -> Option<String> {
    if let Some(reason) = &trust.missing {
        return Some(format!(
            "{reason}. Settings that start programs, name hosts or pass variables come only from your own configuration; to trust the default branch, set trusted_base in it, e.g. `trusted_base: {{ ref: origin/main }}`."
        ));
    }
    let source = if trust.source.is_empty() {
        "your own configuration"
    } else {
        trust.source.as_str()
    };
    let and_more = |all: &[String]| match all.len() - 1 {
        0 => String::new(),
        n => format!(" (and {n} more)"),
    };
    let gate = (!trust.gate.is_empty()).then(|| {
        format!(
            "The gate's settings come from {source}. This change sets {} differently; a stricter value applies now, another once it is merged.",
            trust.gate.join(", ")
        )
    });
    let Some(first) = trust.untrusted.first() else {
        return gate;
    };
    let more = and_more(&trust.untrusted);
    let guarded = format!(
        "`.vee.yaml` in this change sets {first}{more}; Vee used the values from {source} instead. Settings that start programs, name hosts or pass variables take effect once the change is merged, or when a person on their own machine allows them. The review ran with the trusted settings."
    );
    Some(match gate {
        Some(gate) => format!("{guarded} {gate}"),
        None => guarded,
    })
}

/// The message for the review document, which an agent reads: only when
/// the change set guarded settings that were not used. It names neither a
/// flag nor a setting that would widen trust.
pub(crate) fn agent_notice(trust: &vee_core::ConfigTrust) -> Option<String> {
    if trust.untrusted.is_empty() && trust.gate.is_empty() && trust.unreadable.is_empty() {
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

#[cfg(test)]
mod tests {
    use super::{at_ref, hold_files, text_at};

    /// The manifest that counts is the one whose digest was checked, not
    /// what the folder holds a moment later.
    #[test]
    fn a_pinned_pack_counts_as_it_was_verified() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .arg("-C")
                .arg(root)
                .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "{args:?}");
        };
        let manifest = |blocks: &str| {
            format!("schema_version: 1\nname: p\nversion: \"1\"\npolicy_profiles:\n  release:\n    block_severities: {blocks}\n")
        };
        let pack = root.join("packs/p");
        std::fs::create_dir_all(&pack).unwrap();
        std::fs::write(pack.join("pack.yaml"), manifest("[medium]")).unwrap();
        let digest = vee_core::packs::pack_digest(&pack).unwrap();
        let base = format!("version: 1\npacks:\n  - {{ path: packs/p, digest: \"{digest}\" }}\n");
        let settings = root.join(".vee.yaml");
        std::fs::write(&settings, &base).unwrap();
        git(&["init", "-q", "-b", "main"]);
        git(&["add", "-A"]);
        git(&["commit", "-qm", "base"]);
        let own = "policy_profiles:\n  release:\n    block_severities: [critical]\n";
        std::fs::write(&settings, format!("{base}{own}")).unwrap();
        let resolved = at_ref(root, "main", "main");
        let mut config = vee_core::RepositoryConfig::load_with_trust(
            &settings,
            root,
            None,
            false,
            resolved.as_source(),
        )
        .unwrap();
        std::fs::write(pack.join("pack.yaml"), manifest("[low]")).unwrap();
        hold_files(root, &resolved, &mut config);
        assert_eq!(
            config.policy_profiles["release"].block_severities,
            // `high` is the repository's default, `medium` the verified pack's.
            ["critical", "high", "medium"]
        );
    }

    #[test]
    fn a_file_is_missing_or_unreadable_and_the_two_differ() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .arg("-C")
                .arg(root)
                .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "{args:?}");
            String::from_utf8_lossy(&output.stdout).trim().to_owned()
        };
        git(&["init", "-q"]);
        std::fs::write(root.join("a.md"), "A\n").unwrap();
        std::fs::write(root.join("gone.md"), "B\n").unwrap();
        std::fs::create_dir(root.join("folder")).unwrap();
        std::fs::write(root.join("folder/file"), "C\n").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("a.md", root.join("link.md")).unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-qm", "c"]);
        let head = git(&["rev-parse", "HEAD"]);
        assert_eq!(text_at(root, &head, "./a.md"), Ok(Some("A\n".into())));
        assert_eq!(text_at(root, &head, "absent.md"), Ok(None));
        assert!(text_at(root, &head, "folder").is_err());
        #[cfg(unix)]
        assert!(text_at(root, &head, "link.md").is_err());
        let blob = git(&["rev-parse", "HEAD:gone.md"]);
        let object = root.join(".git/objects").join(&blob[..2]).join(&blob[2..]);
        std::fs::remove_file(object).unwrap();
        assert_eq!(
            text_at(root, &head, "gone.md"),
            Err("git could not read it".into())
        );
    }
}
