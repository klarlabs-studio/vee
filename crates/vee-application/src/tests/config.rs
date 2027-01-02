use super::*;

#[test]
fn protected_policy_can_only_strengthen_repository_policy() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::create_dir(directory.path().join(".vee")).unwrap();
    std::fs::write(
        directory.path().join(".vee.yaml"),
        r#"
version: 1
providers:
  p: { kind: cli, executable: fake }
reviewers:
  correctness: { provider: p, instructions_file: review.md, enabled: true }
verification:
  unit: { executable: true }
policy:
  required_reviewers: []
  required_verifications: []
  block_severities: [high]
  minimum_confidence: 40
  on_incomplete: allow
  acceptance:
    require_passing_verification: false
    required_verification_profiles: []
policy_profiles:
  relaxed:
    required_reviewers: []
    required_verifications: []
    block_severities: []
    minimum_confidence: 0
    on_incomplete: allow
"#,
    )
    .unwrap();
    let mut config = RepositoryConfig::load(&directory.path().join(".vee.yaml")).unwrap();
    config.select_policy_profile(Some("relaxed")).unwrap();
    std::fs::write(
        directory.path().join(".vee/policy.yaml"),
        r#"
required_reviewers: [correctness]
required_verifications: [unit]
block_severities: [critical]
minimum_confidence: 90
on_incomplete: block
acceptance:
  require_passing_verification: true
  required_verification_profiles: [unit]
"#,
    )
    .unwrap();
    apply_protected_policy(directory.path(), &mut config).unwrap();
    assert_eq!(config.policy.required_reviewers, vec!["correctness"]);
    assert_eq!(config.policy.required_verifications, vec!["unit"]);
    assert_eq!(config.policy.block_severities, vec!["critical"]);
    // A finding blocks at or above the threshold, so the lower value is the
    // stricter one: the profile's 0 stays.
    assert_eq!(config.policy.minimum_confidence, 0);
    assert_eq!(config.policy.on_incomplete, "block");
    assert!(config.policy.acceptance.require_passing_verification);
    assert_eq!(
        config.policy.acceptance.required_verification_profiles,
        vec!["unit"]
    );
}

#[test]
fn protected_policy_adds_severity_floors_that_the_repository_cannot_drop() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::create_dir(directory.path().join(".vee")).unwrap();
    std::fs::write(
        directory.path().join(".vee.yaml"),
        "version: 1\npolicy:\n  severity_floors:\n    - categories: [security]\n      minimum: high\n",
    )
    .unwrap();
    std::fs::write(
        directory.path().join(".vee/policy.yaml"),
        "severity_floors:\n  - paths: [\"payments/**\"]\n    minimum: critical\n",
    )
    .unwrap();
    let mut config = RepositoryConfig::load(&directory.path().join(".vee.yaml")).unwrap();
    apply_protected_policy(directory.path(), &mut config).unwrap();
    assert_eq!(config.policy.severity_floors.len(), 2);
    assert_eq!(
        config.policy.severity_floors[1].minimum,
        vee_core::Severity::Critical
    );
    std::fs::write(
        directory.path().join(".vee/policy.yaml"),
        "severity_floors:\n  - minimum: high\n",
    )
    .unwrap();
    let mut config = RepositoryConfig::load(&directory.path().join(".vee.yaml")).unwrap();
    assert!(apply_protected_policy(directory.path(), &mut config)
        .unwrap_err()
        .contains("protected policy.severity_floors"));
}

#[test]
fn protected_policy_lowers_the_confidence_threshold_but_never_raises_it() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::create_dir(directory.path().join(".vee")).unwrap();
    std::fs::write(
        directory.path().join(".vee.yaml"),
        "version: 1\npolicy:\n  minimum_confidence: 40\n",
    )
    .unwrap();
    let load = || RepositoryConfig::load(&directory.path().join(".vee.yaml")).unwrap();

    std::fs::write(
        directory.path().join(".vee/policy.yaml"),
        "minimum_confidence: 20\n",
    )
    .unwrap();
    let mut config = load();
    apply_protected_policy(directory.path(), &mut config).unwrap();
    assert_eq!(config.policy.minimum_confidence, 20);

    std::fs::write(
        directory.path().join(".vee/policy.yaml"),
        "minimum_confidence: 90\n",
    )
    .unwrap();
    let mut config = load();
    apply_protected_policy(directory.path(), &mut config).unwrap();
    assert_eq!(config.policy.minimum_confidence, 40);

    // A protected file that does not mention the threshold leaves it alone,
    // rather than applying the field's default.
    std::fs::write(
        directory.path().join(".vee/policy.yaml"),
        "block_severities: [critical]\n",
    )
    .unwrap();
    let mut config = load();
    apply_protected_policy(directory.path(), &mut config).unwrap();
    assert_eq!(config.policy.minimum_confidence, 40);
}

#[test]
fn protected_policy_rejects_unknown_requirements() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::create_dir(directory.path().join(".vee")).unwrap();
    std::fs::write(directory.path().join(".vee.yaml"), "version: 1\n").unwrap();
    std::fs::write(
        directory.path().join(".vee/policy.yaml"),
        "required_reviewers: [missing]\n",
    )
    .unwrap();
    let mut config = RepositoryConfig::load(&directory.path().join(".vee.yaml")).unwrap();
    assert!(apply_protected_policy(directory.path(), &mut config)
        .unwrap_err()
        .contains("unknown reviewer"));
}

