//! Repository configuration: loading, user-level defaults, validation, and protected local policy.

use super::*;

/// Load repository configuration together with per-user provider defaults. Repository
/// provider entries override same-ID user entries; the merged value is validated and
/// later included in the review configuration digest.
pub fn load_repository_config(root: &Path) -> Result<RepositoryConfig, String> {
    let repository_config = root.join(".vee.yaml");
    let user_config = user_config_path();
    let force_offline = offline_override_enabled()?;
    let trusted = crate::trusted_config::resolve(root, user_config.as_deref());
    let mut config = load_for_run(
        root,
        &repository_config,
        user_config.as_deref(),
        force_offline,
        &trusted,
    )?;
    crate::trusted_config::hold_files(root, &trusted, &mut config);
    crate::trusted_config::show_notice(&config.trust);
    Ok(config)
}

/// Load, and apply this run's `--mode` where it may count: in `vee ci` a
/// lowering one only where the base allows it.
fn load_for_run(
    root: &Path,
    path: &Path,
    user_config: Option<&Path>,
    force_offline: bool,
    trusted: &crate::trusted_config::Resolved,
) -> Result<RepositoryConfig, String> {
    let load = |mode| {
        RepositoryConfig::load_for_run(
            path,
            root,
            user_config,
            force_offline,
            trusted.as_source(),
            mode,
        )
        .inspect_err(|_| crate::trusted_config::show_missing(trusted))
    };
    let configured = load(None)?;
    let Some(mode) = crate::trusted_config::run_mode() else {
        return Ok(configured);
    };
    let mut run = load(Some(mode))?;
    // Judged on what is really in force: the base's files and the protected
    // policy can keep what the run would give up.
    let in_force = |config: &RepositoryConfig| -> Result<RepositoryConfig, String> {
        let mut config = config.clone();
        crate::trusted_config::hold_files(root, trusted, &mut config);
        apply_protected_policy(root, &mut config)?;
        Ok(config)
    };
    let held = in_force(&configured)?;
    if held.stops_more_than(&in_force(&run)?) {
        if crate::trusted_config::in_ci() && !configured.ci_may_lower_mode {
            eprintln!(
                "vee: --mode is ignored: `vee ci` lowers the mode only where the base branch sets ci_may_lower_mode."
            );
            return Ok(configured);
        }
        run.trust.lowered_from = Some(held.mode);
    }
    Ok(run)
}

/// Load repository configuration merged with an explicit user provider config
/// (instead of the environment-selected one).
pub fn load_repository_config_with_user_config(
    root: &Path,
    user_config: Option<&Path>,
) -> Result<RepositoryConfig, String> {
    let user_config = user_config.filter(|path| path.exists());
    let trusted = crate::trusted_config::resolve(root, user_config);
    let mut config = load_for_run(
        root,
        &root.join(".vee.yaml"),
        user_config,
        offline_override_enabled()?,
        &trusted,
    )?;
    crate::trusted_config::hold_files(root, &trusted, &mut config);
    crate::trusted_config::show_notice(&config.trust);
    Ok(config)
}

/// Where the per-user provider configuration lives, whether or not it exists yet:
/// `$VEE_CONFIG`, else `$XDG_CONFIG_HOME/vee/config.yaml` (`%APPDATA%` on Windows),
/// else `~/.config/vee/config.yaml`.
pub fn user_config_location() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("VEE_CONFIG") {
        return Some(PathBuf::from(path));
    }
    default_user_config_location()
}

/// The user config's location when `$VEE_CONFIG` is not set.
fn default_user_config_location() -> Option<PathBuf> {
    // This crate's own tests never read the developer's configuration.
    if cfg!(test) {
        return None;
    }
    // Any other value is ignored, as the XDG base directory specification
    // says: it would name a folder inside the current directory.
    let absolute = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    #[cfg(windows)]
    let base = absolute("APPDATA");
    #[cfg(not(windows))]
    let base =
        absolute("XDG_CONFIG_HOME").or_else(|| absolute("HOME").map(|home| home.join(".config")));
    base.map(|path| path.join("vee").join("config.yaml"))
}

