use super::*;
#[cfg(unix)]
use std::process::Command;
#[cfg(unix)]
use vee_core::ports::*;
use vee_store_sqlite::ReviewStore;

#[test]
fn gate_result_exit_codes_match_cli_contract() {
    for (status, expected) in [
        (GateStatus::Pass, 0),
        (GateStatus::Block, 1),
        (GateStatus::Incomplete, 2),
    ] {
        let decision = GateDecision {
            schema_version: 1,
            decision_id: "decision".into(),
            snapshot_id: "snapshot".into(),
            effective_config_digest: "config".into(),
            policy_digest: "policy".into(),
            status,
            blocking_findings: vec![],
            verification_run_ids: vec![],
            evidence_digest: "evidence".into(),
            reasons: vec![],
            replay_inputs: None,
        };
        let result = GateCheckResult::from_decision("review", "snapshot", "snapshot", decision);
        assert_eq!(result.exit_code(), expected);
        assert_eq!(serde_json::to_value(result).unwrap()["schema_version"], 1);
    }
}

#[cfg(unix)]
#[test]
fn gate_rejects_verification_evidence_when_local_executable_changes() {
    use std::os::unix::fs::PermissionsExt;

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
    git(&["config", "user.email", "vee@example.invalid"]);
    git(&["config", "user.name", "Vee test"]);
    std::fs::write(root.join("source.rs"), "fn original() {}\n").unwrap();
    let executable = root.join("verify.sh");
    std::fs::write(&executable, "#!/bin/sh\ngrep -q reviewed source.rs\n").unwrap();
    let mut permissions = std::fs::metadata(&executable).unwrap().permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&executable, permissions).unwrap();
    git(&["add", "."]);
    git(&["commit", "-qm", "initial"]);
    std::fs::write(root.join("source.rs"), "fn reviewed() {}\n").unwrap();
    let config_path = root.join(".vee.yaml");
    std::fs::write(
            &config_path,
            format!("version: 1\nverification:\n  unit: {{ executable: {}, timeout_seconds: 5, output_limit_bytes: 1024 }}\npolicy:\n  required_reviewers: []\n  required_verifications: [unit]\n  block_severities: []\n", executable.display()),
        )
        .unwrap();
    git(&["add", ".vee.yaml", "source.rs"]);
    git(&["commit", "-qm", "configure verifier and review change"]);
    let config = RepositoryConfig::load(&config_path).unwrap();
    let snapshot =
        capture_change_set(root, vee_git::ChangeScope::Commit { oid: "HEAD".into() }).unwrap();
    // The user's checkout can move on after the immutable commit snapshot
    // was selected. Verification must still see the committed file bytes.
    std::fs::write(root.join("source.rs"), "fn dirty_checkout() {}\n").unwrap();
    let config_digest = effective_review_config_digest(&config, root, &[], &[]).unwrap();
    let mut store = ReviewStore::open(&root.join("reviews.sqlite")).unwrap();
    store
        .save(
            "rev_local_verifier",
            &snapshot.digest,
            &config_digest,
            "complete",
            "{}",
        )
        .unwrap();

    let verification = run_verification(root, &snapshot, "unit", &config, &mut store).unwrap();
    let verification_runs = store.verifications_for_snapshot(&snapshot.digest).unwrap();
    let passing = evaluate_and_persist_gate(
        &mut store,
        GateEvaluation {
            review_id: "rev_local_verifier",
            reviewed_snapshot_id: &snapshot.digest,
            current: &snapshot,
            repository_root: root,
            reviewed_config_digest: &config_digest,
            effective_config_digest: &config_digest,
            config: &config,
            findings: &[],
            policy_findings: None,
            reviewer_outcomes: &[],
            analysis_complete: true,
            verification_runs: &verification_runs,
        },
    )
    .unwrap();
    assert_eq!(passing.status, GateStatus::Pass);
    assert_eq!(passing.verification_run_ids, vec![verification.run_id]);

    std::fs::write(&executable, "#!/bin/sh\nexit 1\n").unwrap();
    let stale_evidence = store.verifications_for_snapshot(&snapshot.digest).unwrap();
    let rejected = evaluate_and_persist_gate(
        &mut store,
        GateEvaluation {
            review_id: "rev_local_verifier",
            reviewed_snapshot_id: &snapshot.digest,
            current: &snapshot,
            repository_root: root,
            reviewed_config_digest: &config_digest,
            effective_config_digest: &config_digest,
            config: &config,
            findings: &[],
            policy_findings: None,
            reviewer_outcomes: &[],
            analysis_complete: true,
            verification_runs: &stale_evidence,
        },
    )
    .unwrap();

    assert_eq!(rejected.status, GateStatus::Incomplete);
    assert!(rejected.verification_run_ids.is_empty());
    assert!(rejected
        .reasons
        .iter()
        .any(|reason| reason.contains("unit")));
}

