//! One setting for how strict Vee is (ADR 0089): what follows from a finding,
//! never how serious it is.

use super::*;

/// How strict: the later, the stricter.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Advisory,
    Regular,
    Strict,
}

/// Turn `mode` into `policy`'s blocking settings, keeping what `written`
/// states where that is stricter.
/// Which of the settings a mode decides a policy writes itself.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Stated {
    block_severities: Present,
    on_unreviewed: Present,
}

/// Whether a key appears, whatever its value: a written `null` is written.
#[derive(Clone, Copy, Default)]
pub struct Present(pub bool);

impl<'de> Deserialize<'de> for Present {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        serde::de::IgnoredAny::deserialize(from).map(|_| Self(true))
    }
}

/// The same reading as the policies themselves get, names included.
#[derive(Deserialize)]
struct StatedFile {
    #[serde(default)]
    policy: Option<Stated>,
    #[serde(default)]
    policy_profiles: std::collections::BTreeMap<String, Stated>,
}

fn resolve(policy: &mut PolicyConfig, mode: Mode, stated: Option<&Stated>) {
    let mut blocks: Vec<String> = mode
        .severities()
        .into_iter()
        .map(|one| format!("{one:?}").to_lowercase())
        .collect();
    if stated.is_some_and(|stated| stated.block_severities.0) {
        for severity in &policy.block_severities {
            if !blocks.contains(severity) {
                blocks.push(severity.clone());
            }
        }
    }
    policy.block_severities = blocks;
    policy.minimum_confidence = policy.minimum_confidence.min(default_confidence());
    // A written `block` stays and a written `allow` gives way to the mode;
    // anything else stays as it is, to be refused.
    let written = stated.is_some_and(|stated| stated.on_unreviewed.0);
    if !written || policy.on_unreviewed == "allow" {
        policy.on_unreviewed = mode.on_unreviewed().into();
    }
}

/// How the gate's note of a lowered run begins: such a run never approves.
pub const LOWERED: &str = "mode lowered from ";
/// A pass that only a mode below `regular` gives; such a change is left to a
/// person.
pub const PASSED_OVER: &str = "the mode let through ";

/// The blocking severities a file writes itself: they stay on top of a mode.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Written {
    pub blocks: Vec<String>,
    pub profiles: std::collections::BTreeMap<String, Vec<String>>,
}

/// A mode for the files under some paths; it can only raise the repository's.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PathMode {
    pub paths: Vec<String>,
    pub mode: Mode,
}

/// The folder modes as one change meets them. They only add to what the
/// repository's policy stops.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct Strictness {
    modes: Vec<PathMode>,
    /// New name to old name of each moved file.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    renamed: std::collections::BTreeMap<String, Mode>,
    /// For a finding without a file: the strictest of any changed file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    anywhere: Option<Mode>,
    /// The repository-wide mode, to say what it and another would do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    report: Option<ModeReport>,
    /// Severities written by hand: every mode stops on them too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    also: Vec<Severity>,
}

/// The mode in use, as the output names it.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ModeReport {
    pub mode: Mode,
    /// The base branch sets none: its single settings count beside it.
    pub base_settings_too: bool,
    /// `--mode` lowered this run, from the configured mode or, with none,
    /// from the configured settings.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub lowered_from: Option<Option<Mode>>,
    /// The protected policy's lowest mode: no mode stops less.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lowest: Option<Mode>,
}

/// The strictest mode a folder gives `path`.
pub fn strictest_folder(modes: &[PathMode], path: &str) -> Option<Mode> {
    modes
        .iter()
        .filter(|one| one.paths.iter().any(|glob| glob_matches(glob, path)))
        .map(|one| one.mode)
        .max()
}

/// A field that is there holds a value, also when that value is `null`.
fn present<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Option<Option<Mode>>, D::Error> {
    Option::<Mode>::deserialize(from).map(Some)
}