/// Where the operator's pins come from (ADR 0074).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PinsUserConfig {
    /// The user config to read.
    Present(PathBuf),
    /// No `$VEE_CONFIG` and no user config at the default location.
    Absent,
    /// `$VEE_CONFIG` names a file that does not exist. `vee init` may still
    /// write it, so this is no error by itself; a request that depends on
    /// the pins refuses it instead of going without them.
    Missing(PathBuf),
}

/// The user config the operator's pins come from (ADR 0074).
pub(crate) fn pins_user_config() -> Result<PinsUserConfig, String> {
    pins_user_config_from(
        std::env::var_os("VEE_CONFIG").map(PathBuf::from),
        default_user_config_location(),
    )
}

/// `explicit` (`$VEE_CONFIG`) that does not exist is [`PinsUserConfig::Missing`]:
/// a mistyped path must not drop its pins without a word. The `default`
/// location may be absent. A path Vee cannot check, such as one in a
/// directory it may not read, is an error, never taken for an absent file.
pub(crate) fn pins_user_config_from(
    explicit: Option<PathBuf>,
    default: Option<PathBuf>,
) -> Result<PinsUserConfig, String> {
    let exists = |path: &Path| {
        path.try_exists().map_err(|error| {
            format!(
                "cannot check the Vee user config {}: {error}",
                path.display()
            )
        })
    };
    if let Some(path) = explicit {
        return Ok(if exists(&path)? {
            PinsUserConfig::Present(path)
        } else {
            PinsUserConfig::Missing(path)
        });
    }
    match default {
        Some(path) if exists(&path)? => Ok(PinsUserConfig::Present(path)),
        _ => Ok(PinsUserConfig::Absent),
    }
}

pub(crate) fn user_config_path() -> Option<PathBuf> {
    user_config_location().filter(|path| path.exists())
}

/// Whether this machine's user configuration allows applying an approved
/// patch without a person confirming it at a terminal.
pub fn noninteractive_patch_apply_allowed() -> Result<bool, String> {
    let Some(path) = user_config_path() else {
        return Ok(false);
    };
    let raw =
        std::fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let user: vee_core::UserProviderConfig =
        serde_yaml::from_str(&raw).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(user.patches.allow_noninteractive_apply)
}

/// Validate a proposed repository YAML configuration with the same schema,
/// provider defaults, and protected-policy checks used for normal commands.
pub fn validate_repository_config_yaml(
    root: &Path,
    yaml: &str,
) -> Result<RepositoryConfig, String> {
    let temporary_dir = root.join(".vee");
    std::fs::create_dir_all(&temporary_dir).map_err(|error| error.to_string())?;
    let mut temporary =
        tempfile::NamedTempFile::new_in(temporary_dir).map_err(|error| error.to_string())?;
    use std::io::Write;
    temporary
        .write_all(yaml.as_bytes())
        .map_err(|error| error.to_string())?;
    let force_offline = offline_override_enabled()?;
    let mut config = RepositoryConfig::load_for_repository(
        temporary.path(),
        root,
        user_config_path().as_deref(),
        force_offline,
    )?;
    apply_protected_policy(root, &mut config)?;
    Ok(config)
}

pub(crate) fn offline_override_enabled() -> Result<bool, String> {
    match std::env::var("VEE_OFFLINE") {
        Ok(value)
            if matches!(
                value.to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            ) =>
        {
            Ok(true)
        }
        Ok(value)
            if matches!(
                value.to_ascii_lowercase().as_str(),
                "0" | "false" | "no" | "off"
            ) =>
        {
            Ok(false)
        }
        Ok(_) => Err("VEE_OFFLINE must be one of: 1, true, yes, on, 0, false, no, off".into()),
        Err(std::env::VarError::NotPresent) => Ok(false),
        Err(error) => Err(format!("read VEE_OFFLINE: {error}")),
    }
}