#[test]
fn reviewer_context_file_content_is_bound_to_effective_config_digest() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    std::fs::write(root.join("reviewer.md"), "Review correctness.\n").unwrap();
    std::fs::write(root.join("support.md"), "Original API contract.\n").unwrap();
    std::fs::write(
            root.join(".vee.yaml"),
            "version: 1\nproviders:\n  p: { kind: cli, executable: unused }\nreviewers:\n  correctness:\n    provider: p\n    instructions_file: reviewer.md\n    context_files: [support.md]\n",
        )
        .unwrap();
    let config = RepositoryConfig::load(&root.join(".vee.yaml")).unwrap();
    let initial = effective_config_digest(&config, root, &[]).unwrap();

    std::fs::write(root.join("support.md"), "Changed API contract.\n").unwrap();

    assert_ne!(
        initial,
        effective_config_digest(&config, root, &[]).unwrap()
    );
}

/// The digest binds what reviewers were sent, not how the configuration is
/// spelled: an unset `review.context` and its explicit default values give
/// one digest, `changed_files: whole` another. So a review, gate decision or
/// carried finding made before the default changed is no longer current
/// after it (#164).
#[test]
fn effective_review_context_is_bound_to_the_config_digest() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let config_path = root.join(".vee.yaml");
    let digest_with = |review: &str| {
        std::fs::write(&config_path, format!("version: 1\n{review}")).unwrap();
        let config = RepositoryConfig::load(&config_path).unwrap();
        effective_config_digest(&config, root, &[]).unwrap()
    };
    let unset = digest_with("");
    let explicit_default = digest_with(
        "review:\n  context:\n    changed_files: diff\n    max_reference_bytes: 65536\n",
    );
    let whole = digest_with("review:\n  context:\n    changed_files: whole\n");
    assert_eq!(unset, explicit_default);
    assert_ne!(unset, whole);
    // How references are sent is part of the request too: the digest
    // replaces `review.context` with its effective values, so it must not
    // drop `references` (#164).
    let explicit_whole_references = digest_with("review:\n  context:\n    references: whole\n");
    let excerpts = digest_with("review:\n  context:\n    references: excerpts\n");
    assert_eq!(unset, explicit_whole_references);
    assert_ne!(unset, excerpts);
}

#[test]
fn analytics_only_provider_pricing_does_not_change_review_config_digest() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let config_path = root.join(".vee.yaml");
    let config = |input_price: u32| {
        format!(
                "version: 1\nproviders:\n  api:\n    kind: openai_compatible\n    egress: local\n    endpoint: http://127.0.0.1:11434/v1/chat/completions\n    model: model-a\n    pricing:\n      model-a:\n        input_usd_per_million: {input_price}\n        output_usd_per_million: 10\n"
            )
    };
    std::fs::write(&config_path, config(2)).unwrap();
    let first = RepositoryConfig::load(&config_path).unwrap();
    let first_digest = effective_config_digest(&first, root, &[]).unwrap();
    std::fs::write(&config_path, config(3)).unwrap();
    let updated = RepositoryConfig::load(&config_path).unwrap();
    assert_eq!(
        first_digest,
        effective_config_digest(&updated, root, &[]).unwrap()
    );
}