impl Strictness {
    pub fn of<'a>(
        modes: &[PathMode],
        changed: impl IntoIterator<Item = &'a str>,
        renamed: std::collections::BTreeMap<String, Mode>,
    ) -> Self {
        let mut folders = Self {
            modes: modes.to_vec(),
            renamed,
            anywhere: None,
            report: None,
            also: Vec::new(),
        };
        folders.anywhere = changed
            .into_iter()
            .filter_map(|path| folders.mode_of(Some(path)))
            .max();
        folders
    }

    pub fn is_empty(&self) -> bool {
        self.modes.is_empty() && self.report.is_none()
    }

    #[must_use]
    pub fn reporting(mut self, report: Option<ModeReport>, written: Vec<Severity>) -> Self {
        // Only a report has a use for them.
        self.also = report.map_or_else(Vec::new, |_| written);
        self.report = report;
        self
    }

    /// The strictest folder mode of `path`, by its name and by where it was;
    /// `None` where no folder names it.
    pub fn mode_of(&self, path: Option<&str>) -> Option<Mode> {
        let Some(path) = path else {
            return self.anywhere;
        };
        strictest_folder(&self.modes, path).max(self.renamed.get(path).copied())
    }
}

impl Mode {
    /// Whether a changed file no reviewer received stops the change here.
    pub fn stops_on_unreviewed(self) -> bool {
        self.on_unreviewed() == "block"
    }

    pub(crate) fn severities(self) -> Vec<Severity> {
        match self {
            Self::Advisory => vec![],
            Self::Regular => vec![Severity::Critical, Severity::High],
            Self::Strict => vec![Severity::Critical, Severity::High, Severity::Medium],
        }
    }

    /// The highest threshold a mode's severities stop at.
    pub(crate) fn confidence(policy: u8) -> u8 {
        policy.min(default_confidence())
    }
}

impl RepositoryConfig {
    /// Turn `mode` into the single settings it stands for, adding what `raw`
    /// writes itself where that is stricter. Without a mode nothing changes.
    pub(crate) fn apply_mode(&mut self, raw: &str, run: Option<Mode>) -> Result<(), String> {
        self.mode = run.or(self.mode);
        if self.modes.iter().any(|one| one.paths.is_empty()) {
            return Err("modes entries need at least one path".into());
        }
        // Which single settings the file writes itself: the rest are
        // defaults, and the mode's take their place. A profile is resolved
        // the same way, to be added on top when it is selected.
        let stated: StatedFile = serde_yaml::from_str(raw).map_err(|e| e.to_string())?;
        let blocks = |stated: Option<&Stated>, of: &PolicyConfig| {
            stated
                .filter(|stated| stated.block_severities.0)
                .map_or_else(Vec::new, |_| of.block_severities.clone())
        };
        self.written.blocks = blocks(stated.policy.as_ref(), &self.policy);
        for (name, profile) in &self.policy_profiles {
            self.written.profiles.insert(
                name.clone(),
                blocks(stated.policy_profiles.get(name), profile),
            );
        }
        // Without a mode the settings stand as they are; what is written is
        // noted all the same, since the file may be merged with one that has one.
        let Some(mode) = self.mode else {
            return Ok(());
        };
        resolve(&mut self.policy, mode, stated.policy.as_ref());
        for (name, profile) in &mut self.policy_profiles {
            resolve(profile, mode, stated.policy_profiles.get(name));
        }
        Ok(())
    }
}

impl RepositoryConfig {
    /// Whether `run` stops less than `self` does.
    ///
    /// Asked of the policy and of each profile a run may select.
    pub fn stops_more_than(&self, run: &Self) -> bool {
        let weaker = |ours: &PolicyConfig, theirs: &PolicyConfig| {
            ours.block_severities
                .iter()
                .any(|severity| !theirs.block_severities.contains(severity))
                || theirs.minimum_confidence > ours.minimum_confidence
                || (ours.on_unreviewed == "block" && theirs.on_unreviewed != "block")
        };
        std::iter::once(None)
            .chain(self.policy_profiles.keys().map(Some))
            .any(|profile| {
                let selected = |config: &Self| {
                    let mut config = config.clone();
                    // A profile only one side has cannot be selected on both.
                    let _ = config.select_policy_profile(profile.map(String::as_str));
                    config.policy
                };
                weaker(&selected(self), &selected(run))
            })
    }