/// A repository whose names are bare numbers, and a file with every setting a
/// protected policy may write.
const NUMBERED: &str = "version: 1\nproviders:\n  1: { kind: cli, executable: fake }\nreviewers:\n  2: { provider: 1, instructions_file: review.md }\nverification:\n  2025: { executable: true }\npolicy:\n  required_reviewers: [2]\n  required_verifications: [2025]\npolicy_profiles:\n  2026: { required_verifications: [2025] }\n";

/// Loaded as `main` does it, by reading the text into the type.
#[test]
fn example_configurations_load_as_the_text_reads() {
    let examples = [
        include_str!("../../../../.vee.yaml"),
        NUMBERED,
        "version: 1\n",
        "version: 1\npolicy:\n  block_severities: [medium]\n  on_unreviewed: allow\n",
    ];
    for text in examples {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(".vee.yaml");
        std::fs::write(&path, text).unwrap();
        let read: RepositoryConfig = serde_yaml::from_str(text).unwrap();
        let loaded =
            RepositoryConfig::load(&path).unwrap_or_else(|error| panic!("{error}:\n{text}"));
        assert_eq!(
            serde_json::to_value(&loaded.policy).unwrap(),
            serde_json::to_value(&read.policy).unwrap()
        );
        assert_eq!(
            serde_json::to_value(&loaded.policy_profiles).unwrap(),
            serde_json::to_value(&read.policy_profiles).unwrap()
        );
    }
}

#[test]
fn a_protected_policy_may_name_things_by_bare_numbers() {
    let protected = [
        "required_reviewers: [2]\nrequired_verifications: [2025]\n",
        "mode: strict\nrequired_reviewers: [2]\nrequired_verifications: [2025]\n",
        "acceptance:\n  required_verification_profiles: [2025]\n",
        "mode: regular\n",
        "",
        "# nothing\n",
    ];
    for text in protected {
        let directory = tempfile::tempdir().unwrap();
        std::fs::create_dir(directory.path().join(".vee")).unwrap();
        std::fs::write(directory.path().join(".vee.yaml"), NUMBERED).unwrap();
        std::fs::write(directory.path().join(".vee/policy.yaml"), text).unwrap();
        let mut config = RepositoryConfig::load(&directory.path().join(".vee.yaml")).unwrap();
        apply_protected_policy(directory.path(), &mut config)
            .unwrap_or_else(|error| panic!("{error}:\n{text}"));
        assert_eq!(config.policy.required_verifications, ["2025"]);
    }
    let directory = tempfile::tempdir().unwrap();
    std::fs::create_dir(directory.path().join(".vee")).unwrap();
    std::fs::write(directory.path().join(".vee.yaml"), NUMBERED).unwrap();
    std::fs::write(directory.path().join(".vee/policy.yaml"), "moed: strict\n").unwrap();
    let mut config = RepositoryConfig::load(&directory.path().join(".vee.yaml")).unwrap();
    assert!(apply_protected_policy(directory.path(), &mut config).is_err());
}

/// Written is written: a `null` is not a setting left out. Every setting a
/// mode decides is accepted or refused beside a mode as without one, in a
/// protected policy and in `.vee.yaml`.
#[test]
fn a_written_null_is_not_read_as_left_out() {
    let fields = [
        "block_severities",
        "minimum_confidence",
        "on_incomplete",
        "on_unreviewed",
    ];
    let protected = |text: String| {
        let directory = tempfile::tempdir().unwrap();
        std::fs::create_dir(directory.path().join(".vee")).unwrap();
        std::fs::write(directory.path().join(".vee.yaml"), NUMBERED).unwrap();
        std::fs::write(directory.path().join(".vee/policy.yaml"), text).unwrap();
        let mut config = RepositoryConfig::load(&directory.path().join(".vee.yaml")).unwrap();
        apply_protected_policy(directory.path(), &mut config).map(|()| config.policy)
    };
    let repository = |mode: &str, line: &str| {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(".vee.yaml");
        std::fs::write(&path, format!("version: 1\n{mode}policy:\n  {line}\n")).unwrap();
        RepositoryConfig::load_for_run(&path, directory.path(), None, false, None, None)
    };
    let mut wrong = Vec::new();
    for field in fields {
        for null in ["null", "~", ""] {
            let line = format!("{field}: {null}");
            let refused = protected(format!("{line}\n")).is_err();
            if protected(format!("mode: advisory\n{line}\n")).is_err() != refused {
                wrong.push(format!(
                    "protected `{line}`: refused without a mode {refused}"
                ));
            }
            let refused = repository("", &line).is_err();
            if repository("mode: advisory\n", &line).is_err() != refused {
                wrong.push(format!(
                    ".vee.yaml `{line}`: refused without a mode {refused}"
                ));
            }
        }
    }
    for null in ["null", "~", ""] {
        if protected(format!("mode: {null}\n")).is_ok() {
            wrong.push(format!("protected `mode: {null}` is taken"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
