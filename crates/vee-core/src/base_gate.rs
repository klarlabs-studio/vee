//! The gate's settings come from the base branch (ADR 0088). What the change
//! itself sets applies at once only where it is stricter.

use super::*;

impl RepositoryConfig {
    /// Hold the gate's settings to `base`'s, keeping what `self` adds or makes
    /// stricter. Returns the settings the change set differently, as paths.
    pub(crate) fn hold_gate_to(&mut self, base: &Self) -> Vec<String> {
        let differ = self.gate_differences(base);
        // Every field, without `..`: a new one does not compile until
        // somebody decides whose value a change is judged by.
        let Self {
            version: _, // Only 1 loads.
            offline: base_offline,
            review: base_review,
            test_generation: _, // Only the size of proposed tests.
            providers: _,       // take_guarded_from
            reviewers: base_reviewers,
            verification: _, // take_guarded_from
            policy: base_policy,
            policy_profiles: base_profiles,
            hosting: base_hosting,
            work_items: _,    // take_guarded_from
            documentation: _, // take_guarded_from
            rule_mining: _,   // Only `vee rules mine`, never a review.
            mcp_servers: _,   // take_guarded_from
            mode: base_mode,
            ci_may_lower_mode: _, // take_guarded_from
            modes: base_modes,
            self_review: base_self_review,
            approval: base_approval,
            review_signers: _, // Read from the base commit (shared_review).
            steward: base_steward,
            active_policy_profile: _, // Not from a file: the command line.
            active_review_effort: _,  // Not from a file.
            machine_effort_auto: _,   // Not from a file: the operator.
            effort_routing: _,        // Not from a file.
            pack_policies: _,         // Filled from `packs`.
            packs: base_packs,
            pack_rules: _,   // Filled from `packs`.
            loaded_packs: _, // Filled from `packs`.
            written: base_written,
            unprofiled: _, // Not from a file: a profile was selected.
            trust: _,      // Not from a file.
        } = base;
        let ReviewConfig {
            include: base_include,
            exclude: base_exclude,
            max_concurrency: _, // How many run at once, not what they see.
            max_context_files,
            max_context_file_bytes,
            max_context_bytes,
            exploration: _, // take_guarded_from
            max_standards_bytes,
            standards,
            finding_grouping,
            sample_same_wording: _,   // take_guarded_from
            decision_same_wording: _, // take_guarded_from
            context,
        } = base_review;
        let main = stricter_policy(&self.policy, base_policy);
        let mut profiles = std::collections::BTreeMap::new();
        for (name, profile) in &self.policy_profiles {
            let held = base_profiles.get(name).unwrap_or(&main);
            profiles.insert(name.clone(), stricter_policy(profile, held));
        }
        for (name, profile) in base_profiles {
            profiles
                .entry(name.clone())
                .or_insert_with(|| profile.clone());
        }
        self.policy = main;
        self.policy_profiles = profiles;

        let review = &mut self.review;
        (review.include, review.exclude) = wider(
            (&review.include, &review.exclude),
            (base_include, base_exclude),
        );
        review.max_context_files = review.max_context_files.max(*max_context_files);
        review.max_context_file_bytes = review.max_context_file_bytes.max(*max_context_file_bytes);
        review.max_context_bytes = review.max_context_bytes.max(*max_context_bytes);
        review.max_standards_bytes = *max_standards_bytes;
        review.standards = standards.clone();
        review.finding_grouping = *finding_grouping;
        review.context = *context;

        for (id, reviewer) in base_reviewers {
            // The base's whole definition, then what a change may tighten.
            let ReviewerConfig {
                provider: _,          // The base's; its settings are guarded.
                instructions_file: _, // The base's, and its text (hold_files).
                context_files: _,     // The checkout's: they describe its code.
                enabled: _,           // Either side turns it on.
                include: _,           // Both sides' files.
                exclude: _,
                policy: _,   // Merged below.
                strategy: _, // The base's, like the rest from here.
                advisory: _, // Only if both say so.
                web_search: _,
                mcp_servers: _,
                effort: _,
                samples: _,
                sample_quorum: _,
                sample_grouping: _,
                min_effort: _,
                skipped_below_min_effort: _,
            } = reviewer;
            let ReviewerPolicyConfig {
                block_severities: _,
                minimum_confidence: _,
                base_minimum_confidence: _, // Never from a file.
            } = reviewer.policy;
            let mut held = reviewer.clone();
            // None for a reviewer the change no longer names.
            held.context_files = self
                .reviewers
                .get(id)
                .map_or_else(Vec::new, |changed| changed.context_files.clone());
            if let Some(changed) = self.reviewers.get(id) {
                held.enabled |= changed.enabled;
                held.advisory &= changed.advisory;
                (held.include, held.exclude) = wider(
                    (&changed.include, &changed.exclude),
                    (&reviewer.include, &reviewer.exclude),
                );
                held.policy.block_severities = union(
                    &changed.policy.block_severities,
                    &reviewer.policy.block_severities,
                );
                // Resolved only once the policy is chosen: see `threshold`.
                held.policy.minimum_confidence = changed.policy.minimum_confidence;
                held.policy.base_minimum_confidence = Some(reviewer.policy.minimum_confidence);
            }
            self.reviewers.insert(id.clone(), held);
        }

        self.approval = stricter_approval(&self.approval, base_approval);
        self.written
            .blocks
            .extend(base_written.blocks.iter().cloned());
        for (name, blocks) in &base_written.profiles {
            let held = self.written.profiles.entry(name.clone()).or_default();
            held.extend(blocks.iter().cloned());
        }
        // The policy above already holds what both sides' modes stand for.
        self.mode = self.mode.max(*base_mode);
        self.modes = union(&self.modes, base_modes);
        self.self_review |= *base_self_review;
        // Offline keeps source on the machine: either side turns it on.
        self.offline |= *base_offline;
        let HostingConfig {
            provider,
            host: _,               // take_guarded_from
            api_base: _,           // take_guarded_from
            token_env: _,          // take_guarded_from
            webhook_secret_env: _, // take_guarded_from
            actor_login,
            username,
            min_thread_confidence: _, // Read from the base commit (held_back).
            narrow_claim_after_rounds: _, // Read from the base commit (held_back).
        } = base_hosting;
        // Whose comments count as Vee's own.
        self.hosting.provider = provider.clone();
        self.hosting.actor_login = actor_login.clone();
        self.hosting.username = username.clone();
        let StewardConfig {
            max_fixes: base_max_fixes,
            agents,
        } = base_steward;
        self.steward.agents &= *agents;
        if self.steward.max_fixes.is_some() || base_max_fixes.is_some() {
            let base_max = base_steward.max_fixes();
            self.steward.max_fixes = Some(self.steward.max_fixes().min(base_max));
        }
        // A pack the base pins stays; a new pin of the same pack is the
        // change's, since only its files are in the checkout.
        for pack in base_packs {
            if !self.packs.iter().any(|one| one.path == pack.path) {
                self.packs.push(pack.clone());
            }
        }
        differ
    }

