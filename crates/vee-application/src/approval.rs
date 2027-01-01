//! Approval eligibility: whether a reviewed change may be approved without a
//! human, decided by layered, deterministic guards.
//!
//! Automated approval in production is layered with the cheapest
//! deterministic checks first, and any failing or missing stage keeps a human
//! in the loop. An approval is bound to the exact snapshot and withdrawn when
//! the change moves (`docs/research/review-literature.md`, section 5). Every
//! stage is evaluated and reported, so a reader sees all the reasons at once.

use super::*;

/// Version of the approval eligibility document (`approval-eligibility-v1`).
pub const APPROVAL_SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApprovalStage {
    /// `snapshot`, `paths`, `authors`, `risk`, or `gate`, in evaluation order.
    pub id: String,
    pub passed: bool,
    pub detail: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApprovalEligibility {
    pub schema_version: u32,
    pub review_id: String,
    pub snapshot_id: String,
    /// True only when every stage passed.
    pub eligible: bool,
    pub stages: Vec<ApprovalStage>,
}

fn stage(id: &str, passed: bool, detail: impl Into<String>) -> ApprovalStage {
    ApprovalStage {
        id: id.into(),
        passed,
        detail: detail.into(),
    }
}

/// Evaluate approval for a saved review. `current` says whether the checkout
/// still matches the reviewed snapshot; `risk` is its change risk when it does.
pub fn evaluate_approval(
    root: &Path,
    guards: &vee_core::ApprovalConfig,
    policy: &vee_core::PolicyConfig,
    mode: Option<vee_core::Mode>,
    review: &ReviewResult,
    current: bool,
    risk: Option<&ChangeRisk>,
) -> ApprovalEligibility {
    let mut stages = Vec::new();
    stages.push(if current {
        stage(
            "snapshot",
            true,
            "The checkout matches the reviewed snapshot.",
        )
    } else {
        stage(
            "snapshot",
            false,
            "The change moved after the review; approval is withdrawn until it is reviewed again.",
        )
    });

    let protected: Vec<String> = review
        .change_set
        .files
        .iter()
        .filter_map(|file| {
            guards
                .never_paths
                .iter()
                .find(|pattern| crate::review::glob_matches(pattern, &file.path))
                .map(|pattern| format!("{} (matches {pattern})", file.path))
        })
        .collect();
    stages.push(if protected.is_empty() {
        stage(
            "paths",
            true,
            if guards.never_paths.is_empty() {
                "No protected paths are configured."
            } else {
                "No changed path is protected."
            },
        )
    } else {
        stage(
            "paths",
            false,
            format!("Protected paths changed: {}.", protected.join(", ")),
        )
    });

    stages.push(authors_stage(root, guards, &review.change_set));
    stages.push(owners_stage(root, guards, &review.change_set));
    stages.extend(owner_approvals_pending(guards));
    stages.extend(approval_seats_pending(guards));
    stages.extend(guards.require_self_review.then(|| {
        stage(
            SELF_REVIEW_STAGE,
            false,
            "approval.require_self_review is set; the author's confirmation is read from the pull request by `vee ci run`.",
        )
    }));
    stages.push(if policy.allows_automatic_approval() {
        stage("policy", true, "The policy allows approval without a person.")
    } else {
        stage(
            "policy",
            false,
            match review.policy_profile.as_deref() {
                Some(profile) => format!(
                    "Policy profile {profile} sets automatic_approval: false; a person must approve."
                ),
                None => "The policy sets automatic_approval: false; a person must approve.".to_owned(),
            },
        )
    });

    stages.extend(mode.map(|mode| mode_stage(mode, policy, review)));
    stages.extend(
        review
            .gate
            .reasons
            .iter()
            .find(|reason| reason.starts_with(vee_core::LOWERED))
            .map(|reason| {
                stage(
                    "mode_run",
                    false,
                    format!("{reason}; a person must approve."),
                )
            }),
    );

    let allowed = guards.max_risk();
    stages.push(match risk {
        None => stage(
            "risk",
            false,
            "Change risk is unavailable, so eligibility cannot be shown.",
        ),
        Some(risk) => {
            let limit = if allowed == "elevated" {
                RiskTier::Elevated
            } else {
                RiskTier::Low
            };
            let flagged: Vec<&str> = risk
                .factors
                .iter()
                .filter(|factor| factor.flagged)
                .map(|factor| factor.label.as_str())
                .collect();
            let detail = if flagged.is_empty() {
                format!("Risk is {} (allowed up to {allowed}).", risk.tier.as_str())
            } else {
                format!(
                    "Risk is {} (allowed up to {allowed}); flagged: {}.",
                    risk.tier.as_str(),
                    flagged.join(", ")
                )
            };
            stage("risk", risk.tier <= limit, detail)
        }
    });

    let gate = &review.gate;
    stages.push(match gate.status {
        vee_core::GateStatus::Pass => stage("gate", true, "The gate passed."),
        vee_core::GateStatus::Block => stage(
            "gate",
            false,
            format!("The gate blocked: {}", gate.reasons.join("; ")),
        ),
        vee_core::GateStatus::Incomplete => stage(
            "gate",
            false,
            format!("The gate is incomplete: {}", gate.reasons.join("; ")),
        ),
    });

    // The gate judges only what reviewers saw. Without a person, that has to
    // be the whole change (#228).
    stages.push(match crate::review_scope::NotReviewed::of(review) {
        None if !crate::review_scope::coverage_is_recorded(review) => stage(
            "coverage",
            false,
            "The review does not say which files its reviewers got; review the change again.",
        ),
        None => stage("coverage", true, "Every changed file was reviewed."),
        Some(files) => stage("coverage", false, format!("{}.", files.line())),
    });

    ApprovalEligibility {
        schema_version: APPROVAL_SCHEMA_VERSION,
        review_id: review.review_id.clone(),
        snapshot_id: review.snapshot_id.clone(),
        eligible: stages.iter().all(|stage| stage.passed),
        stages,
    }
}

/// A pass only a mode below `regular` gives is left to a person (ADR 0089).
fn mode_stage(
    mode: vee_core::Mode,
    policy: &vee_core::PolicyConfig,
    review: &ReviewResult,
) -> ApprovalStage {
    if mode >= vee_core::Mode::Regular {
        return stage("mode", true, "The mode is at least regular.");
    }
    let regular = vee_core::Policy {
        block_severities: vec![vee_core::Severity::Critical, vee_core::Severity::High],
        severity_floors: policy.severity_floors.clone(),
        minimum_confidence: policy.minimum_confidence.min(80),
        required_review_complete: false,
        required_verifications: Vec::new(),
        analyzer_block_levels: Default::default(),
        strictness: Default::default(),
    };
    let threshold = regular.minimum_confidence;
    let passed_over = review
        .policy_findings
        .as_ref()
        .unwrap_or(&review.findings)
        .iter()
        .filter(|finding| {
            !finding.advisory
                && finding.meets_sample_quorum()
                && finding.unsupported_citation().is_none()
                && finding.confidence.unwrap_or(0) >= threshold
                && regular.blocks_at(&regular.block_severities, finding)
        })
        .count();
    if passed_over == 0 {
        stage(
            "mode",
            true,
            "regular would have stopped on nothing either.",
        )
    } else {
        stage(
            "mode",
            false,
            format!("The mode does not stop on {passed_over} finding(s) that regular would; a person must approve."),
        )
    }
}

/// Author guards apply to the commits in the change. Only the matching
/// pattern is reported, never the author's name or email.
/// Changed files owned, per `CODEOWNERS` on the base, by an owner whose
/// changes always need a human. The base's file, not the change's, so a
/// change cannot edit its own guard away.
fn owners_stage(
    root: &Path,
    guards: &vee_core::ApprovalConfig,
    change_set: &ChangeSet,
) -> ApprovalStage {
    if guards.never_owners.is_empty() {
        return stage("owners", true, "No owner guards are configured.");
    }
    let codeowners = match base_codeowners(root, change_set) {
        Ok(codeowners) => codeowners,
        Err(error) => return stage("owners", false, error),
    };
    let Some(codeowners) = codeowners else {
        return stage(
            "owners",
            true,
            "The base has no CODEOWNERS, so no changed file has a guarded owner.",
        );
    };
    let mut guarded = Vec::new();
    for file in &change_set.files {
        let owners = match crate::ownership::owners_in(&codeowners, &file.path) {
            Ok(owners) => owners,
            Err(error) => {
                return stage(
                    "owners",
                    false,
                    format!("CODEOWNERS on the base could not be read: {error}"),
                )
            }
        };
        if let Some(owner) = owners.iter().find(|owner| {
            guards
                .never_owners
                .iter()
                .any(|guard| guard.eq_ignore_ascii_case(owner))
        }) {
            guarded.push(format!("{} ({owner})", file.path));
        }
    }
    if guarded.is_empty() {
        stage(
            "owners",
            true,
            "No changed file is owned by a guarded owner.",
        )
    } else {
        stage(
            "owners",
            false,
            format!(
                "Changed files with a guarded owner: {}.",
                guarded.join(", ")
            ),
        )
    }
}

/// `CODEOWNERS` as it is on the change's base, or `None` when the base has
/// none. The base's file, so a change cannot edit its own owners away.
fn base_codeowners(root: &Path, change_set: &ChangeSet) -> Result<Option<String>, String> {
    let Some(base) = change_set.base_oid.as_deref() else {
        return Err("The change has no base, so CODEOWNERS cannot be read.".into());
    };
    for path in [".github/CODEOWNERS", "CODEOWNERS", "docs/CODEOWNERS"] {
        match vee_git::read_tree_file(root, base, Path::new(path)) {
            Ok(Some(bytes)) => {
                return String::from_utf8(bytes)
                    .map(Some)
                    .map_err(|_| format!("{path} on the base is not UTF-8."));
            }
            Ok(None) => {}
            Err(error) => return Err(format!("CODEOWNERS on the base could not be read: {error}")),
        }
    }
    Ok(None)
}

pub const OWNER_APPROVALS_STAGE: &str = "owner_approvals";

/// People whose latest approving or blocking review, oldest first in
/// `reviews`, approves `head_oid`. Bots and Vee's own account do not count.
pub fn standing_approvers(
    reviews: &[vee_hosting::PullRequestReview],
    head_oid: &str,
    actor_login: &str,
) -> Vec<String> {
    let mut latest: std::collections::BTreeMap<String, &vee_hosting::PullRequestReview> =
        std::collections::BTreeMap::new();
    for review in reviews {
        if review.author_is_bot
            || review.author.eq_ignore_ascii_case(actor_login)
            || !matches!(
                review.state.as_str(),
                "APPROVED" | "CHANGES_REQUESTED" | "DISMISSED"
            )
        {
            continue;
        }
        latest.insert(review.author.to_ascii_lowercase(), review);
    }
    latest
        .into_values()
        .filter(|review| review.state == "APPROVED" && review.commit_id == head_oid)
        .map(|review| review.author.clone())
        .collect()
}

/// Until the host says who approved, owner approval cannot pass; `vee ci
/// run` replaces this stage with [`owner_approvals_stage`].
fn owner_approvals_pending(guards: &vee_core::ApprovalConfig) -> Option<ApprovalStage> {
    guards.require_owner_approval.then(|| {
        stage(
            OWNER_APPROVALS_STAGE,
            false,
            "approval.require_owner_approval is set; owners' approvals are read from the pull request by `vee ci run`.",
        )
    })
}

/// Whether, for every changed file `CODEOWNERS` on the base assigns, one of
/// its owners is among `approvers`: people whose approval of the current
/// head stands. `@user` owners match a login, `@org/team` owners match a
/// member as `is_member` reports, and email owners cannot be matched.
pub fn owner_approvals_stage(
    root: &Path,
    change_set: &ChangeSet,
    approvers: &[String],
    is_member: &dyn Fn(&str, &str) -> bool,
) -> ApprovalStage {
    let codeowners = match base_codeowners(root, change_set) {
        Ok(Some(codeowners)) => codeowners,
        Ok(None) => {
            return stage(
                OWNER_APPROVALS_STAGE,
                false,
                "approval.require_owner_approval is set, but the base has no CODEOWNERS.",
            )
        }
        Err(error) => return stage(OWNER_APPROVALS_STAGE, false, error),
    };
    let approved_by = |owner: &str| {
        let Some(name) = owner.strip_prefix('@') else {
            return false;
        };
        match name.split_once('/') {
            Some(_) => approvers.iter().any(|login| is_member(name, login)),
            None => approvers
                .iter()
                .any(|login| login.eq_ignore_ascii_case(name)),
        }
    };
    let mut waiting = Vec::new();
    let mut owned = 0;
    for file in &change_set.files {
        let owners = match crate::ownership::owners_in(&codeowners, &file.path) {
            Ok(owners) => owners,
            Err(error) => {
                return stage(
                    OWNER_APPROVALS_STAGE,
                    false,
                    format!("CODEOWNERS on the base could not be read: {error}"),
                )
            }
        };
        if owners.is_empty() {
            continue;
        }
        owned += 1;
        if !owners.iter().any(|owner| approved_by(owner)) {
            waiting.push(format!("{} ({})", file.path, owners.join(" ")));
        }
    }
    match (owned, waiting.is_empty()) {
        (0, _) => stage(
            OWNER_APPROVALS_STAGE,
            true,
            "No changed file has an owner in CODEOWNERS.",
        ),
        (_, true) => stage(
            OWNER_APPROVALS_STAGE,
            true,
            "An owner approved every changed file that has one.",
        ),
        (_, false) => stage(
            OWNER_APPROVALS_STAGE,
            false,
            format!(
                "Waiting for an owner's approval of: {}.",
                waiting.join(", ")
            ),
        ),
    }
}

pub const APPROVAL_SEATS_STAGE: &str = "approval_seats";
pub const SELF_REVIEW_STAGE: &str = "self_review";

/// Whether the pull request's author confirmed, for `head_oid`, that they
/// read Vee's findings (ADR 0059).
pub fn self_review_stage(
    confirmation: Option<&crate::incremental::SelfReview>,
    head_oid: &str,
) -> ApprovalStage {
    match confirmation.filter(|confirmation| confirmation.head_oid == head_oid) {
        Some(confirmation) => stage(
            SELF_REVIEW_STAGE,
            true,
            format!(
                "@{} confirmed they read the findings for this head.",
                confirmation.author
            ),
        ),
        None => stage(
            SELF_REVIEW_STAGE,
            false,
            "Waiting for the author to tick the self-review box in Vee's summary for this head.",
        ),
    }
}

/// Until the host says who approved, seats cannot pass; `vee ci run`
/// replaces this stage with [`approval_seats_stage`].
fn approval_seats_pending(guards: &vee_core::ApprovalConfig) -> Option<ApprovalStage> {
    (!guards.seats.is_empty()).then(|| {
        stage(
            APPROVAL_SEATS_STAGE,
            false,
            "approval.seats is set; approvals are read from the pull request by `vee ci run`.",
        )
    })
}

/// Whether, for every seat rule a changed file matches, at least its
/// number of `approvers` count: people whose approval of the current head
/// stands, limited to the rule's `from` when it names any. `@user` matches
/// a login, `@org/team` a member as `is_member` reports (ADR 0058).
pub fn approval_seats_stage(
    change_set: &ChangeSet,
    seats: &[vee_core::ApprovalSeat],
    approvers: &[String],
    is_member: &dyn Fn(&str, &str) -> bool,
) -> ApprovalStage {
    let counts = |seat: &vee_core::ApprovalSeat, login: &str| {
        seat.from.is_empty()
            || seat.from.iter().any(|who| {
                let name = who.trim_start_matches('@');
                match name.split_once('/') {
                    Some(_) => is_member(name, login),
                    None => login.eq_ignore_ascii_case(name),
                }
            })
    };
    let mut waiting = Vec::new();
    let mut applied = 0;
    for seat in seats {
        let matched = change_set.files.iter().any(|file| {
            seat.paths
                .iter()
                .any(|pattern| crate::review::glob_matches(pattern, &file.path))
        });
        if !matched {
            continue;
        }
        applied += 1;
        let mut people: Vec<String> = approvers
            .iter()
            .filter(|login| counts(seat, login))
            .map(|login| login.to_ascii_lowercase())
            .collect();
        people.sort();
        people.dedup();
        if people.len() < seat.approvals as usize {
            let plural = if seat.approvals == 1 { "" } else { "s" };
            let from = if seat.from.is_empty() {
                String::new()
            } else {
                format!(" from {}", seat.from.join(", "))
            };
            waiting.push(format!(
                "{} needs {} approval{plural}{from}; has {}",
                seat.paths.join(", "),
                seat.approvals,
                people.len()
            ));
        }
    }
    match (applied, waiting.is_empty()) {
        (0, _) => stage(
            APPROVAL_SEATS_STAGE,
            true,
            "No approval seat applies to the changed files.",
        ),
        (_, true) => stage(
            APPROVAL_SEATS_STAGE,
            true,
            "Every approval seat for the changed files is filled.",
        ),
        (_, false) => stage(
            APPROVAL_SEATS_STAGE,
            false,
            format!("Waiting for approvals: {}.", waiting.join("; ")),
        ),
    }
}

fn authors_stage(
    root: &Path,
    guards: &vee_core::ApprovalConfig,
    change_set: &ChangeSet,
) -> ApprovalStage {
    if guards.never_authors.is_empty() {
        return stage("authors", true, "No author guards are configured.");
    }
    let (Some(base), Some(head)) = (
        change_set.base_oid.as_deref(),
        change_set.head_oid.as_deref(),
    ) else {
        return stage(
            "authors",
            false,
            "The change has no commit range, so its authors cannot be checked.",
        );
    };
    let authors = match vee_git::commit_authors(root, base, head) {
        Ok(authors) => authors,
        Err(error) => {
            return stage(
                "authors",
                false,
                format!("Commit authors could not be read: {error}"),
            )
        }
    };
    let matched: std::collections::BTreeSet<&str> = guards
        .never_authors
        .iter()
        .filter(|pattern| {
            authors.iter().any(|(name, email)| {
                crate::review::glob_matches(pattern, name)
                    || crate::review::glob_matches(pattern, email)
            })
        })
        .map(String::as_str)
        .collect();
    if matched.is_empty() {
        stage(
            "authors",
            true,
            format!(
                "No commit author matches a guarded pattern ({} commit(s)).",
                authors.len()
            ),
        )
    } else {
        stage(
            "authors",
            false,
            format!(
                "A commit author matches: {}.",
                matched.into_iter().collect::<Vec<_>>().join(", ")
            ),
        )
    }
}