#[test]
fn rechecked_gate_requires_successful_required_reviewer_outcome() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = ReviewStore::open(&directory.path().join("reviews.sqlite")).unwrap();
    let current = ChangeSet::from_entries(None, None, "working_tree", vec![]);
    store
        .save(
            "rev_missing_reviewer",
            &current.digest,
            "cfg",
            "incomplete",
            "{}",
        )
        .unwrap();
    let config: RepositoryConfig = serde_yaml::from_str(
        r#"
version: 1
providers: { p: { kind: cli, executable: fake } }
reviewers: { correctness: { provider: p, instructions_file: reviewer.md } }
policy: { required_reviewers: [correctness] }
"#,
    )
    .unwrap();
    std::fs::write(directory.path().join("reviewer.md"), "Review carefully.").unwrap();
    let config_digest = effective_config_digest(&config, directory.path(), &[]).unwrap();
    let decision = evaluate_and_persist_gate(
        &mut store,
        GateEvaluation {
            review_id: "rev_missing_reviewer",
            reviewed_snapshot_id: &current.digest,
            current: &current,
            repository_root: directory.path(),
            reviewed_config_digest: &config_digest,
            effective_config_digest: &config_digest,
            config: &config,
            findings: &[],
            policy_findings: None,
            reviewer_outcomes: &[],
            analysis_complete: true,
            verification_runs: &[],
        },
    )
    .unwrap();
    assert_eq!(decision.status, GateStatus::Incomplete);
    assert!(decision
        .reasons
        .iter()
        .any(|reason| reason.contains("review did not complete")));
    let _ = &mut store;
}

/// A required reviewer completes the gate when it answered, on trimmed
/// context too (ADR 0076), or when an earlier review covered every file it
/// would see (ADR 0022). A reviewer that failed never does.
#[test]
fn a_required_reviewer_completes_the_gate_unless_it_failed() {
    let config: RepositoryConfig = serde_yaml::from_str(
        r#"
version: 1
providers: { p: { kind: cli, executable: fake } }
reviewers: { correctness: { provider: p, instructions_file: reviewer.md } }
policy: { required_reviewers: [correctness] }
"#,
    )
    .unwrap();
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(directory.path().join("reviewer.md"), "Review carefully.").unwrap();
    let store = ReviewStore::open(&directory.path().join("reviews.sqlite")).unwrap();
    let current = ChangeSet::from_entries(None, None, "working_tree", vec![]);
    let config_digest = effective_config_digest(&config, directory.path(), &[]).unwrap();
    for (reviewer_id, status, expected) in [
        ("correctness", "completed", GateStatus::Pass),
        ("correctness", "cached", GateStatus::Pass),
        ("correctness", "carried", GateStatus::Pass),
        ("correctness", "context_limited", GateStatus::Pass),
        ("correctness", "failed", GateStatus::Incomplete),
        ("correctness", "rate_limited", GateStatus::Incomplete),
        ("correctness", "invalid_findings", GateStatus::Incomplete),
        (
            "correctness",
            "context_budget_exceeded",
            GateStatus::Incomplete,
        ),
        ("another", "carried", GateStatus::Incomplete),
    ] {
        let outcomes = [ReviewerOutcome {
            detail: None,
            samples: Vec::new(),
            input_parts: None,
            reviewer_id: reviewer_id.into(),
            provider_id: "p".into(),
            provider_kind: vee_core::ProviderKind::Cli,
            model: None,
            provider_version: None,
            status: status.into(),
            duration_ms: None,
            usage: None,
            session_tools: None,
        }];
        let evaluate = |analysis_complete| {
            evaluate_gate(
                &store,
                GateEvaluation {
                    review_id: "rev",
                    reviewed_snapshot_id: &current.digest,
                    current: &current,
                    repository_root: directory.path(),
                    reviewed_config_digest: &config_digest,
                    effective_config_digest: &config_digest,
                    config: &config,
                    findings: &[],
                    policy_findings: None,
                    reviewer_outcomes: &outcomes,
                    analysis_complete,
                    verification_runs: &[],
                },
            )
            .unwrap()
            .status
        };
        assert_eq!(evaluate(true), expected, "{reviewer_id} {status}");
        assert_eq!(
            evaluate(false),
            GateStatus::Incomplete,
            "{reviewer_id} {status}, analysis incomplete"
        );
    }
}

