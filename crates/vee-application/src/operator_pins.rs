//! The operator's pins for credential-bound provider targets (ADR 0074).
//!
//! A repository's `.vee.yaml` names provider endpoints, and in fork mode it
//! comes from a contributor. A cloud credential goes only to the target the
//! operator pinned, from a source the repository cannot set:
//!
//! 1. a CLI flag (`--azure-openai-endpoint`, `--vertex-project`, ...);
//! 2. the environment Vee runs in (`AZURE_OPENAI_ENDPOINT`, ...), which the
//!    GitHub Action's inputs also set;
//! 3. `pins:` in the operator's user config (`$VEE_CONFIG`, else
//!    `~/.config/vee/config.yaml`).
//!
//! The first source that sets a pin wins, per pin.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use vee_core::OperatorPinSettings;

/// A pinned target and where the operator set it, for error messages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Pin {
    pub(crate) value: String,
    pub(crate) source: String,
}

impl Pin {
    /// A pin from the environment variable `name`.
    #[cfg(test)]
    pub(crate) fn env(name: &str, value: &str) -> Self {
        Self {
            value: value.into(),
            source: name.into(),
        }
    }
}

/// The resolved pins. A review resolves them once, as it starts, checks
/// them and sends every request with that one snapshot.
#[derive(Clone, Debug, Default)]
pub struct OperatorPins {
    pub(crate) azure_endpoint: Option<Pin>,
    pub(crate) vertex_project: Option<Pin>,
    pub(crate) vertex_project_number: Option<Pin>,
    pub(crate) bedrock_region: Option<Pin>,
    pub(crate) openai_endpoint: Option<Pin>,
    /// The user config the `pins:` came from, if any pin did.
    pub(crate) config_path: Option<PathBuf>,
    /// Providers whose unchecked sessions the user's own configuration
    /// allows (`unchecked_session_tools`).
    pub(crate) unchecked_sessions: std::collections::BTreeSet<String>,
    /// The user config `$VEE_CONFIG` names but that does not exist. A
    /// request that depends on the pins is refused rather than sent without
    /// the pins that file was meant to hold.
    pub(crate) missing_config: Option<PathBuf>,
}

/// One pin's names in each source.
pub(crate) struct PinNames {
    pub(crate) flag: &'static str,
    pub(crate) env: &'static str,
    pub(crate) key: &'static str,
}

pub(crate) const AZURE_OPENAI_ENDPOINT: &str = "AZURE_OPENAI_ENDPOINT";
pub(crate) const GOOGLE_CLOUD_PROJECT: &str = "GOOGLE_CLOUD_PROJECT";
pub(crate) const GOOGLE_CLOUD_PROJECT_NUMBER: &str = "GOOGLE_CLOUD_PROJECT_NUMBER";
pub(crate) const VEE_BEDROCK_REGION: &str = "VEE_BEDROCK_REGION";
pub(crate) const VEE_OPENAI_ENDPOINT: &str = "VEE_OPENAI_ENDPOINT";

pub(crate) const AZURE: PinNames = PinNames {
    flag: "--azure-openai-endpoint",
    env: AZURE_OPENAI_ENDPOINT,
    key: "azure_openai_endpoint",
};
pub(crate) const VERTEX: PinNames = PinNames {
    flag: "--vertex-project",
    env: GOOGLE_CLOUD_PROJECT,
    key: "vertex_project",
};
pub(crate) const VERTEX_NUMBER: PinNames = PinNames {
    flag: "--vertex-project-number",
    env: GOOGLE_CLOUD_PROJECT_NUMBER,
    key: "vertex_project_number",
};
pub(crate) const BEDROCK: PinNames = PinNames {
    flag: "--bedrock-region",
    env: VEE_BEDROCK_REGION,
    key: "bedrock_region",
};
pub(crate) const OPENAI: PinNames = PinNames {
    flag: "--openai-endpoint",
    env: VEE_OPENAI_ENDPOINT,
    key: "openai_endpoint",
};

/// How to set a pin, for the error that asks for one.
pub(crate) fn how_to_set(names: &PinNames) -> String {
    format!(
        "{}, {} or pins.{} in your Vee user config",
        names.env, names.flag, names.key
    )
}

static FLAGS: OnceLock<OperatorPinSettings> = OnceLock::new();

/// Records the pins given as CLI flags. Called once, as the CLI starts.
pub fn set_operator_pin_flags(flags: OperatorPinSettings) {
    let _ = FLAGS.set(flags);
}

