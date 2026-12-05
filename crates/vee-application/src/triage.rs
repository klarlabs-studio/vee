//! A queue of open pull requests across repositories, built on demand from
//! the hosts with the user's own token (ADR 0051). Nothing is stored.

use serde::{Deserialize, Serialize};
use vee_hosting::{OpenPullRequest, PullRequestReview};

pub const TRIAGE_SCHEMA_VERSION: u32 = 1;

/// What the team agreed on for review times.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TriagePolicy {
    /// Hours a pull request may wait for its first review by a person.
    pub sla_hours: u64,
    /// Hours without an update after which a pull request is inactive.
    pub stale_hours: u64,
}

impl Default for TriagePolicy {
    fn default() -> Self {
        Self {
            sla_hours: 24,
            stale_hours: 72,
        }
    }
}

/// Who has to act next.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NextAction {
    /// A draft: the author is still working.
    AuthorDrafting,
    /// A reviewer asked for changes, or Vee's gate blocks.
    AuthorChanges,
    /// Vee's review did not complete; run it again.
    RerunReview,
    /// Approved, nothing requested, the gate does not block.
    ReadyToMerge,
    /// Reviewers were asked and have not answered.
    WaitingOnReviewers,
    /// Nobody was asked to review.
    NeedsReviewer,
}

impl NextAction {
    pub fn describe(self) -> &'static str {
        match self {
            Self::AuthorDrafting => "The author is still drafting.",
            Self::AuthorChanges => "The author has changes to make.",
            Self::RerunReview => "Vee's review did not complete: run it again.",
            Self::ReadyToMerge => "Ready to merge.",
            Self::WaitingOnReviewers => "Waiting on the reviewers asked.",
            Self::NeedsReviewer => "Needs a reviewer: ask someone to review.",
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    Low,
    Medium,
    High,
}

/// One open pull request in the queue.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct TriageItem {
    pub repository: String,
    pub number: u64,
    pub title: String,
    pub author: String,
    pub draft: bool,
    pub age_hours: u64,
    pub idle_hours: u64,
    pub requested_reviewers: Vec<String>,
    pub approvals: usize,
    pub changes_requested: usize,
    /// `pass`, `block` or `incomplete` from Vee's label, if any.
    pub gate: Option<String>,
    /// `low`, `elevated` or `high` from Vee's label, if any.
    pub risk: Option<String>,
    pub next_action: NextAction,
    pub next_action_text: String,
    pub priority: Priority,
    /// No review by a person within the SLA.
    pub sla_breached: bool,
    /// No update within the stale limit.
    pub inactive: bool,
    /// Why the priority and flags are what they are.
    pub reasons: Vec<String>,
}

/// `triage-v1`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct TriageReport {
    pub schema_version: u32,
    pub generated_at: String,
    pub sla_hours: u64,
    pub stale_hours: u64,
    pub repositories: Vec<String>,
    pub items: Vec<TriageItem>,
    /// Repositories or pull requests that could not be read, and why.
    pub limitations: Vec<String>,
}

/// One pull request as the host reports it.
#[derive(Clone, Debug)]
pub struct PullRequestState {
    pub repository: String,
    pub pull_request: OpenPullRequest,
    pub reviews: Vec<PullRequestReview>,
}

/// The queue for `pull_requests` at `now_unix`, ordered by priority, then
/// breached SLA, then age.
pub fn triage(
    now_unix: i64,
    pull_requests: Vec<PullRequestState>,
    policy: TriagePolicy,
) -> Vec<TriageItem> {
    let mut items: Vec<TriageItem> = pull_requests
        .into_iter()
        .map(|state| item(now_unix, state, policy))
        .collect();
    items.sort_by(|a, b| {
        b.priority
            .cmp(&a.priority)
            .then(b.sla_breached.cmp(&a.sla_breached))
            .then(b.age_hours.cmp(&a.age_hours))
            .then(a.repository.cmp(&b.repository))
            .then(a.number.cmp(&b.number))
    });
    items
}