#[cfg(unix)]
#[test]
fn owner_approval_needs_an_owner_of_every_owned_changed_file() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let git = |args: &[&str]| {
        assert!(Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .status()
            .unwrap()
            .success())
    };
    git(&["init", "-q"]);
    git(&["config", "user.email", "vee@example.invalid"]);
    git(&["config", "user.name", "Vee test"]);
    std::fs::create_dir_all(root.join(".github")).unwrap();
    std::fs::create_dir_all(root.join("src/api")).unwrap();
    std::fs::create_dir_all(root.join("src/core")).unwrap();
    std::fs::create_dir_all(root.join("docs")).unwrap();
    std::fs::write(
        root.join(".github/CODEOWNERS"),
        "/src/api/ @alice\n/src/core/ @acme/core\n/docs/ docs@example.invalid\n",
    )
    .unwrap();
    for path in [
        "src/api/a.rs",
        "src/core/b.rs",
        "README.md",
        "docs/guide.md",
    ] {
        std::fs::write(root.join(path), "one\n").unwrap();
    }
    git(&["add", "."]);
    git(&["commit", "-qm", "base"]);
    for path in ["src/api/a.rs", "src/core/b.rs", "README.md"] {
        std::fs::write(root.join(path), "two\n").unwrap();
    }
    git(&["commit", "-qam", "change code"]);
    let change =
        capture_change_set(root, vee_git::ChangeScope::Commit { oid: "HEAD".into() }).unwrap();
    let members = |team: &str, login: &str| team == "acme/core" && login == "bob";
    let stage = |approvers: &[&str]| {
        let approvers: Vec<String> = approvers.iter().map(|login| (*login).to_owned()).collect();
        crate::approval::owner_approvals_stage(root, &change, &approvers, &members)
    };

    let none = stage(&[]);
    assert!(!none.passed);
    assert!(
        none.detail.contains("src/api/a.rs (@alice)"),
        "{}",
        none.detail
    );
    assert!(
        none.detail.contains("src/core/b.rs (@acme/core)"),
        "{}",
        none.detail
    );
    assert!(
        !none.detail.contains("README.md"),
        "unowned files need nobody"
    );
    let one = stage(&["ALICE"]);
    assert!(
        !one.passed && !one.detail.contains("a.rs"),
        "{}",
        one.detail
    );
    assert!(stage(&["alice", "bob"]).passed);
    assert!(
        !stage(&["alice", "carol"]).passed,
        "carol is not in the team"
    );

    // An email owner cannot be matched to an approval.
    std::fs::write(root.join("docs/guide.md"), "two\n").unwrap();
    git(&["commit", "-qam", "change docs"]);
    let docs =
        capture_change_set(root, vee_git::ChangeScope::Commit { oid: "HEAD".into() }).unwrap();
    let docs_stage = crate::approval::owner_approvals_stage(
        root,
        &docs,
        &["alice".to_owned(), "bob".to_owned()],
        &members,
    );
    assert!(!docs_stage.passed, "{}", docs_stage.detail);
}