/// Merge a trusted local policy over repository configuration. The local policy can only
/// strengthen review requirements; it cannot relax repository policy or be overridden by it.
pub fn apply_protected_policy(root: &Path, config: &mut RepositoryConfig) -> Result<(), String> {
    let path = root.join(".vee/policy.yaml");
    if path.exists() {
        let bytes = std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        add_protected(config, &bytes, &path.display().to_string())?;
    }
    if let Some(committed) = config.trust.protected_policy.clone() {
        let name = format!(".vee/policy.yaml of {}", config.trust.source);
        add_protected(config, committed.as_bytes(), &name)?;
    }
    Ok(())
}

/// A protected policy's settings as its file has them: those of a policy,
/// beside the lowest mode. Read from the text, so that every value is
/// converted as in `.vee.yaml`.
#[derive(serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ProtectedFile {
    /// Read by [`ProtectedWrites`].
    #[serde(rename = "mode")]
    _mode: serde::de::IgnoredAny,
    required_reviewers: Vec<String>,
    required_verifications: Vec<String>,
    block_severities: Vec<String>,
    minimum_confidence: u8,
    on_incomplete: String,
    on_unreviewed: String,
    acceptance: vee_core::AcceptancePolicyConfig,
    severity_floors: Vec<vee_core::SeverityFloor>,
    automatic_approval: Option<bool>,
}

impl Default for ProtectedFile {
    fn default() -> Self {
        let policy = vee_core::PolicyConfig::default();
        Self {
            _mode: serde::de::IgnoredAny,
            required_reviewers: policy.required_reviewers,
            required_verifications: policy.required_verifications,
            block_severities: policy.block_severities,
            minimum_confidence: policy.minimum_confidence,
            on_incomplete: policy.on_incomplete,
            on_unreviewed: policy.on_unreviewed,
            acceptance: policy.acceptance,
            severity_floors: policy.severity_floors,
            automatic_approval: policy.automatic_approval,
        }
    }
}

/// Every field is named, so that a new setting of a policy does not build
/// until this file can hold it.
impl From<ProtectedFile> for vee_core::PolicyConfig {
    fn from(file: ProtectedFile) -> Self {
        Self {
            required_reviewers: file.required_reviewers,
            required_verifications: file.required_verifications,
            block_severities: file.block_severities,
            minimum_confidence: file.minimum_confidence,
            on_incomplete: file.on_incomplete,
            on_unreviewed: file.on_unreviewed,
            acceptance: file.acceptance,
            severity_floors: file.severity_floors,
            automatic_approval: file.automatic_approval,
        }
    }
}

/// The lowest mode, which is no single setting of a policy (ADR 0089), and
/// which settings the file writes itself.
#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct ProtectedWrites {
    /// A written mode is one of the modes: `null` is refused.
    #[serde(deserialize_with = "written_mode")]
    mode: Option<vee_core::Mode>,
    block_severities: vee_core::Present,
    minimum_confidence: vee_core::Present,
    on_incomplete: vee_core::Present,
    on_unreviewed: vee_core::Present,
}

fn written_mode<'de, D: serde::Deserializer<'de>>(
    from: D,
) -> Result<Option<vee_core::Mode>, D::Error> {
    <vee_core::Mode as serde::Deserialize>::deserialize(from).map(Some)
}