    /// The severities written by hand, which stay on top of any mode.
    pub fn written_blocks(&self) -> Vec<Severity> {
        let profile = self
            .active_policy_profile
            .as_ref()
            .and_then(|name| self.written.profiles.get(name));
        self.written
            .blocks
            .iter()
            .chain(profile.into_iter().flatten())
            .chain(
                self.pack_policies
                    .iter()
                    .flat_map(|policy| &policy.block_severities),
            )
            .filter_map(|severity| match severity.as_str() {
                "critical" => Some(Severity::Critical),
                "high" => Some(Severity::High),
                "medium" => Some(Severity::Medium),
                "low" => Some(Severity::Low),
                "info" => Some(Severity::Info),
                _ => None,
            })
            .collect()
    }
}

impl Policy {
    /// What the gate says about its mode: which one, what another would
    /// have stopped, and what only confidence let through. Nothing without a
    /// mode.
    pub(crate) fn mode_notes(
        &self,
        status: GateStatus,
        blocked: usize,
        findings: &[&Finding],
        reviewer_policies: &std::collections::BTreeMap<String, ReviewerPolicy>,
    ) -> Vec<String> {
        let Some(report) = self.strictness.report else {
            return Vec::new();
        };
        let name = |mode: Mode| format!("{mode:?}").to_lowercase();
        let plural = |count: usize| if count == 1 { "" } else { "s" };
        let outcome = match status {
            GateStatus::Pass => "passes",
            GateStatus::Block => "stops the change",
            GateStatus::Incomplete => "is incomplete",
        };
        let mut head = format!("mode {}: {outcome}", name(report.mode));
        if report.base_settings_too {
            head.push_str(" (the base branch sets no mode: its own settings count too)");
        }
        // The base and the change may name one folder twice: the stricter
        // mode applies, and only that one is said.
        let mut folders = std::collections::BTreeMap::<&str, Mode>::new();
        for folder in &self.strictness.modes {
            for path in &folder.paths {
                let held = folders.entry(path).or_insert(folder.mode);
                *held = (*held).max(folder.mode);
            }
        }
        for mode in [Mode::Regular, Mode::Strict] {
            let paths: Vec<&str> = folders
                .iter()
                .filter(|(_, one)| **one == mode && mode > report.mode)
                .map(|(path, _)| *path)
                .collect();
            if !paths.is_empty() {
                head.push_str(&format!("; {} is {}", paths.join(", "), name(mode)));
            }
        }
        let threshold = Mode::confidence(self.minimum_confidence);
        // Every count below asks the gate's own question, so that no sentence
        // can disagree with what the gate does.
        let stops =
            |policy: &Policy, finding: &Finding| policy.would_block(reviewer_policies, finding);
        let under = |mode: Mode| {
            let mut policy = self.clone();
            let mode = report.lowest.map_or(mode, |lowest| mode.max(lowest));
            policy.block_severities = mode.severities();
            policy.block_severities.extend(&self.strictness.also);
            policy.minimum_confidence = threshold;
            policy
        };
        let count = |policy: &Policy| findings.iter().filter(|one| stops(policy, one)).count();
        for other in [Mode::Regular, Mode::Strict] {
            let would = count(&under(other));
            if other != report.mode && (would > blocked || (other < report.mode && blocked > 0)) {
                head.push_str(&format!(
                    "; {} would stop on {would} finding{}",
                    name(other),
                    plural(would)
                ));
            }
        }
        // High or critical, not stopped, and a sure finding would have been.
        let unsure = findings
            .iter()
            .filter(|finding| {
                let sure = Finding {
                    confidence: Some(100),
                    ..(**finding).clone()
                };
                finding.confidence.unwrap_or(0) < threshold
                    && self.effective_severity(finding).rank() >= Severity::High.rank()
                    && !stops(self, finding)
                    && stops(self, &sure)
            })
            .count();
        let mut notes = vec![head];
        if report.mode < Mode::Regular && status == GateStatus::Pass {
            let regular = count(&under(Mode::Regular));
            if regular > 0 {
                notes.push(format!(
                    "{PASSED_OVER}{regular} finding{} that regular would stop on",
                    plural(regular)
                ));
            }
        }
        if let Some(from) = report.lowered_from {
            notes.push(format!(
                "{LOWERED}{} to {} for this run by --mode",
                from.map_or_else(|| "the configured settings".to_owned(), name),
                name(report.mode)
            ));
        }
        if unsure > 0 {
            notes.push(format!(
                "{unsure} high or critical finding{} did not stop the change: Vee is less than {threshold}% sure",
                plural(unsure)
            ));
        }
        notes
    }
}