#[test]
fn approval_seats_need_enough_approvers_for_every_matched_path() {
    let file = |path: &str| vee_core::SnapshotFile {
        path: path.into(),
        mode: 0o100644,
        content_digest: "sha256:x".into(),
        status: "modified".into(),
    };
    let change = |paths: &[&str]| vee_core::ChangeSet {
        schema_version: 1,
        base_oid: Some("b".into()),
        head_oid: Some("h".into()),
        scope: "commit".into(),
        files: paths.iter().map(|path| file(path)).collect(),
        warnings: vec![],
        digest: "sha256:c".into(),
    };
    let seats = vec![
        vee_core::ApprovalSeat {
            paths: vec!["src/payments/**".into()],
            approvals: 2,
            from: vec!["@acme/payments".into(), "@dana".into()],
        },
        vee_core::ApprovalSeat {
            paths: vec!["**".into()],
            approvals: 1,
            from: vec![],
        },
    ];
    let members = |team: &str, login: &str| team == "acme/payments" && login == "bob";
    let stage = |paths: &[&str], approvers: &[&str]| {
        let approvers: Vec<String> = approvers.iter().map(|login| (*login).to_owned()).collect();
        crate::approval::approval_seats_stage(&change(paths), &seats, &approvers, &members)
    };

    let none = stage(&["src/payments/charge.rs", "README.md"], &[]);
    assert_eq!(none.id, crate::approval::APPROVAL_SEATS_STAGE);
    assert!(!none.passed);
    assert!(
        none.detail
            .contains("src/payments/** needs 2 approvals from @acme/payments, @dana; has 0"),
        "{}",
        none.detail
    );
    assert!(
        none.detail.contains("** needs 1 approval; has 0"),
        "{}",
        none.detail
    );
    // Carol counts for anything, but not for the payments seats.
    let carol = stage(&["src/payments/charge.rs"], &["carol"]);
    assert!(!carol.passed, "{}", carol.detail);
    assert!(carol.detail.contains("has 0"), "{}", carol.detail);
    assert!(!stage(&["src/payments/charge.rs"], &["bob"]).passed);
    assert!(stage(&["src/payments/charge.rs"], &["bob", "DANA"]).passed);
    // Only the rules a changed file matches apply.
    let docs = stage(&["README.md"], &["carol"]);
    assert!(docs.passed, "{}", docs.detail);
    let unmatched =
        crate::approval::approval_seats_stage(&change(&["README.md"]), &seats[..1], &[], &members);
    assert!(unmatched.passed, "{}", unmatched.detail);
}

#[test]
fn standing_approvers_are_people_whose_latest_review_approves_the_head() {
    let review =
        |author: &str, bot: bool, state: &str, commit: &str| vee_hosting::PullRequestReview {
            author: author.into(),
            author_is_bot: bot,
            state: state.into(),
            commit_id: commit.into(),
            submitted_at: None,
        };
    let reviews = [
        review("alice", false, "APPROVED", "head"),
        review("bob", false, "APPROVED", "head"),
        review("bob", false, "CHANGES_REQUESTED", "head"),
        review("carol", false, "APPROVED", "old"),
        review("dave", false, "APPROVED", "head"),
        review("dave", false, "COMMENTED", "head"),
        review("renovate", true, "APPROVED", "head"),
        review("vee-bot", false, "APPROVED", "head"),
    ];
    assert_eq!(
        crate::approval::standing_approvers(&reviews, "head", "vee-bot"),
        ["alice", "dave"]
    );
}

#[test]
fn a_blocking_finding_merged_as_a_restatement_maps_to_its_representative() {
    let finding = |id: &str, fingerprint: &str| vee_core::Finding {
        rating: None,
        known: None,
        cited_lines: Vec::new(),
        id: id.into(),
        fingerprint: fingerprint.into(),
        category: "logic".into(),
        severity: vee_core::Severity::High,
        confidence: Some(80),
        rationale: "retry loop never stops".into(),
        path: Some("src/lib.rs".into()),
        line: Some(10),
        provenance: "model_inference".into(),
        reviewer_ids: vec!["correctness".into()],
        evidence_ids: Vec::new(),
        rule_attributions: Vec::new(),
        sample_agreement: None,
        advisory: false,
        suggestion: None,
        sources: Vec::new(),
        restated_fingerprints: Vec::new(),
    };
    let policy = vec![finding("find_a", "fp-a"), finding("find_b", "fp-b")];
    let mut representative = finding("find_a", "fp-a");
    representative.restated_fingerprints = vec!["fp-b".into()];
    assert_eq!(
        visible_blocking_findings(&["find_b".into()], &policy, &[representative]),
        vec!["find_a".to_string()]
    );
}