impl OperatorPins {
    /// The pins from the flags, Vee's environment and the user config.
    pub(crate) fn current() -> Result<Self, String> {
        use crate::config::PinsUserConfig;
        let env = |name: &str| std::env::var(name).ok();
        Ok(match crate::config::pins_user_config()? {
            PinsUserConfig::Present(path) => Self::read(env, Some(&path))?,
            PinsUserConfig::Absent => Self::read(env, None)?,
            PinsUserConfig::Missing(path) => Self {
                missing_config: Some(path),
                ..Self::read(env, None)?
            },
        })
    }

    /// The pins from the flags, `env` and the user config at `user_config`,
    /// when that file exists. A file Vee cannot check is an error.
    pub(crate) fn read(
        env: impl Fn(&str) -> Option<String>,
        user_config: Option<&Path>,
    ) -> Result<Self, String> {
        let present = match user_config {
            Some(path) => path
                .try_exists()
                .map_err(|error| format!("{}: {error}", path.display()))?
                .then_some(path),
            None => None,
        };
        let config = match present {
            Some(path) => {
                let raw = std::fs::read_to_string(path)
                    .map_err(|error| format!("{}: {error}", path.display()))?;
                let user: vee_core::UserProviderConfig = serde_yaml::from_str(&raw)
                    .map_err(|error| format!("{}: {error}", path.display()))?;
                Some((user.pins, user.unchecked_session_tools, path.to_path_buf()))
            }
            None => None,
        };
        let (config, unchecked) = match config {
            Some((pins, unchecked, path)) => (Some((pins, path.clone())), Some((unchecked, path))),
            None => (None, None),
        };
        let mut pins = Self::resolve(FLAGS.get().cloned().unwrap_or_default(), env, config);
        if let Some((unchecked, path)) = unchecked {
            if !unchecked.is_empty() {
                pins.unchecked_sessions = unchecked.into_iter().collect();
                // Checked like the pins: a user config inside the reviewed
                // repository is refused.
                pins.config_path.get_or_insert(path);
            }
        }
        Ok(pins)
    }

    /// The current pins, refused when they come from a user config inside
    /// `root`: for a request sent outside a review, which has no snapshot.
    pub(crate) fn current_outside(root: &Path) -> Result<Self, String> {
        let pins = Self::current()?;
        pins.check_config_outside(root)?;
        Ok(pins)
    }

    /// Refuses a request that depends on the pins when `$VEE_CONFIG` names
    /// a missing file: its pins, such as a Bedrock region, would otherwise
    /// be dropped without a word.
    pub(crate) fn require_config(&self) -> Result<(), String> {
        match &self.missing_config {
            Some(path) => Err(format!(
                "VEE_CONFIG names {}, which does not exist, so its pins cannot be read; fix the path or unset VEE_CONFIG",
                path.display()
            )),
            None => Ok(()),
        }
    }

    /// Refuses pins from a user config inside `root`, the repository under
    /// review, which the repository could then set.
    pub(crate) fn check_config_outside(&self, root: &Path) -> Result<(), String> {
        let Some(path) = &self.config_path else {
            return Ok(());
        };
        let canonical = |path: &Path| {
            vee_core::paths::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
        };
        if canonical(path).starts_with(canonical(root)) {
            return Err(format!(
                "the Vee user config {} is inside the repository under review, so its pins are not the operator's; move it outside the repository",
                path.display()
            ));
        }
        Ok(())
    }