fn add_protected(config: &mut RepositoryConfig, bytes: &[u8], name: &str) -> Result<(), String> {
    let failed = |error: serde_yaml::Error| format!("{name}: {error}");
    // `None` for a file without content.
    let file: Option<ProtectedFile> = serde_yaml::from_slice(bytes).map_err(failed)?;
    let writes: Option<ProtectedWrites> = serde_yaml::from_slice(bytes).map_err(failed)?;
    let writes = writes.unwrap_or_default();
    let lowest = writes.mode;
    // `minimum_confidence` has a default, so only a threshold the file states
    // is applied.
    let sets_confidence = writes.minimum_confidence.0;
    // Beside a mode, only what is written counts: the defaults of a policy
    // would raise it.
    let (blocks, incomplete, unreviewed) = (
        lowest.is_none() || writes.block_severities.0,
        lowest.is_none() || writes.on_incomplete.0,
        lowest.is_none() || writes.on_unreviewed.0,
    );
    let mut protected = file.map_or_else(vee_core::PolicyConfig::default, Into::into);
    if !blocks {
        protected.block_severities.clear();
    }
    if !incomplete {
        protected.on_incomplete = "allow".into();
    }
    if !unreviewed {
        protected.on_unreviewed = "allow".into();
    }
    if protected.minimum_confidence > 100 {
        return Err("protected policy minimum_confidence must be 0..=100".into());
    }
    for severity in &protected.block_severities {
        if !matches!(
            severity.as_str(),
            "critical" | "high" | "medium" | "low" | "info"
        ) {
            return Err(format!(
                "protected policy has unknown blocking severity {severity}"
            ));
        }
    }
    vee_core::validate_severity_floors("protected policy", &protected.severity_floors)?;
    if protected.on_incomplete != "block" && protected.on_incomplete != "allow" {
        return Err("protected policy on_incomplete must be 'block' or 'allow'".into());
    }
    if protected.on_unreviewed != "block" && protected.on_unreviewed != "allow" {
        return Err("protected policy on_unreviewed must be 'block' or 'allow'".into());
    }
    for reviewer in &protected.required_reviewers {
        if !config.reviewers.contains_key(reviewer) {
            return Err(format!(
                "protected policy requires unknown reviewer {reviewer}"
            ));
        }
    }
    for profile in &protected.required_verifications {
        if !config.verification.contains_key(profile) {
            return Err(format!(
                "protected policy requires unknown verification profile {profile}"
            ));
        }
    }
    for profile in &protected.acceptance.required_verification_profiles {
        if !config.verification.contains_key(profile) {
            return Err(format!(
                "protected acceptance policy requires unknown verification profile {profile}"
            ));
        }
    }
    config
        .policy
        .required_reviewers
        .extend(protected.required_reviewers);
    config.policy.required_reviewers.sort();
    config.policy.required_reviewers.dedup();
    config
        .policy
        .required_verifications
        .extend(protected.required_verifications);
    config.policy.required_verifications.sort();
    config.policy.required_verifications.dedup();
    config
        .written
        .blocks
        .extend(protected.block_severities.iter().cloned());
    config
        .policy
        .block_severities
        .extend(protected.block_severities);
    config.policy.block_severities.sort();
    config.policy.block_severities.dedup();
    for floor in protected.severity_floors {
        if !config.policy.severity_floors.contains(&floor) {
            config.policy.severity_floors.push(floor);
        }
    }
    // A finding blocks at or above the threshold, so a lower threshold is stricter.
    if sets_confidence {
        config.policy.minimum_confidence = config
            .policy
            .minimum_confidence
            .min(protected.minimum_confidence);
    }
    if protected.on_incomplete == "block" {
        config.policy.on_incomplete = "block".into();
    }
    if protected.on_unreviewed == "block" {
        config.policy.on_unreviewed = "block".into();
    }
    config.policy.acceptance.require_passing_verification |=
        protected.acceptance.require_passing_verification;
    config
        .policy
        .acceptance
        .required_verification_profiles
        .extend(protected.acceptance.required_verification_profiles);
    config
        .policy
        .acceptance
        .required_verification_profiles
        .sort();
    config
        .policy
        .acceptance
        .required_verification_profiles
        .dedup();
    if let Some(lowest) = lowest {
        config.hold_lowest_mode(lowest);
    }
    Ok(())
}

#[cfg(test)]
#[path = "tests/config.rs"]
mod tests;