impl RepositoryConfig {
    /// Hold the policy to a protected policy's lowest mode: nothing in the
    /// repository or a run goes below it.
    pub fn hold_lowest_mode(&mut self, lowest: Mode) {
        // The mode applied as anywhere else; what is stricter stays.
        let mut under = self.policy.clone();
        resolve(&mut under, lowest, None);
        self.policy = packs::strictest(&self.policy, &under);
        self.mode = self.mode.max(Some(lowest));
        self.trust.lowest_mode = self.trust.lowest_mode.max(Some(lowest));
    }
}

impl Mode {
    /// What a changed file no reviewer received does.
    fn on_unreviewed(self) -> &'static str {
        match self {
            Self::Strict => "block",
            Self::Advisory | Self::Regular => "allow",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(rest: &str, base: Option<&str>) -> Result<RepositoryConfig, String> {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(".vee.yaml");
        std::fs::write(&path, format!("version: 1\n{rest}")).unwrap();
        let base = base.map(|base| format!("version: 1\n{base}"));
        RepositoryConfig::load_with_trust(
            &path,
            directory.path(),
            None,
            false,
            base.as_deref().map(|yaml| TrustedSource {
                source: "refs/heads/main at 1234567",
                yaml: Some(yaml),
                missing: None,
                packs: &[],
            }),
        )
    }

    /// What the gate goes by: blocking severities, threshold, unread files.
    fn effect(rest: &str, base: Option<&str>) -> (String, u8, String) {
        let policy = load(rest, base).unwrap().policy;
        (
            policy.block_severities.join(" "),
            policy.minimum_confidence,
            policy.on_unreviewed,
        )
    }

    fn is(blocks: &str, confidence: u8, unreviewed: &str) -> (String, u8, String) {
        (blocks.to_owned(), confidence, unreviewed.to_owned())
    }

    #[test]
    fn without_a_mode_nothing_changes() {
        assert_eq!(effect("", None), is("critical high", 80, "block"));
        let config = load("", None).unwrap();
        let written = serde_json::to_value(&config).unwrap();
        assert!(written.get("mode").is_none() && written.get("modes").is_none());
    }

    #[test]
    fn each_mode_stands_for_its_settings() {
        assert_eq!(effect("mode: advisory\n", None), is("", 80, "allow"));
        assert_eq!(
            effect("mode: regular\n", None),
            is("critical high", 80, "allow")
        );
        assert_eq!(
            effect("mode: strict\n", None),
            is("critical high medium", 80, "block")
        );
    }

    #[test]
    fn written_settings_only_add_to_a_mode() {
        let added = "mode: regular\npolicy:\n  block_severities: [medium]\n  on_unreviewed: block\n  minimum_confidence: 60\n";
        assert_eq!(effect(added, None), is("critical high medium", 60, "block"));
        let looser = "mode: strict\npolicy:\n  block_severities: []\n  on_unreviewed: allow\n  minimum_confidence: 95\n";
        assert_eq!(
            effect(looser, None),
            is("critical high medium", 80, "block")
        );
    }

    #[test]
    fn the_stricter_of_base_and_change_counts() {
        let (advisory, regular, strict) = ("mode: advisory\n", "mode: regular\n", "mode: strict\n");
        assert_eq!(
            effect(advisory, Some(strict)),
            is("critical high medium", 80, "block")
        );
        assert_eq!(
            effect(strict, Some(regular)),
            is("critical high medium", 80, "block")
        );
        // A base without a mode counts with its own settings.
        assert_eq!(effect(advisory, Some("")), is("critical high", 80, "block"));
        let config = load(advisory, Some(strict)).unwrap();
        assert_eq!(config.mode, Some(Mode::Strict));
        assert!(config.trust.gate.contains(&"mode".to_owned()));
    }

    #[test]
    fn folder_modes_of_both_sides_are_kept_and_checked() {
        let folder = |path: &str| format!("modes:\n  - {{ paths: [\"{path}\"], mode: strict }}\n");
        let config = load(&folder("a/**"), Some(&folder("b/**"))).unwrap();
        let paths: Vec<&str> = config
            .modes
            .iter()
            .map(|one| one.paths[0].as_str())
            .collect();
        assert_eq!(paths, ["a/**", "b/**"]);
        assert!(load("modes:\n  - { paths: [], mode: strict }\n", None).is_err());
        assert!(load("mode: relaxed\n", None).is_err());
    }
}

#[cfg(test)]
mod folder_tests {
    use super::*;