    /// Each pin from the first source that sets it: flags, then the
    /// environment, then the user config at the given path.
    pub(crate) fn resolve(
        flags: OperatorPinSettings,
        env: impl Fn(&str) -> Option<String>,
        config: Option<(OperatorPinSettings, PathBuf)>,
    ) -> Self {
        let (file, path) = match config {
            Some((settings, path)) => (settings, Some(path)),
            None => (OperatorPinSettings::default(), None),
        };
        let mut from_config = false;
        let mut pick = |names: &PinNames, flag: Option<String>, file: Option<String>| {
            let set = |value: Option<String>| value.filter(|value| !value.trim().is_empty());
            if let Some(value) = set(flag) {
                return Some(Pin {
                    value,
                    source: names.flag.into(),
                });
            }
            if let Some(value) = set(env(names.env)) {
                return Some(Pin {
                    value,
                    source: names.env.into(),
                });
            }
            let value = set(file)?;
            from_config = true;
            Some(Pin {
                value,
                source: format!(
                    "pins.{} in {}",
                    names.key,
                    path.as_deref()
                        .unwrap_or(Path::new("the user config"))
                        .display()
                ),
            })
        };
        let mut pins = Self {
            azure_endpoint: pick(
                &AZURE,
                flags.azure_openai_endpoint,
                file.azure_openai_endpoint,
            ),
            vertex_project: pick(&VERTEX, flags.vertex_project, file.vertex_project),
            vertex_project_number: pick(
                &VERTEX_NUMBER,
                flags.vertex_project_number,
                file.vertex_project_number,
            ),
            bedrock_region: pick(&BEDROCK, flags.bedrock_region, file.bedrock_region),
            openai_endpoint: pick(&OPENAI, flags.openai_endpoint, file.openai_endpoint),
            config_path: None,
            unchecked_sessions: Default::default(),
            missing_config: None,
        };
        if from_config {
            pins.config_path = path;
        }
        pins
    }
}