fn hours_since(now_unix: i64, time: &str) -> u64 {
    crate::pr_commands::unix_time(time)
        .map(|then| u64::try_from((now_unix - then).max(0)).unwrap_or(0) / 3600)
        .unwrap_or(0)
}

fn label_value(labels: &[String], prefix: &str) -> Option<String> {
    labels
        .iter()
        .find_map(|label| label.strip_prefix(prefix))
        .map(str::to_owned)
}

/// Each person's latest review that approves or asks for changes; comments
/// and bots do not count.
fn standing_reviews(reviews: &[PullRequestReview]) -> (usize, usize, bool) {
    let mut latest = std::collections::BTreeMap::<String, (&str, &str)>::new();
    let mut reviewed_by_a_person = false;
    for review in reviews.iter().filter(|review| !review.author_is_bot) {
        reviewed_by_a_person = true;
        if matches!(
            review.state.as_str(),
            "APPROVED" | "CHANGES_REQUESTED" | "DISMISSED"
        ) {
            let at = review.submitted_at.as_deref().unwrap_or_default();
            let entry = latest
                .entry(review.author.to_ascii_lowercase())
                .or_insert((at, review.state.as_str()));
            if at >= entry.0 {
                *entry = (at, review.state.as_str());
            }
        }
    }
    let approvals = latest
        .values()
        .filter(|(_, state)| *state == "APPROVED")
        .count();
    let changes = latest
        .values()
        .filter(|(_, state)| *state == "CHANGES_REQUESTED")
        .count();
    (approvals, changes, reviewed_by_a_person)
}

fn item(now_unix: i64, state: PullRequestState, policy: TriagePolicy) -> TriageItem {
    let pull = state.pull_request;
    let gate = label_value(&pull.labels, "vee:gate:");
    let risk = label_value(&pull.labels, "vee:risk:");
    let (approvals, changes_requested, reviewed_by_a_person) = standing_reviews(&state.reviews);
    let age_hours = hours_since(now_unix, &pull.created_at);
    let idle_hours = hours_since(now_unix, &pull.updated_at);
    let next_action = if pull.draft {
        NextAction::AuthorDrafting
    } else if changes_requested > 0 || gate.as_deref() == Some("block") {
        NextAction::AuthorChanges
    } else if gate.as_deref() == Some("incomplete") {
        NextAction::RerunReview
    } else if approvals > 0 {
        NextAction::ReadyToMerge
    } else if !pull.requested_reviewers.is_empty() {
        NextAction::WaitingOnReviewers
    } else {
        NextAction::NeedsReviewer
    };
    let mut reasons = Vec::new();
    let sla_breached = !pull.draft && !reviewed_by_a_person && age_hours >= policy.sla_hours;
    if sla_breached {
        reasons.push(format!(
            "No review by a person in {age_hours} h; the SLA is {} h.",
            policy.sla_hours
        ));
    }
    let inactive = idle_hours >= policy.stale_hours;
    if inactive {
        reasons.push(format!(
            "No update in {idle_hours} h; inactive after {} h.",
            policy.stale_hours
        ));
    }
    let priority = if gate.as_deref() == Some("block") || risk.as_deref() == Some("high") {
        reasons.push(match (gate.as_deref(), risk.as_deref()) {
            (Some("block"), _) => "Vee's gate blocks.".to_owned(),
            _ => "Vee rates the risk high.".to_owned(),
        });
        Priority::High
    } else if risk.as_deref() == Some("elevated") || sla_breached {
        if risk.as_deref() == Some("elevated") {
            reasons.push("Vee rates the risk elevated.".to_owned());
        }
        Priority::Medium
    } else {
        Priority::Low
    };
    TriageItem {
        repository: state.repository,
        number: pull.number,
        title: pull.title,
        author: pull.author,
        draft: pull.draft,
        age_hours,
        idle_hours,
        requested_reviewers: pull.requested_reviewers,
        approvals,
        changes_requested,
        gate,
        risk,
        next_action,
        next_action_text: next_action.describe().to_owned(),
        priority,
        sla_breached,
        inactive,
        reasons,
    }
}