    #[test]
    fn a_path_has_the_strictest_mode_of_its_folders_and_its_old_name() {
        let folder = |glob: &str, mode| PathMode {
            paths: vec![glob.to_owned()],
            mode,
        };
        let modes = [
            folder("pay/**", Mode::Strict),
            folder("docs/**", Mode::Advisory),
        ];
        let renamed = [("lib/moved.rs".to_owned(), Mode::Strict)];
        let folders = Strictness::of(&modes, ["lib/moved.rs", "docs/a.md"], renamed.into());
        assert_eq!(folders.mode_of(Some("pay/x.rs")), Some(Mode::Strict));
        assert_eq!(folders.mode_of(Some("lib/moved.rs")), Some(Mode::Strict));
        assert_eq!(folders.mode_of(Some("lib/other.rs")), None);
        // Without a file: the strictest mode of anything the change touches.
        assert_eq!(folders.mode_of(None), Some(Mode::Strict));
        let quiet = Strictness::of(&modes, ["docs/a.md"], Default::default());
        assert_eq!(quiet.mode_of(None), Some(Mode::Advisory));
    }
}

#[cfg(test)]
mod profile_tests {
    use super::*;

    /// The policy after selecting the profile `p`.
    fn selected(mode: &str, profile: &str) -> (String, String) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(".vee.yaml");
        std::fs::write(
            &path,
            format!("version: 1\n{mode}policy_profiles:\n  p:\n{profile}"),
        )
        .unwrap();
        let mut config = RepositoryConfig::load(&path).unwrap();
        config.select_policy_profile(Some("p")).unwrap();
        (
            config.policy.block_severities.join(" "),
            config.policy.on_unreviewed,
        )
    }

    fn is(blocks: &str, unreviewed: &str) -> (String, String) {
        (blocks.to_owned(), unreviewed.to_owned())
    }

    #[test]
    fn a_profile_is_added_on_top_of_a_mode() {
        let medium = "    block_severities: [medium]\n";
        assert_eq!(
            selected("mode: regular\n", medium),
            is("critical high medium", "allow")
        );
        let loose = "    block_severities: []\n    on_unreviewed: allow\n";
        assert_eq!(
            selected("mode: strict\n", loose),
            is("critical high medium", "block")
        );
        // Without a mode a profile takes the policy's place, as before.
        assert_eq!(selected("", medium), is("medium", "block"));
    }
}

#[cfg(test)]
mod run_tests {
    use super::*;

    fn load(rest: &str, run: Option<Mode>) -> RepositoryConfig {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(".vee.yaml");
        std::fs::write(&path, format!("version: 1\n{rest}")).unwrap();
        RepositoryConfig::load_for_run(&path, directory.path(), None, false, None, run).unwrap()
    }

    #[test]
    fn a_second_profile_is_added_to_the_mode_not_to_the_first() {
        let mut config = load(
            "mode: regular\npolicy_profiles:\n  a: { block_severities: [medium] }\n  b: { block_severities: [low] }\n",
            None,
        );
        config.select_policy_profile(Some("a")).unwrap();
        config.select_policy_profile(Some("b")).unwrap();
        assert_eq!(config.policy.block_severities, ["critical", "high", "low"]);
    }

    #[test]
    fn clearing_a_profile_keeps_a_pack_added_after_it() {
        let mut config = load("mode: regular\npolicy_profiles:\n  a: {}\n", None);
        config.select_policy_profile(Some("a")).unwrap();
        config.add_pack_policy(&PolicyConfig {
            block_severities: vec!["low".into()],
            ..PolicyConfig::default()
        });
        config.select_policy_profile(None).unwrap();
        assert!(config.policy.block_severities.contains(&"low".to_owned()));
    }