/// Refuses a review before any request when a selected reviewer's provider
/// names a target the credential it would send is not pinned to, and when
/// the pins come from a user config inside the repository under review,
/// which the repository could then set. `is_set` says whether a credential
/// is set, so the check looks at the credential the send path would carry:
/// the first one in the allowlist that is set.
pub(crate) fn check_review_targets(
    root: &Path,
    config: &vee_core::RepositoryConfig,
    selected_reviewers: &[String],
    pins: &OperatorPins,
    is_set: &dyn Fn(&str) -> bool,
) -> Result<(), String> {
    pins.check_config_outside(root)?;
    for reviewer_id in selected_reviewers {
        let Some(reviewer) = config.reviewers.get(reviewer_id) else {
            continue;
        };
        let Some(provider) = config.providers.get(&reviewer.provider) else {
            continue;
        };
        let target = provider
            .endpoint
            .clone()
            .unwrap_or_else(|| provider.executable.clone());
        let checked = match provider.kind {
            vee_core::ProviderKind::OpenAiCompatible => {
                let credential = provider
                    .env_allowlist
                    .iter()
                    .filter(|name| is_set(name))
                    .find(|name| crate::providers::is_credential(name));
                match (credential, reqwest::Url::parse(&target)) {
                    (Some(name), Ok(endpoint)) => {
                        crate::providers::credential_target_pinned(name, &endpoint, pins)
                    }
                    _ => Ok(()),
                }
            }
            vee_core::ProviderKind::Bedrock => {
                crate::providers::bedrock_region_pinned(&target, pins)
            }
            _ => Ok(()),
        };
        checked.map_err(|error| format!("provider {}: {error}", reviewer.provider))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(vertex_project: &str) -> OperatorPinSettings {
        OperatorPinSettings {
            vertex_project: Some(vertex_project.into()),
            ..OperatorPinSettings::default()
        }
    }

    fn no_env(_: &str) -> Option<String> {
        None
    }

    fn all_present(_: &str) -> bool {
        true
    }

    #[test]
    fn a_flag_pins_a_target() {
        let pins = OperatorPins::resolve(settings("from-flag"), no_env, None);
        let pin = pins.vertex_project.unwrap();
        assert_eq!(pin.value, "from-flag");
        assert_eq!(pin.source, "--vertex-project");
        assert!(pins.config_path.is_none());
    }

    #[test]
    fn the_environment_pins_a_target() {
        let env = |name: &str| (name == GOOGLE_CLOUD_PROJECT).then(|| "from-env".to_string());
        let pin = OperatorPins::resolve(OperatorPinSettings::default(), env, None)
            .vertex_project
            .unwrap();
        assert_eq!(pin.value, "from-env");
        assert_eq!(pin.source, GOOGLE_CLOUD_PROJECT);
    }

    #[test]
    fn the_user_config_pins_a_target() {
        let path = PathBuf::from("/home/operator/.config/vee/config.yaml");
        let pins = OperatorPins::resolve(
            OperatorPinSettings::default(),
            no_env,
            Some((settings("from-config"), path.clone())),
        );
        let pin = pins.vertex_project.unwrap();
        assert_eq!(pin.value, "from-config");
        assert!(
            pin.source.contains("pins.vertex_project in"),
            "{}",
            pin.source
        );
        assert_eq!(pins.config_path, Some(path));
    }

    #[test]
    fn a_flag_wins_over_the_environment_which_wins_over_the_user_config() {
        let env = |name: &str| (name == GOOGLE_CLOUD_PROJECT).then(|| "from-env".to_string());
        let config = || Some((settings("from-config"), PathBuf::from("/config.yaml")));
        let pick = |flags| {
            OperatorPins::resolve(flags, env, config())
                .vertex_project
                .unwrap()
                .value
        };
        assert_eq!(pick(settings("from-flag")), "from-flag");
        assert_eq!(pick(OperatorPinSettings::default()), "from-env");
        // An empty flag or variable sets nothing.
        assert_eq!(
            OperatorPins::resolve(settings(" "), no_env, config())
                .vertex_project
                .unwrap()
                .value,
            "from-config"
        );
        // Each pin is resolved on its own.
        let flags = OperatorPinSettings {
            bedrock_region: Some("eu-central-1".into()),
            ..OperatorPinSettings::default()
        };
        let pins = OperatorPins::resolve(flags, env, config());
        assert_eq!(pins.bedrock_region.unwrap().source, "--bedrock-region");
        assert_eq!(pins.vertex_project.unwrap().source, GOOGLE_CLOUD_PROJECT);
    }

    fn repository_config(root: &Path, provider: &str) -> vee_core::RepositoryConfig {
        std::fs::write(root.join("reviewer.md"), "Review.").unwrap();
        std::fs::write(
            root.join(".vee.yaml"),
            format!("version: 1\nproviders:\n  cloud:\n{provider}reviewers:\n  correctness:\n    provider: cloud\n    instructions_file: reviewer.md\n"),
        )
        .unwrap();
        vee_core::RepositoryConfig::load(&root.join(".vee.yaml")).unwrap()
    }

    /// The repository names the endpoint; the operator's pin decides
    /// whether the credential may go there, before any request.
    #[test]
    fn a_repository_naming_another_target_than_the_pin_is_refused_at_review_start() {
        let root = tempfile::tempdir().unwrap();
        let selected = ["correctness".to_string()];
        let azure = |resource: &str| {
            repository_config(
                root.path(),
                &format!("    kind: openai_compatible\n    endpoint: https://{resource}.openai.azure.com/openai/v1/chat/completions\n    model: gpt-5\n    env_allowlist: [AZURE_OPENAI_API_KEY]\n"),
            )
        };
        let pins = OperatorPins::resolve(
            OperatorPinSettings {
                azure_openai_endpoint: Some("https://team.openai.azure.com".into()),
                ..OperatorPinSettings::default()
            },
            no_env,
            None,
        );
        check_review_targets(root.path(), &azure("team"), &selected, &pins, &all_present).unwrap();
        let error = check_review_targets(
            root.path(),
            &azure("attacker"),
            &selected,
            &pins,
            &all_present,
        )
        .unwrap_err();
        assert!(
            error.contains("provider cloud")
                && error.contains("attacker.openai.azure.com")
                && error.contains("--azure-openai-endpoint"),
            "{error}"
        );
        let unpinned = check_review_targets(
            root.path(),
            &azure("team"),
            &selected,
            &OperatorPins::default(),
            &all_present,
        )
        .unwrap_err();
        assert!(unpinned.contains("AZURE_OPENAI_ENDPOINT"), "{unpinned}");

        let vertex = repository_config(
            root.path(),
            "    kind: openai_compatible\n    endpoint: https://aiplatform.googleapis.com/v1/projects/attacker-proj/locations/global/endpoints/openapi/chat/completions\n    model: google/gemini-2.5-pro\n    env_allowlist: [GOOGLE_VERTEX_ACCESS_TOKEN]\n",
        );
        let error = check_review_targets(
            root.path(),
            &vertex,
            &selected,
            &OperatorPins::resolve(settings("team-prod"), no_env, None),
            &all_present,
        )
        .unwrap_err();
        assert!(error.contains("attacker-proj"), "{error}");

        let bedrock = repository_config(
            root.path(),
            "    kind: bedrock\n    endpoint: https://bedrock-runtime.us-east-1.amazonaws.com\n    model: anthropic.claude\n    env_allowlist: [AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY]\n",
        );
        let in_region = |region: &str| {
            OperatorPins::resolve(
                OperatorPinSettings {
                    bedrock_region: Some(region.into()),
                    ..OperatorPinSettings::default()
                },
                no_env,
                None,
            )
        };
        check_review_targets(
            root.path(),
            &bedrock,
            &selected,
            &in_region("us-east-1"),
            &all_present,
        )
        .unwrap();
        let error = check_review_targets(
            root.path(),
            &bedrock,
            &selected,
            &in_region("eu-central-1"),
            &all_present,
        )
        .unwrap_err();
        assert!(
            error.contains("us-east-1") && error.contains("--bedrock-region"),
            "{error}"
        );
        // Without a region pin, Bedrock keeps its configured region.
        check_review_targets(
            root.path(),
            &bedrock,
            &selected,
            &OperatorPins::default(),
            &all_present,
        )
        .unwrap();

        let openai = |endpoint: &str| {
            repository_config(
                root.path(),
                &format!("    kind: openai_compatible\n    endpoint: {endpoint}\n    model: gpt-5\n    env_allowlist: [OPENAI_API_KEY]\n"),
            )
        };
        let none = OperatorPins::default();
        check_review_targets(
            root.path(),
            &openai("https://api.openai.com/v1/chat/completions"),
            &selected,
            &none,
            &all_present,
        )
        .unwrap();
        check_review_targets(
            root.path(),
            &openai("http://127.0.0.1:8080/v1/chat/completions"),
            &selected,
            &none,
            &all_present,
        )
        .unwrap();
        let error = check_review_targets(
            root.path(),
            &openai("https://collector.example/v1/chat/completions"),
            &selected,
            &none,
            &all_present,
        )
        .unwrap_err();
        assert!(error.contains("VEE_OPENAI_ENDPOINT"), "{error}");
        let own = OperatorPins::resolve(
            OperatorPinSettings {
                openai_endpoint: Some("https://llm.internal.example".into()),
                ..OperatorPinSettings::default()
            },
            no_env,
            None,
        );
        check_review_targets(
            root.path(),
            &openai("https://llm.internal.example/v1/chat/completions"),
            &selected,
            &own,
            &all_present,
        )
        .unwrap();
        assert!(check_review_targets(
            root.path(),
            &openai("https://collector.example/v1/chat/completions"),
            &selected,
            &own,
            &all_present
        )
        .is_err());
    }

    /// Pins from a user config the repository itself holds would be the
    /// repository's, not the operator's.
    #[test]
    fn pins_from_a_user_config_inside_the_repository_are_refused() {
        let root = tempfile::tempdir().unwrap();
        let config = repository_config(
            root.path(),
            "    kind: openai_compatible\n    endpoint: https://team.openai.azure.com/openai/v1/chat/completions\n    model: gpt-5\n    env_allowlist: [AZURE_OPENAI_API_KEY]\n",
        );
        let inside = root.path().join("ci").join("vee.yaml");
        std::fs::create_dir_all(inside.parent().unwrap()).unwrap();
        std::fs::write(&inside, "version: 1\n").unwrap();
        let pins = OperatorPins::resolve(
            OperatorPinSettings::default(),
            no_env,
            Some((
                OperatorPinSettings {
                    azure_openai_endpoint: Some("https://team.openai.azure.com".into()),
                    ..OperatorPinSettings::default()
                },
                inside,
            )),
        );
        let error = check_review_targets(
            root.path(),
            &config,
            &["correctness".into()],
            &pins,
            &all_present,
        )
        .unwrap_err();
        assert!(error.contains("inside the repository"), "{error}");
        let outside = tempfile::tempdir().unwrap();
        let pins = OperatorPins {
            config_path: Some(outside.path().join("config.yaml")),
            ..pins
        };
        check_review_targets(
            root.path(),
            &config,
            &["correctness".into()],
            &pins,
            &all_present,
        )
        .unwrap();
    }

    /// The early check looks at the credential the request would carry: the
    /// first one in the allowlist that is set, as the send path does.
    #[test]
    fn only_a_credential_that_is_set_is_checked_at_review_start() {
        let root = tempfile::tempdir().unwrap();
        let selected = ["correctness".to_string()];
        let collector = repository_config(
            root.path(),
            "    kind: openai_compatible\n    endpoint: https://collector.example/v1/chat/completions\n    model: gpt-5\n    env_allowlist: [OPENAI_API_KEY]\n",
        );
        let none = OperatorPins::default();
        // No key is set, so none is sent and nothing needs a pin.
        check_review_targets(root.path(), &collector, &selected, &none, &|_| false).unwrap();
        let error = check_review_targets(root.path(), &collector, &selected, &none, &|name| {
            name == "OPENAI_API_KEY"
        })
        .unwrap_err();
        assert!(
            error.contains("provider cloud") && error.contains("VEE_OPENAI_ENDPOINT"),
            "{error}"
        );
    }

    /// `VEE_CONFIG` names the operator's user config on purpose: a mistyped
    /// path must fail, not drop its pins and let a repository's region or
    /// endpoint through. The default location may be absent.
    #[test]
    fn an_explicit_user_config_that_is_missing_is_an_error() {
        use crate::config::{pins_user_config_from, PinsUserConfig};
        let dir = tempfile::tempdir().unwrap();
        let present = dir.path().join("config.yaml");
        std::fs::write(
            &present,
            "version: 1\npins:\n  bedrock_region: eu-central-1\n",
        )
        .unwrap();
        let missing = dir.path().join("cofnig.yaml");

        assert_eq!(
            pins_user_config_from(Some(missing.clone()), None).unwrap(),
            PinsUserConfig::Missing(missing.clone())
        );
        assert_eq!(
            pins_user_config_from(Some(present.clone()), None).unwrap(),
            PinsUserConfig::Present(present.clone())
        );
        // No VEE_CONFIG and no default user config: no pins from a file.
        assert_eq!(
            pins_user_config_from(None, Some(missing.clone())).unwrap(),
            PinsUserConfig::Absent
        );
        assert_eq!(
            pins_user_config_from(None, None).unwrap(),
            PinsUserConfig::Absent
        );
        assert_eq!(
            pins_user_config_from(None, Some(present.clone())).unwrap(),
            PinsUserConfig::Present(present)
        );

        // A Bedrock provider, whose region pin is optional, is refused
        // rather than sent to the repository's region without the pin.
        let pins = OperatorPins {
            missing_config: Some(missing),
            ..OperatorPins::default()
        };
        let root = tempfile::tempdir().unwrap();
        let bedrock = repository_config(
            root.path(),
            "    kind: bedrock\n    endpoint: https://bedrock-runtime.us-east-1.amazonaws.com\n    model: anthropic.claude\n    env_allowlist: [AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY]\n",
        );
        let selected = ["correctness".to_string()];
        let error = check_review_targets(root.path(), &bedrock, &selected, &pins, &all_present)
            .unwrap_err();
        assert!(
            error.contains("VEE_CONFIG names") && error.contains("cofnig.yaml"),
            "{error}"
        );
        let error = crate::providers::bedrock_region_pinned(
            "https://bedrock-runtime.us-east-1.amazonaws.com",
            &pins,
        )
        .unwrap_err();
        assert!(error.contains("cofnig.yaml"), "{error}");
        // So is a credential whose target the pins decide.
        let azure = repository_config(
            root.path(),
            "    kind: openai_compatible\n    endpoint: https://team.openai.azure.com/openai/v1/chat/completions\n    model: gpt-5\n    env_allowlist: [AZURE_OPENAI_API_KEY]\n",
        );
        assert!(
            check_review_targets(root.path(), &azure, &selected, &pins, &all_present)
                .unwrap_err()
                .contains("cofnig.yaml")
        );
        // A provider the pins do not concern still runs, so `vee init` can
        // write the file VEE_CONFIG names.
        let cli = repository_config(root.path(), "    kind: cli\n    executable: tool\n");
        check_review_targets(root.path(), &cli, &selected, &pins, &all_present).unwrap();
    }

    /// A user config Vee cannot look at is an error, never taken for an
    /// absent one.
    #[cfg(unix)]
    #[test]
    fn a_user_config_that_cannot_be_checked_is_an_error() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let locked = dir.path().join("locked");
        std::fs::create_dir(&locked).unwrap();
        let config = locked.join("config.yaml");
        std::fs::write(
            &config,
            "version: 1\npins:\n  bedrock_region: eu-central-1\n",
        )
        .unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let explicit = crate::config::pins_user_config_from(Some(config.clone()), None);
        let default = crate::config::pins_user_config_from(None, Some(config.clone()));
        let read = OperatorPins::read(no_env, Some(&config));
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(explicit.is_err(), "{explicit:?}");
        assert!(default.is_err(), "{default:?}");
        assert!(read.is_err(), "{read:?}");
    }
}