    fn gate_differences(&self, base: &Self) -> Vec<String> {
        let mut out = Vec::new();
        let mut differ = |prefix: &str, ours: serde_json::Value, theirs: serde_json::Value| {
            differing_paths(prefix, &ours, &theirs, &mut out);
        };
        differ("mode", json_of(&self.mode), json_of(&base.mode));
        differ("modes", json_of(&self.modes), json_of(&base.modes));
        differ("offline", json_of(&self.offline), json_of(&base.offline));
        let hosting = |config: &Self| {
            serde_json::json!({
                "provider": config.hosting.provider,
                "actor_login": config.hosting.actor_login,
                "username": config.hosting.username,
            })
        };
        differ("hosting", hosting(self), hosting(base));
        differ("steward", json_of(&self.steward), json_of(&base.steward));
        differ("policy", json_of(&self.policy), json_of(&base.policy));
        differ(
            "policy_profiles",
            json_of(&self.policy_profiles),
            json_of(&base.policy_profiles),
        );
        let review = |config: &Self| {
            let review = &config.review;
            serde_json::json!({
                "include": review.include,
                "exclude": review.exclude,
                "max_context_files": review.max_context_files,
                "max_context_file_bytes": review.max_context_file_bytes,
                "max_context_bytes": review.max_context_bytes,
                "max_standards_bytes": review.max_standards_bytes,
                "standards": review.standards,
                "finding_grouping": review.finding_grouping,
                "context": review.context,
            })
        };
        differ("review", review(self), review(base));
        for (id, reviewer) in &base.reviewers {
            let ours = self.reviewers.get(id);
            // The list of files that describe the code is the checkout's.
            let mut theirs = reviewer.clone();
            if let Some(ours) = ours {
                theirs.context_files = ours.context_files.clone();
            }
            differ(&format!("reviewers.{id}"), json_of(&ours), json_of(&theirs));
        }
        differ("approval", json_of(&self.approval), json_of(&base.approval));
        differ(
            "self_review",
            json_of(&self.self_review),
            json_of(&base.self_review),
        );
        differ("packs", json_of(&self.packs), json_of(&base.packs));
        out
    }
}