/// What `vee triage` reads.
pub struct TriageRequest {
    /// `github` or `gitlab`.
    pub provider: String,
    pub api_base: String,
    pub token_env: String,
    /// `OWNER/REPO` (on GitLab, the project path), at least one.
    pub repositories: Vec<String>,
    /// Open pull requests read per repository.
    pub limit: usize,
    pub policy: TriagePolicy,
}

/// The triage queue across `request.repositories`, read from the host now.
/// A repository or pull request that cannot be read is named in
/// `limitations` instead of failing the whole queue.
pub fn run(request: TriageRequest) -> anyhow::Result<TriageReport> {
    if request.repositories.is_empty() {
        return Err(crate::failure::usage_failure(
            "name at least one --repository",
        ));
    }
    let api_base = if request.api_base.ends_with('/') {
        request.api_base.clone()
    } else {
        format!("{}/", request.api_base)
    };
    let api = url::Url::parse(&api_base).map_err(|_| {
        crate::failure::usage_failure(format!("the API base is not a URL: {api_base}"))
    })?;
    let host = match api.host_str() {
        Some("api.github.com") => "github.com".to_owned(),
        Some(host) => host.to_owned(),
        None => {
            return Err(crate::failure::usage_failure(format!(
                "the API base has no host: {api_base}"
            )))
        }
    };
    let provider = crate::hosting::conversation_provider(
        &request.provider,
        &api_base,
        &request.token_env,
        "",
    )?;
    let now_unix = crate::current_unix_time().map_err(anyhow::Error::msg)?;
    let mut states = Vec::new();
    let mut limitations = Vec::new();
    for repository in &request.repositories {
        let reference = vee_hosting::RepositoryRef {
            host: host.clone(),
            full_name: repository.clone(),
        };
        let open = match provider.open_pull_requests(&reference, request.limit) {
            Ok(open) => open,
            Err(error) => {
                limitations.push(format!("{repository}: {error}"));
                continue;
            }
        };
        for pull_request in open {
            let pull = vee_hosting::PullRequestRef {
                repository: reference.clone(),
                number: pull_request.number,
            };
            let reviews = provider.reviews(&pull).unwrap_or_else(|error| {
                limitations.push(format!(
                    "{repository}#{}: reviews could not be read: {error}",
                    pull_request.number
                ));
                Vec::new()
            });
            states.push(PullRequestState {
                repository: repository.clone(),
                pull_request,
                reviews,
            });
        }
    }
    Ok(TriageReport {
        schema_version: TRIAGE_SCHEMA_VERSION,
        generated_at: crate::attestation::rfc3339_utc(now_unix)?,
        sla_hours: request.policy.sla_hours,
        stale_hours: request.policy.stale_hours,
        repositories: request.repositories,
        items: triage(now_unix, states, request.policy),
        limitations,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: &str = "2026-12-05T12:00:00Z";

    fn now() -> i64 {
        crate::pr_commands::unix_time(NOW).unwrap()
    }

    fn pull(number: u64, created: &str, updated: &str) -> OpenPullRequest {
        OpenPullRequest {
            number,
            title: format!("Change {number}"),
            author: "dev".into(),
            author_is_bot: false,
            draft: false,
            created_at: created.into(),
            updated_at: updated.into(),
            head_oid: "h".into(),
            requested_reviewers: vec![],
            labels: vec![],
        }
    }

    fn review(author: &str, state: &str, at: &str) -> PullRequestReview {
        PullRequestReview {
            author: author.into(),
            author_is_bot: author.ends_with("[bot]"),
            state: state.into(),
            commit_id: "h".into(),
            submitted_at: Some(at.into()),
        }
    }

    fn state(pull_request: OpenPullRequest, reviews: Vec<PullRequestReview>) -> PullRequestState {
        PullRequestState {
            repository: "acme/app".into(),
            pull_request,
            reviews,
        }
    }

    #[test]
    fn each_pull_request_gets_the_next_action_its_state_calls_for() {
        let fresh = "2026-12-05T11:00:00Z";
        let mut draft = pull(1, fresh, fresh);
        draft.draft = true;
        let mut blocked = pull(2, fresh, fresh);
        blocked.labels = vec!["vee:gate:block".into()];
        let mut incomplete = pull(3, fresh, fresh);
        incomplete.labels = vec!["vee:gate:incomplete".into()];
        let mut waiting = pull(6, fresh, fresh);
        waiting.requested_reviewers = vec!["alice".into()];
        let items = triage(
            now(),
            vec![
                state(draft, vec![]),
                state(blocked, vec![]),
                state(incomplete, vec![]),
                // Changes requested, then approved by the same person: approved.
                state(
                    pull(4, fresh, fresh),
                    vec![
                        review("alice", "CHANGES_REQUESTED", "2026-12-05T11:10:00Z"),
                        review("alice", "APPROVED", "2026-12-05T11:20:00Z"),
                        review("vee[bot]", "CHANGES_REQUESTED", "2026-12-05T11:30:00Z"),
                    ],
                ),
                state(
                    pull(5, fresh, fresh),
                    vec![review("bob", "CHANGES_REQUESTED", "2026-12-05T11:10:00Z")],
                ),
                state(waiting, vec![]),
                state(pull(7, fresh, fresh), vec![]),
            ],
            TriagePolicy::default(),
        );
        let actions: Vec<(u64, NextAction)> = items
            .iter()
            .map(|item| (item.number, item.next_action))
            .collect();
        let action = |number: u64| {
            actions
                .iter()
                .find(|(n, _)| *n == number)
                .map(|(_, action)| *action)
                .unwrap()
        };
        assert_eq!(action(1), NextAction::AuthorDrafting);
        assert_eq!(action(2), NextAction::AuthorChanges);
        assert_eq!(action(3), NextAction::RerunReview);
        assert_eq!(action(4), NextAction::ReadyToMerge);
        assert_eq!(action(5), NextAction::AuthorChanges);
        assert_eq!(action(6), NextAction::WaitingOnReviewers);
        assert_eq!(action(7), NextAction::NeedsReviewer);
        let approved = items.iter().find(|item| item.number == 4).unwrap();
        assert_eq!((approved.approvals, approved.changes_requested), (1, 0));
    }

    #[test]
    fn priority_sla_and_inactivity_order_the_queue() {
        let old = "2026-12-01T12:00:00Z";
        let fresh = "2026-12-05T11:00:00Z";
        let mut risky = pull(1, fresh, fresh);
        risky.labels = vec!["vee:risk:high".into()];
        let mut elevated = pull(2, fresh, fresh);
        elevated.labels = vec!["vee:risk:elevated".into()];
        let items = triage(
            now(),
            vec![
                state(pull(3, fresh, fresh), vec![]),
                // Open four days, never reviewed by a person, untouched for four days.
                state(
                    pull(4, old, old),
                    vec![review("vee[bot]", "COMMENTED", old)],
                ),
                state(elevated, vec![]),
                state(risky, vec![]),
            ],
            TriagePolicy::default(),
        );
        let order: Vec<u64> = items.iter().map(|item| item.number).collect();
        assert_eq!(order, [1, 4, 2, 3]);
        let late = &items[1];
        assert_eq!(late.priority, Priority::Medium);
        assert!(late.sla_breached && late.inactive);
        assert_eq!((late.age_hours, late.idle_hours), (96, 96));
        assert!(
            late.reasons.iter().any(|reason| reason.contains("24 h")),
            "{:?}",
            late.reasons
        );
        assert_eq!(items[0].priority, Priority::High);
        assert_eq!(items[0].risk.as_deref(), Some("high"));
        assert_eq!(items[3].priority, Priority::Low);
        assert!(!items[3].sla_breached);
    }
}