    /// What the notes say about one high finding Vee is 70% sure of.
    fn unsure_note(mode: Mode) -> String {
        let blocks = match mode {
            Mode::Advisory => Vec::new(),
            _ => vec![Severity::Critical, Severity::High],
        };
        let policy = Policy {
            block_severities: blocks,
            minimum_confidence: 80,
            required_review_complete: false,
            required_verifications: Vec::new(),
            analyzer_block_levels: Default::default(),
            severity_floors: Vec::new(),
            strictness: Strictness::of(&[], [], Default::default()).reporting(
                Some(ModeReport {
                    mode,
                    base_settings_too: false,
                    lowered_from: None,
                    lowest: None,
                }),
                Vec::new(),
            ),
        };
        let finding: Finding = serde_json::from_value(serde_json::json!({
            "id": "f", "fingerprint": "f", "category": "correctness", "severity": "high",
            "confidence": 70, "rationale": "wrong", "path": "a.rs", "line": 1,
            "provenance": "model_inference"
        }))
        .unwrap();
        policy
            .mode_notes(GateStatus::Pass, 0, &[&finding], &Default::default())
            .join("; ")
    }

    #[test]
    fn a_finding_a_reviewers_rule_stopped_did_not_slip_through() {
        let policy = Policy {
            block_severities: vec![Severity::Critical, Severity::High],
            minimum_confidence: 80,
            required_review_complete: false,
            required_verifications: Vec::new(),
            analyzer_block_levels: Default::default(),
            severity_floors: Vec::new(),
            strictness: Strictness::of(&[], [], Default::default()).reporting(
                Some(ModeReport {
                    mode: Mode::Regular,
                    base_settings_too: false,
                    lowered_from: None,
                    lowest: None,
                }),
                Vec::new(),
            ),
        };
        let finding: Finding = serde_json::from_value(serde_json::json!({
            "id": "f", "fingerprint": "f", "category": "correctness", "severity": "high",
            "confidence": 70, "rationale": "wrong", "path": "a.rs", "line": 1,
            "provenance": "model_inference", "reviewer_ids": ["r"]
        }))
        .unwrap();
        let own = [(
            "r".to_owned(),
            ReviewerPolicy {
                block_severities: vec![Severity::High],
                minimum_confidence: 50,
            },
        )]
        .into();
        let said = policy
            .mode_notes(GateStatus::Block, 1, &[&finding], &own)
            .join("; ");
        assert!(!said.contains("did not stop"), "{said}");
    }

    #[test]
    fn confidence_is_named_only_where_it_decided() {
        assert!(unsure_note(Mode::Regular).contains("less than 80% sure"));
        assert!(!unsure_note(Mode::Advisory).contains("sure"));
    }

    #[test]
    fn a_profile_named_by_a_number_keeps_what_is_written() {
        let mut config = load(
            "mode: regular\npolicy_profiles:\n  2025: { block_severities: [medium], on_unreviewed: block }\n",
            None,
        );
        config.select_policy_profile(Some("2025")).unwrap();
        assert!(config
            .policy
            .block_severities
            .contains(&"medium".to_owned()));
        assert_eq!(config.policy.on_unreviewed, "block");
    }

    #[test]
    fn a_protected_minimum_stops_as_much_as_the_mode_itself() {
        let mut config = load(
            "policy:\n  block_severities: [high]\n  minimum_confidence: 95\n",
            None,
        );
        config.hold_lowest_mode(Mode::Advisory);
        assert_eq!(config.policy.minimum_confidence, 80);
        assert!(config.policy.block_severities.contains(&"high".to_owned()));
        assert_eq!(config.policy.on_unreviewed, "block");
    }

    #[test]
    fn a_run_that_weakens_only_a_profile_lowers() {
        let settings =
            "policy:\n  block_severities: []\n  on_unreviewed: allow\npolicy_profiles:\n  p: {}\n";
        let configured = load(settings, None);
        assert!(configured.stops_more_than(&load(settings, Some(Mode::Advisory))));
        assert!(!configured.stops_more_than(&load(settings, Some(Mode::Strict))));
    }

    #[test]
    fn a_lowering_from_the_settings_survives_being_read_back() {
        let report = ModeReport {
            mode: Mode::Advisory,
            base_settings_too: false,
            lowered_from: Some(None),
            lowest: None,
        };
        let written = serde_json::to_string(&report).unwrap();
        assert_eq!(
            serde_json::from_str::<ModeReport>(&written).unwrap(),
            report
        );
    }
}