/// `ours`, and what `theirs` has besides, in that order.
fn union<T: Clone + PartialEq>(ours: &[T], theirs: &[T]) -> Vec<T> {
    let mut all = ours.to_vec();
    for one in theirs {
        if !all.contains(one) {
            all.push(one.clone());
        }
    }
    all
}

/// The include and exclude globs that select what either pair selects, or
/// more. No include selects everything; a file is left out only where both
/// leave it out.
fn wider(
    ours: (&[String], &[String]),
    theirs: (&[String], &[String]),
) -> (Vec<String>, Vec<String>) {
    let include = if ours.0.is_empty() || theirs.0.is_empty() {
        Vec::new()
    } else {
        union(ours.0, theirs.0)
    };
    let exclude = ours
        .1
        .iter()
        .filter(|glob| theirs.1.contains(glob))
        .cloned()
        .collect();
    (include, exclude)
}

fn stricter_policy(ours: &PolicyConfig, theirs: &PolicyConfig) -> PolicyConfig {
    let block = |a: &str, b: &str| {
        if a == "block" || b == "block" {
            "block".to_owned()
        } else {
            a.to_owned()
        }
    };
    // Every field of the other side, without `..`.
    let PolicyConfig {
        required_reviewers,
        required_verifications,
        block_severities,
        minimum_confidence,
        on_incomplete,
        on_unreviewed,
        acceptance,
        severity_floors,
        automatic_approval,
    } = theirs;
    let AcceptancePolicyConfig {
        require_passing_verification,
        required_verification_profiles,
    } = acceptance;
    let mut floors = ours.severity_floors.clone();
    for floor in severity_floors {
        if !floors.contains(floor) {
            floors.push(floor.clone());
        }
    }
    let automatic = [ours.automatic_approval, *automatic_approval];
    PolicyConfig {
        required_reviewers: union(&ours.required_reviewers, required_reviewers),
        required_verifications: union(&ours.required_verifications, required_verifications),
        block_severities: union(&ours.block_severities, block_severities),
        minimum_confidence: ours.minimum_confidence.min(*minimum_confidence),
        on_incomplete: block(&ours.on_incomplete, on_incomplete),
        on_unreviewed: block(&ours.on_unreviewed, on_unreviewed),
        acceptance: AcceptancePolicyConfig {
            require_passing_verification: ours.acceptance.require_passing_verification
                || *require_passing_verification,
            required_verification_profiles: union(
                &ours.acceptance.required_verification_profiles,
                required_verification_profiles,
            ),
        },
        severity_floors: floors,
        automatic_approval: if automatic.contains(&Some(false)) {
            Some(false)
        } else {
            *automatic_approval
        },
    }
}

fn stricter_approval(ours: &ApprovalConfig, theirs: &ApprovalConfig) -> ApprovalConfig {
    // Every field of the base's side, without `..`.
    let ApprovalConfig {
        never_paths: _,
        never_authors: _,
        max_risk: _,
        never_owners: _,
        require_owner_approval: _,
        seats: _,
        require_self_review: _,
        conditions: base_conditions,
        condition_reviewer: _,
        max_per_day: _,
        mode: _,
    } = theirs;
    let mut conditions = base_conditions.clone();
    for condition in &ours.conditions {
        if !conditions.iter().any(|one| one.id == condition.id) {
            conditions.push(condition.clone());
        }
    }
    // Of two spellings, the one that lets less be approved; the base's else.
    let either = |ours: &Option<String>, theirs: &Option<String>, loose: &str, strict: &str| {
        if ours == theirs || (ours.as_deref() == Some(loose)) {
            theirs.clone()
        } else if theirs.as_deref() == Some(loose) {
            ours.clone()
        } else {
            Some(strict.to_owned())
        }
    };
    ApprovalConfig {
        never_paths: union(&ours.never_paths, &theirs.never_paths),
        never_authors: union(&ours.never_authors, &theirs.never_authors),
        max_risk: either(&ours.max_risk, &theirs.max_risk, "elevated", "low"),
        never_owners: union(&ours.never_owners, &theirs.never_owners),
        require_owner_approval: ours.require_owner_approval || theirs.require_owner_approval,
        seats: union(&ours.seats, &theirs.seats),
        require_self_review: ours.require_self_review || theirs.require_self_review,
        conditions,
        condition_reviewer: theirs.condition_reviewer.clone(),
        max_per_day: match (ours.max_per_day, theirs.max_per_day) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        },
        mode: either(&ours.mode, &theirs.mode, "enforce", "observe"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `.vee.yaml` with `rest`, loaded with `base` as the trusted source.
    fn held(base: &str, rest: &str) -> RepositoryConfig {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(".vee.yaml");
        std::fs::write(&path, format!("version: 1\n{rest}")).unwrap();
        let base = format!("version: 1\n{base}");
        RepositoryConfig::load_with_trust(
            &path,
            directory.path(),
            None,
            false,
            Some(TrustedSource {
                source: "refs/heads/main at 1234567",
                yaml: Some(&base),
                missing: None,
                packs: &[],
            }),
        )
        .unwrap()
    }

    #[test]
    fn the_guards_on_approval_stay() {
        let base = "self_review: true\napproval:\n  never_paths: [\"auth/**\"]\n  require_owner_approval: true\n  require_self_review: true\n  max_per_day: 2\n  mode: observe\n";
        let config = held(base, "approval:\n  mode: enforce\n  max_risk: elevated\n");
        assert_eq!(config.approval.never_paths, ["auth/**"]);
        assert!(config.approval.require_owner_approval);
        assert!(config.approval.require_self_review);
        assert!(config.self_review);
        assert_eq!(config.approval.max_per_day, Some(2));
        assert_eq!(config.approval.mode.as_deref(), Some("observe"));
        // Unset means `low`, the stricter of the two.
        assert_eq!(config.approval.max_risk, None);
        assert!(config.trust.gate.contains(&"approval.mode".to_owned()));
    }

    #[test]
    fn a_change_can_make_the_guards_and_limits_stricter() {
        let base = "review:\n  max_context_bytes: 1000\n  include: [\"src/**\"]\napproval:\n  max_risk: elevated\n";
        let config = held(
            base,
            "review:\n  max_context_bytes: 500\n  include: [\"src/**\", \"lib/**\"]\napproval:\n  never_paths: [\"db/**\"]\n",
        );
        assert_eq!(config.review.max_context_bytes, 1000);
        assert_eq!(config.review.include, ["src/**", "lib/**"]);
        assert_eq!(config.approval.never_paths, ["db/**"]);
        // Unset means `low`, the stricter of the two.
        assert_eq!(config.approval.max_risk, None);
    }

    #[test]
    fn the_same_settings_are_left_as_written() {
        let same = "policy:\n  block_severities: [medium, critical]\n  on_unreviewed: allow\nreview:\n  exclude: [\"b/**\", \"a/**\"]\napproval:\n  mode: enforce\n";
        let config = held(same, same);
        assert_eq!(config.trust.gate, Vec::<String>::new());
        assert_eq!(config.policy.block_severities, ["medium", "critical"]);
        assert_eq!(config.policy.on_unreviewed, "allow");
        assert_eq!(config.review.exclude, ["b/**", "a/**"]);
        assert_eq!(config.approval.mode.as_deref(), Some("enforce"));
    }

    #[test]
    fn who_vee_is_and_what_agents_may_do_come_from_the_base() {
        let config = held(
            "hosting:\n  actor_login: vee-bot\nsteward:\n  max_fixes: 2\n",
            "hosting:\n  actor_login: someone\n  username: someone\nsteward:\n  agents: true\n  max_fixes: 9\n",
        );
        assert_eq!(config.hosting.actor_login.as_deref(), Some("vee-bot"));
        assert_eq!(config.hosting.username, None);
        assert!(!config.steward.agents);
        assert_eq!(config.steward.max_fixes, Some(2));
        assert!(config.trust.gate.contains(&"steward.agents".to_owned()));
    }

    /// Held by the older rule for settings that start programs.
    #[test]
    fn a_provider_keeps_the_bases_model_and_limits() {
        let provider = |model: &str, tokens: u32| {
            format!("providers:\n  p:\n    kind: claude_cli\n    executable: p\n    model: {model}\n    max_input_tokens: {tokens}\n")
        };
        let config = held(&provider("strong", 100_000), &provider("weak", 1024));
        assert_eq!(config.providers["p"].model.as_deref(), Some("strong"));
        assert_eq!(config.providers["p"].max_input_tokens, Some(100_000));
        assert!(config
            .trust
            .untrusted
            .contains(&"providers.p.model".to_owned()));
    }
}
