//! Running Vee on a pull request from CI (ADR 0019): detect the pull request
//! from the CI environment, review it from its base, and publish the result.
//!
//! The pull request is the record. CI keeps no Vee state between runs, so
//! everything a later run needs is read back from the pull request.

use crate::failure::{configuration_failure, usage_failure};
use crate::operations::Workspace;
use anyhow::{Context, Result};
use serde::Serialize;
use std::path::Path;

/// The CI system Vee is running in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CiSystem {
    GithubActions,
    GitlabCi,
    BitbucketPipelines,
}

/// A pull request as the CI environment describes it. Every value comes from
/// the CI runner, not from the repository, so its host is trusted with the
/// hosting credential.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CiPullRequest {
    pub system: CiSystem,
    /// Hosting provider ID: `github` or `gitlab`.
    pub provider: String,
    pub host: String,
    pub api_base: String,
    pub repository: String,
    pub number: u64,
    pub base_oid: String,
    pub head_oid: String,
    /// Environment variable holding the hosting token.
    pub token_env: String,
    /// The account Vee publishes as, when the CI system determines it.
    pub actor_login: Option<String>,
    /// The pull request's author, when the CI system reports it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// The job runs with the base's workflow and secrets
    /// (`pull_request_target`), so the change is reviewed from Git objects
    /// under the base's configuration and nothing from it runs (ADR 0066).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fork_safe: bool,
}

/// Detect the pull request this CI job runs for. `env` reads one environment
/// variable; it is a parameter so that detection is testable.
pub fn detect(env: &dyn Fn(&str) -> Option<String>) -> Result<CiPullRequest> {
    let set = |name: &str| env(name).filter(|value| !value.trim().is_empty());
    if set("GITHUB_ACTIONS").as_deref() == Some("true") {
        return detect_github(&set);
    }
    if set("GITLAB_CI").as_deref() == Some("true") {
        return detect_gitlab(&set);
    }
    if set("BITBUCKET_BUILD_NUMBER").is_some() {
        return detect_bitbucket(&set);
    }
    Err(usage_failure(
        "no supported CI environment found; `vee ci run` runs in GitHub Actions, GitLab CI or Bitbucket Pipelines",
    ))
}

fn required(set: &dyn Fn(&str) -> Option<String>, name: &str) -> Result<String> {
    set(name).ok_or_else(|| configuration_failure(format!("{name} is not set")))
}

fn with_trailing_slash(url: String) -> String {
    if url.ends_with('/') {
        url
    } else {
        format!("{url}/")
    }
}

fn host_of(url: &str, name: &str) -> Result<String> {
    let parsed = url::Url::parse(url)
        .map_err(|_| configuration_failure(format!("{name} is not a URL: {url}")))?;
    let host = parsed
        .host_str()
        .ok_or_else(|| configuration_failure(format!("{name} has no host: {url}")))?;
    Ok(match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    })
}

fn detect_github(set: &dyn Fn(&str) -> Option<String>) -> Result<CiPullRequest> {
    let event_name = required(set, "GITHUB_EVENT_NAME")?;
    // A review event re-runs Vee so a code owner's approval can complete
    // `approval.require_owner_approval` or `approval.seats`; unchanged files are carried.
    if !matches!(
        event_name.as_str(),
        "pull_request" | "pull_request_target" | "pull_request_review"
    ) {
        return Err(usage_failure(format!(
            "`vee ci run` reviews pull requests; this workflow runs for `{event_name}`. Trigger it on `pull_request`"
        )));
    }
    let event_path = required(set, "GITHUB_EVENT_PATH")?;
    let event: serde_json::Value = serde_json::from_slice(
        &std::fs::read(&event_path).with_context(|| format!("reading {event_path}"))?,
    )
    .with_context(|| format!("parsing {event_path}"))?;
    let field = |pointer: &str| {
        event
            .pointer(pointer)
            .ok_or_else(|| configuration_failure(format!("the event payload has no {pointer}")))
    };
    let number = field("/pull_request/number")?
        .as_u64()
        .ok_or_else(|| configuration_failure("the pull request number is not a number"))?;
    let sha = |pointer: &str| -> Result<String> {
        field(pointer)?
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| configuration_failure(format!("{pointer} is not a commit ID")))
    };
    let server = set("GITHUB_SERVER_URL").unwrap_or_else(|| "https://github.com".into());
    let api_base = set("GITHUB_API_URL").unwrap_or_else(|| "https://api.github.com".into());
    Ok(CiPullRequest {
        system: CiSystem::GithubActions,
        provider: "github".into(),
        host: host_of(&server, "GITHUB_SERVER_URL")?,
        api_base: with_trailing_slash(api_base),
        repository: required(set, "GITHUB_REPOSITORY")?,
        number,
        base_oid: sha("/pull_request/base/sha")?,
        head_oid: sha("/pull_request/head/sha")?,
        token_env: if set("GH_TOKEN").is_some() {
            "GH_TOKEN".into()
        } else {
            "GITHUB_TOKEN".into()
        },
        // The workflow's GITHUB_TOKEN acts as this bot account.
        actor_login: Some("github-actions[bot]".into()),
        author: event
            .pointer("/pull_request/user/login")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        fork_safe: event_name == "pull_request_target",
    })
}

fn detect_gitlab(set: &dyn Fn(&str) -> Option<String>) -> Result<CiPullRequest> {
    let number = set("CI_MERGE_REQUEST_IID").ok_or_else(|| {
        usage_failure(
            "`vee ci run` reviews merge requests; run it in a merge request pipeline (`rules: - if: $CI_PIPELINE_SOURCE == \"merge_request_event\"`)",
        )
    })?;
    let number = number
        .parse()
        .map_err(|_| configuration_failure("CI_MERGE_REQUEST_IID is not a number"))?;
    let server = required(set, "CI_SERVER_URL")?;
    // In a merged-results pipeline CI_COMMIT_SHA is the merge commit; the
    // source branch's head is what the merge request shows.
    let head_oid = set("CI_MERGE_REQUEST_SOURCE_BRANCH_SHA")
        .map_or_else(|| required(set, "CI_COMMIT_SHA"), Ok)?;
    Ok(CiPullRequest {
        system: CiSystem::GitlabCi,
        provider: "gitlab".into(),
        host: host_of(&server, "CI_SERVER_URL")?,
        api_base: with_trailing_slash(required(set, "CI_API_V4_URL")?),
        repository: set("CI_MERGE_REQUEST_PROJECT_PATH")
            .map_or_else(|| required(set, "CI_PROJECT_PATH"), Ok)?,
        number,
        base_oid: required(set, "CI_MERGE_REQUEST_DIFF_BASE_SHA")?,
        head_oid,
        token_env: "GL_TOKEN".into(),
        actor_login: None,
        author: None,
        fork_safe: false,
    })
}

/// A Bitbucket Cloud pull request, from a `pull-requests` pipeline's
/// variables. `VEE_BITBUCKET_API_URL` points Vee at another API (fixtures);
/// the repository's host then follows the API's.
fn detect_bitbucket(set: &dyn Fn(&str) -> Option<String>) -> Result<CiPullRequest> {
    let number = set("BITBUCKET_PR_ID").ok_or_else(|| {
        usage_failure(
            "`vee ci run` reviews pull requests; run it in a `pull-requests` pipeline of bitbucket-pipelines.yml",
        )
    })?;
    let number = number
        .parse()
        .map_err(|_| configuration_failure("BITBUCKET_PR_ID is not a number"))?;
    let api_base = with_trailing_slash(
        set("VEE_BITBUCKET_API_URL").unwrap_or_else(|| "https://api.bitbucket.org/2.0/".into()),
    );
    // The token travels with every request: HTTPS only, except to this
    // machine (a test fixture or a local proxy).
    let parsed = url::Url::parse(&api_base)
        .map_err(|_| configuration_failure("VEE_BITBUCKET_API_URL is not a URL"))?;
    let loopback = match parsed.host() {
        Some(url::Host::Ipv4(address)) => address.is_loopback(),
        Some(url::Host::Ipv6(address)) => address.is_loopback(),
        Some(url::Host::Domain(name)) => name == "localhost",
        None => false,
    };
    if parsed.scheme() != "https" && !(parsed.scheme() == "http" && loopback) {
        return Err(configuration_failure(
            "VEE_BITBUCKET_API_URL must be an https:// URL; BB_TOKEN is not sent in plain text",
        ));
    }
    // The Bitbucket adapter matches the repository's host to the API's
    // host name, without a port.
    host_of(&api_base, "VEE_BITBUCKET_API_URL")?;
    let api_host = url::Url::parse(&api_base)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
        .unwrap_or_default();
    let host = match api_host.as_str() {
        "api.bitbucket.org" => "bitbucket.org".to_owned(),
        other => other.to_owned(),
    };
    Ok(CiPullRequest {
        system: CiSystem::BitbucketPipelines,
        provider: "bitbucket".into(),
        host,
        api_base,
        repository: required(set, "BITBUCKET_REPO_FULL_NAME")?,
        number,
        base_oid: required(set, "BITBUCKET_PR_DESTINATION_COMMIT")?,
        head_oid: required(set, "BITBUCKET_COMMIT")?,
        token_env: "BB_TOKEN".into(),
        actor_login: None,
        author: None,
        // Bitbucket runs no pull-request pipeline for a fork (ADR 0070).
        fork_safe: false,
    })
}

/// Bitbucket names the destination commit by a short hash. Resolve it in
/// the checkout, which a full clone has.
fn resolve_base(root: &Path, pull_request: &mut CiPullRequest) -> Result<()> {
    if pull_request.base_oid.len() >= 40 {
        return Ok(());
    }
    let output = std::process::Command::new("git")
        .args([
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{}^{{commit}}", pull_request.base_oid),
        ])
        .current_dir(root)
        .output()?;
    let full = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if !output.status.success() || full.len() < 40 {
        return Err(configuration_failure(format!(
            "the pull request's base {} is not in this checkout; clone with `clone: depth: full`",
            pull_request.base_oid
        )));
    }
    pull_request.base_oid = full;
    Ok(())
}

/// Options for one CI run.
#[derive(Clone, Debug, Default)]
pub struct CiRunOptions {
    /// Also publish the approval verdict as a separate check.
    pub approval: bool,
    pub effort: Option<vee_core::EffortSetting>,
    pub policy_profile: Option<String>,
    /// Overrides the account Vee publishes as.
    pub actor_login: Option<String>,
    /// Review the whole change, ignoring the earlier review's record.
    pub full: bool,
    /// Keep `vee:gate:*`, `vee:risk:*` and `vee:topic:*` labels on the pull request.
    pub labels: bool,
    /// Approve the pull request when the change is eligible, and withdraw
    /// Vee's approvals that no longer hold (ADR 0024).
    pub approve: bool,
    /// Add a walkthrough to the summary: the risk tier and a graph of what
    /// the change reaches (ADR 0032), and where the drafted description goes
    /// (ADR 0065).
    pub describe: DescribeMode,
    /// Read what people did with Vee's threads on this many recently closed
    /// pull requests, and show each finding how its category fared. Zero
    /// reads none.
    pub history_pull_requests: usize,
    /// Give reviewers the pull requests and issues the description links
    /// to, as untrusted context (ADR 0050).
    pub linked_context: bool,
    /// Input tokens a fork-safe review may send in all (ADR 0066); `None`
    /// is [`DEFAULT_FORK_INPUT_TOKENS`]. Ignored outside fork-safe mode.
    pub fork_input_tokens: Option<usize>,
}

/// Where `vee ci run` puts the walkthrough and the drafted description.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DescribeMode {
    /// Neither.
    #[default]
    Off,
    /// The walkthrough, with the drafted description folded into Vee's
    /// summary comment (ADR 0032).
    Comment,
    /// The walkthrough in the summary comment, and the drafted description
    /// in a marked section of the pull request's own description, with a
    /// title when the pull request has only a placeholder (ADR 0065).
    Body,
}

/// What a summary's walkthrough is made of.
struct WalkthroughInputs {
    draft: Option<serde_json::Value>,
    risk: Option<crate::ChangeRisk>,
    impact: crate::ImpactAssessment,
}

/// The walkthrough's parts for `review`. A description that cannot be
/// drafted is left out; the rest needs only local analysis.
fn walkthrough_inputs(
    workspace: &Workspace,
    review: &crate::ReviewResult,
    with_draft: bool,
) -> Result<WalkthroughInputs> {
    let detail = crate::operations::review_detail(workspace, &review.review_id)?;
    let draft = with_draft.then(|| draft(workspace, review)).flatten();
    Ok(WalkthroughInputs {
        draft,
        risk: detail.risk,
        impact: detail.impact,
    })
}

/// A description drafted by the review's first reviewer, or `None` with a
/// warning when it cannot be drafted.
fn draft(workspace: &Workspace, review: &crate::ReviewResult) -> Option<serde_json::Value> {
    let reviewer = review.selected_reviewers.first()?;
    crate::operations::draft_pr_description(
        workspace,
        crate::operations::ChangeTarget::Review(review.review_id.clone()),
        reviewer,
    )
    .map(|result| result.output)
    .map_err(|error| eprintln!("warning: the description was not drafted: {error:#}"))
    .ok()
}

/// Put the drafted description into Vee's marked section of the pull
/// request's description, and a title when the pull request has only a
/// placeholder (ADR 0065). The author's text outside the markers is kept
/// byte for byte; a section already drafted for `head_oid` is left as it is
/// and costs no model call. Returns whether the pull request was edited.
fn write_description(
    workspace: &Workspace,
    host: &dyn vee_hosting::PullRequestConversationProvider,
    reference: &vee_hosting::PullRequestRef,
    review: &crate::ReviewResult,
    head_oid: &str,
) -> Result<bool> {
    let read = || {
        host.pull_request_text(reference)
            .map_err(|error| anyhow::anyhow!("reading the pull request's description: {error}"))
    };
    let before = read()?;
    match crate::pr_body::section(&before.body) {
        crate::pr_body::Section::Untouchable => {
            eprintln!(
                "note: the pull request's description opts out of Vee's section, or its Vee markers are not one pair; it is left alone"
            );
            return Ok(false);
        }
        _ if crate::pr_body::is_current(&before.body, head_oid) => return Ok(false),
        _ => {}
    }
    let Some(drafted) = draft(workspace, review) else {
        return Ok(false);
    };
    let text = |name: &str| {
        drafted
            .get(name)
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    // Drafting takes a while: merge into what the description says now, so
    // an edit the author made meanwhile is kept.
    let now = read()?;
    // A push while drafting: the run for the new head writes its own section,
    // and this one must not overwrite it with an older head's.
    if now.head_oid.as_deref().is_some_and(|now| now != head_oid) {
        eprintln!(
            "note: the pull request moved past {head_oid} while its description was drafted; the description is left to the newer run"
        );
        return Ok(false);
    }
    let update = vee_hosting::PullRequestTextUpdate {
        title: crate::pr_body::title(&now.title, &text("title")),
        body: crate::pr_body::merge(&now.body, &text("body"), head_oid),
    };
    if update.title.is_none() && update.body.is_none() {
        return Ok(false);
    }
    host.update_pull_request_text(reference, &update)
        .map_err(|error| anyhow::anyhow!("editing the pull request's description: {error}"))?;
    Ok(true)
}

/// Hosts take comments up to 65,536 characters; the walkthrough gets what
/// the rest of the summary leaves.
const MAX_SUMMARY_CHARS: usize = 65_000;

/// The outcome of `vee ci run`.
#[derive(Clone, Debug, Serialize)]
pub struct CiRun {
    pub schema_version: u32,
    pub pull_request: CiPullRequest,
    pub review_id: String,
    pub gate: vee_core::GateStatus,
    pub publication: crate::hosting::ReviewPublication,
    /// What this run sent to the model and what it carried over (#144).
    pub review_scope: crate::review_scope::ReviewScope,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval_review_id: Option<String>,
    /// The signed local review whose findings this run reused (ADR 0043).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reused_review: Option<crate::shared_review::ReusedReview>,
    /// How this review's findings differ from the last review's (ADR 0082).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since_last_review: Option<crate::review_rounds::SinceLastReview>,
}

/// Review the pull request CI runs for and publish the result to it.
pub fn run(
    workspace: &Workspace,
    mut pull_request: CiPullRequest,
    options: CiRunOptions,
) -> Result<CiRun> {
    resolve_base(workspace.root(), &mut pull_request)?;
    // The settings that start programs, name hosts or pass variables come
    // from the base the CI event names, never from the checkout (alpha.8).
    crate::trusted_config::refuse_working_tree();
    crate::trusted_config::trust_ci_base(
        &pull_request.base_oid,
        &format!(
            "the pull request's base {}",
            &pull_request.base_oid[..pull_request.base_oid.len().min(7)]
        ),
    );
    if pull_request.fork_safe {
        ensure_checkout_is_base(workspace.root(), &pull_request)?;
        let (workspace, options) = fork_safe_limits(workspace, options)?;
        let reviewed = review(&workspace, &pull_request, &options)?;
        return publish(&workspace, pull_request, &options, reviewed);
    }
    let reviewed = review(workspace, &pull_request, &options)?;
    publish(workspace, pull_request, &options, reviewed)
}

/// Authentication for Vee's own fetches from `origin` on GitHub, whose
/// review job keeps no credentials on disk (#148). The host comes from the
/// CI runner; the token from the job's environment.
fn remote_fetch_auth(
    root: &Path,
    pull_request: &CiPullRequest,
) -> Option<crate::remote_fetch::RemoteFetchAuth> {
    if pull_request.provider != "github" {
        return None;
    }
    crate::remote_fetch::RemoteFetchAuth::for_origin(
        root,
        &pull_request.token_env,
        &pull_request.host,
    )
}

/// Input tokens a fork-safe review may send in all, unless
/// `--fork-input-tokens` says otherwise.
pub const DEFAULT_FORK_INPUT_TOKENS: usize = 60_000;

/// What a pull request whose author may be anyone can make Vee do
/// (ADR 0066): never approve, and spend at most one capped request per
/// reviewer.
fn fork_safe_limits(
    workspace: &Workspace,
    mut options: CiRunOptions,
) -> Result<(Workspace, CiRunOptions)> {
    if options.approve || options.approval {
        eprintln!(
            "note: under `pull_request_target` Vee neither approves nor publishes an approval verdict: the author may be anyone, and the diff steers the model"
        );
    }
    options.approve = false;
    options.approval = false;
    if options
        .effort
        .is_some_and(|effort| effort != vee_core::EffortSetting::Low)
    {
        eprintln!(
            "note: under `pull_request_target` each reviewer runs once (effort low), so the review stays within its token budget"
        );
    }
    options.effort = Some(vee_core::EffortSetting::Low);
    // A drafted description is one more model request outside the budget.
    if options.describe != DescribeMode::Off {
        eprintln!(
            "note: under `pull_request_target` Vee drafts no description, so the review stays within its token budget"
        );
    }
    options.describe = DescribeMode::Off;
    let budget = options
        .fork_input_tokens
        .unwrap_or(DEFAULT_FORK_INPUT_TOKENS);
    // A hard total: every enabled reviewer needs at least 1,024 tokens.
    let reviewers = workspace
        .effective_config(options.policy_profile.as_deref())?
        .reviewers
        .values()
        .filter(|reviewer| reviewer.enabled)
        .count();
    if reviewers.saturating_mul(1024) > budget {
        return Err(configuration_failure(format!(
            "a fork review's token budget of {budget} cannot give each of the {reviewers} enabled reviewers its minimum of 1,024; raise --fork-input-tokens to at least {}",
            reviewers * 1024
        )));
    }
    Ok((workspace.with_input_token_budget(budget), options))
}

/// A review of a pull request's head, not yet published.
pub(crate) struct Reviewed {
    pub(crate) review: crate::ReviewResult,
    /// The record of the review before this one, from Vee's summary comment.
    pub(crate) earlier: Option<crate::incremental::ReviewRecord>,
    conversation: Option<Conversation>,
    summary: Option<vee_hosting::ConversationComment>,
    actor_login: Option<String>,
    /// The signed local review this review reused (ADR 0043).
    pub(crate) reused: Option<crate::shared_review::ReusedReview>,
    /// The pull request's own title and description, if they could be read.
    pull_request_text: Option<crate::held_back::PullRequestText>,
}

/// Review the checked-out head of `pull_request`, building on the last
/// review's record unless `options.full`.
pub(crate) fn review(
    workspace: &Workspace,
    pull_request: &CiPullRequest,
    options: &CiRunOptions,
) -> Result<Reviewed> {
    let root = workspace.root();
    let scope = if pull_request.fork_safe {
        let scope = fork_safe_scope(workspace, pull_request, options)?;
        exclude_vee_runtime_files(root)?;
        scope
    } else {
        ensure_checkout_is_head(root, pull_request)?;
        exclude_vee_runtime_files(root)?;
        crate::operations::ScopeRequest::BaseAndWorktree {
            base: Some(pull_request.base_oid.clone()),
        }
    };
    let actor_login = match options
        .actor_login
        .clone()
        .or_else(|| pull_request.actor_login.clone())
    {
        Some(login) => Some(login),
        // GitLab CI does not name the account; the token's user is Vee.
        None => crate::hosting::token_login(
            &pull_request.provider,
            &pull_request.api_base,
            &pull_request.token_env,
        )
        .unwrap_or_else(|error| {
            eprintln!("warning: {error:#}; Vee's earlier comments are not recognized");
            None
        }),
    };
    // The conversation holds commands and Vee's summary with its record of
    // the last review.
    let conversation = if matches!(pull_request.provider.as_str(), "github" | "gitlab") {
        read_conversation(pull_request, actor_login.as_deref().unwrap_or_default())
            .map_err(|error| {
                eprintln!(
                    "warning: the pull request's comments could not be read, so dismissals and waivers are not applied and the whole change is reviewed: {error:#}"
                );
            })
            .ok()
    } else {
        None
    };
    let summary = conversation.as_ref().and_then(|(_, comments)| {
        summary_comment(comments, actor_login.as_deref().unwrap_or_default())
    });
    let earlier = summary
        .as_ref()
        .and_then(|comment| crate::incremental::decode(&comment.body))
        .filter(|record| {
            record.repository == pull_request.repository && record.number == pull_request.number
        });
    // A signed local review of this head stands in for the earlier review,
    // unless Vee already reviewed this head on the pull request (ADR 0043).
    let signed = if options.full
        || earlier
            .as_ref()
            .is_some_and(|record| record.head_oid == pull_request.head_oid)
    {
        None
    } else {
        crate::shared_review::reusable(
            root,
            &pull_request.repository,
            pull_request.number,
            &pull_request.base_oid,
            &pull_request.head_oid,
            remote_fetch_auth(root, pull_request).as_ref(),
        )
        .unwrap_or_else(|why| {
            eprintln!("warning: the signed local review of this head was not reused: {why}");
            None
        })
    };
    let carried = match &signed {
        Some((_, record)) => Some(crate::incremental::CarriedReview::Record(Box::new(
            record.clone(),
        ))),
        None => earlier
            .clone()
            .filter(|_| !options.full)
            .map(|record| crate::incremental::CarriedReview::Record(Box::new(record))),
    };
    let pull_request_history = match &conversation {
        Some((host, _)) if options.history_pull_requests > 0 => crate::pr_feedback::collect(
            &**host,
            &pull_request_ref(pull_request).repository,
            actor_login.as_deref().unwrap_or_default(),
            options.history_pull_requests,
        )
        .map(|feedback| crate::finding_history::pull_request_outcomes(&feedback))
        .map_err(|error| {
            // History is shown, never gated on, so the review goes ahead.
            eprintln!(
                "warning: earlier pull requests could not be read for finding history: {error:#}"
            );
        })
        .ok(),
        _ => None,
    };
    // What people already judged on this pull request, for the reviewer's
    // prompt as untrusted text (#169). Without it the review goes ahead.
    let judged_earlier = match &conversation {
        Some((host, comments)) => decisions_on_pull_request(
            root,
            pull_request,
            &**host,
            comments,
            actor_login.as_deref().unwrap_or_default(),
        )
        .map(|decisions| crate::held_back::judged_earlier(&decisions.dismissals, earlier.as_ref()))
        .unwrap_or_else(|error| {
            eprintln!("warning: earlier dismissals are not shown to reviewers: {error:#}");
            Vec::new()
        }),
        None => Vec::new(),
    };
    // The author's own title and description, so a reviewer can name a
    // limit they state (#169). Background: the review goes ahead without.
    let pull_request_text = pull_request_text(pull_request)
        .map_err(|error| {
            eprintln!("warning: the pull request's description could not be read: {error:#}");
        })
        .ok();
    let linked_items = if options.linked_context {
        linked_items(pull_request).unwrap_or_else(|error| {
            // Linked items are background, so the review goes ahead without them.
            eprintln!("warning: the items the pull request links to could not be read: {error:#}");
            Vec::new()
        })
    } else {
        Vec::new()
    };
    if !pull_request.fork_safe {
        run_required_verifications(
            workspace,
            &pull_request.base_oid,
            options.policy_profile.as_deref(),
        )?;
    }
    let review = crate::operations::review(
        workspace,
        crate::operations::ReviewRequest {
            scope,
            reviewer_ids: None,
            policy_profile: options.policy_profile.as_deref(),
            effort: options.effort,
            work_item: None,
            hosting: Default::default(),
            progress: None,
            carried,
            pull_request_history,
            judged_earlier,
            pull_request_text: pull_request_text.clone(),
            linked_items,
            context_pages: Vec::new(),
            only_if_completable: true,
        },
        None,
    )?;
    let reused = signed.and_then(|(signer, record)| {
        let carried = review
            .carried
            .as_ref()
            .filter(|carried| carried.from_review == record.review_id);
        match carried {
            Some(carried) => Some(crate::shared_review::ReusedReview {
                review_id: record.review_id,
                signer,
                reused_files: carried.paths.len(),
            }),
            None => {
                eprintln!(
                    "warning: the signed local review {} was verified but nothing was reused: it was made under another configuration or of other content",
                    record.review_id
                );
                None
            }
        }
    });
    Ok(Reviewed {
        review,
        earlier,
        conversation,
        summary,
        actor_login,
        reused,
        pull_request_text,
    })
}

/// Under `pull_request_target` the checkout must be exactly the base:
/// a merge commit or any other ref the pull request reaches would bring the
/// pull request's own `.vee.yaml`. Checked before any configuration is read.
fn ensure_checkout_is_base(root: &Path, pull_request: &CiPullRequest) -> Result<()> {
    let checkout = crate::repository_map::repository_head_oid(root).map_err(|error| {
        configuration_failure(format!("cannot read the checked-out commit: {error}"))
    })?;
    if checkout != pull_request.base_oid {
        return Err(configuration_failure(format!(
            "under `pull_request_target` the checkout must be exactly the pull request's base {}, not {checkout}; check out `ref: ${{{{ github.event.pull_request.base.sha }}}}`",
            pull_request.base_oid
        )));
    }
    Ok(())
}

/// Prepare a fork-safe review (ADR 0066) and return its scope: the commits
/// from the merge base to the head, read from Git objects. The checkout
/// must be the base, so the configuration is the base's; it may only use
/// HTTP providers without tools, and from here on nothing that could load
/// the change's code is started.
fn fork_safe_scope(
    workspace: &Workspace,
    pull_request: &CiPullRequest,
    options: &CiRunOptions,
) -> Result<crate::operations::ScopeRequest> {
    let root = workspace.root();
    ensure_checkout_is_base(root, pull_request)?;
    ensure_configuration_is_committed(root)?;
    let from = vee_git::merge_base_of(root, &pull_request.base_oid, &pull_request.head_oid)
        .ok_or_else(|| {
            configuration_failure(format!(
                "the pull request's commits are not in this checkout; fetch them without checking them out: `git fetch --no-tags origin +refs/pull/{}/head`",
                pull_request.number
            ))
        })?;
    let config = workspace.effective_config(options.policy_profile.as_deref())?;
    crate::fork_safe::check_configuration(&config).map_err(|why| {
        configuration_failure(format!("this configuration cannot review pull requests safely under `pull_request_target`: {why}"))
    })?;
    if !config.policy.required_verifications.is_empty() {
        eprintln!(
            "warning: verification profiles do not run under `pull_request_target`, so the gate stays incomplete while the policy requires them"
        );
    }
    crate::fork_safe::forbid_executing_the_change();
    Ok(crate::operations::ScopeRequest::Commit(format!(
        "{from}..{}",
        pull_request.head_oid
    )))
}

/// The configuration a fork-safe review reads must be the base commit's:
/// `.vee.yaml` is tracked there and no tracked file differs from it.
fn ensure_configuration_is_committed(root: &Path) -> Result<()> {
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(root)
            .output()
            .map_err(|error| configuration_failure(format!("running git: {error}")))
    };
    if !git(&["ls-files", "--error-unmatch", "--", ".vee.yaml"])?
        .status
        .success()
    {
        return Err(configuration_failure(
            "under `pull_request_target` the base must have a committed .vee.yaml",
        ));
    }
    let changed = git(&["status", "--porcelain", "--untracked-files=no"])?;
    if !changed.status.success() || !changed.stdout.is_empty() {
        return Err(configuration_failure(format!(
            "under `pull_request_target` the checkout must be the base commit unchanged; tracked files differ:\n{}",
            String::from_utf8_lossy(&changed.stdout).trim_end()
        )));
    }
    Ok(())
}

/// Run the verification profiles the policy requires on the change, so
/// the gate has their runs: CI keeps no earlier ones. A profile that cannot
/// run leaves the gate incomplete; the error is reported and the review
/// goes on.
pub(crate) fn run_required_verifications(
    workspace: &Workspace,
    base_oid: &str,
    policy_profile: Option<&str>,
) -> Result<()> {
    let config = workspace.effective_config(policy_profile)?;
    for profile_id in &config.policy.required_verifications {
        let result = crate::operations::verify(
            workspace,
            crate::operations::VerifyRequest {
                target: crate::operations::VerifyTarget::Scope(
                    crate::operations::ScopeRequest::BaseAndWorktree {
                        base: Some(base_oid.to_owned()),
                    },
                ),
                profile_id,
                impacted_tests: false,
            },
        );
        match result {
            Ok(result) => eprintln!("vee: verification {profile_id}: {:?}", result.run.status),
            Err(error) => eprintln!("warning: verification {profile_id} could not run: {error:#}"),
        }
    }
    Ok(())
}

/// Publish a review of `pull_request`'s head: the check, threads, the
/// dismissals and waivers people gave, and Vee's summary.
pub(crate) fn publish(
    workspace: &Workspace,
    pull_request: CiPullRequest,
    options: &CiRunOptions,
    reviewed: Reviewed,
) -> Result<CiRun> {
    let root = workspace.root();
    let Reviewed {
        review,
        earlier: earlier_record,
        conversation,
        summary,
        actor_login,
        reused,
        pull_request_text,
    } = reviewed;
    let hosting_flags = crate::hosting::HostingFlags {
        provider: Some(pull_request.provider.clone()),
        host: Some(pull_request.host.clone()),
        api_base: Some(pull_request.api_base.clone()),
        token_env: Some(pull_request.token_env.clone()),
        username: None,
    };
    // CI keeps no ledger: Vee's earlier threads are read back from the pull
    // request, so threads of findings fixed since are resolved.
    let earlier = crate::hosting::pull_request_issues(
        root,
        hosting_flags.clone(),
        crate::hosting::PullRequestTarget {
            repository: pull_request.repository.clone(),
            number: pull_request.number,
        },
        false,
    )?;
    let pull_request_threads = crate::publication::vee_threads_on_pull_request(
        &earlier.report.issues,
        actor_login.as_deref().unwrap_or_default(),
    );
    let decisions = match &conversation {
        Some((host, comments)) => decisions_on_pull_request(
            root,
            &pull_request,
            &**host,
            comments,
            actor_login.as_deref().unwrap_or_default(),
        )
        .unwrap_or_else(|error| {
            // Without them the gate can only be stricter.
            eprintln!(
                "warning: dismissals and waivers on the pull request are not applied: {error:#}"
            );
            Default::default()
        }),
        None => Default::default(),
    };
    apply_waivers(workspace, &review, &pull_request, &decisions)?;
    let decision_same_wording = workspace
        .effective_config(None)?
        .review
        .decision_same_wording();
    // The same complaint about code a person already judged opens no thread
    // again; the summary lists it instead (#169).
    let held_back = crate::held_back::held_back(
        &crate::held_back::GitHistory { root },
        &review.findings,
        &review.gate.blocking_findings,
        &decisions.dismissals,
        earlier_record.as_ref(),
        &pull_request.head_oid,
        decision_same_wording,
    );
    let since_last_review = crate::review_rounds::since_last_review(
        &review,
        earlier_record.as_ref(),
        &pull_request.head_oid,
    );
    let rounds = crate::review_rounds::with_this_round(
        &crate::held_back::GitHistory { root },
        &review.findings,
        earlier_record.as_ref(),
        &pull_request.head_oid,
        review.analysis_complete,
    );
    // An incomplete review's findings say too little to advise on (#169).
    let narrow_claim = review
        .analysis_complete
        .then(|| {
            crate::review_rounds::narrow_claim(
                &rounds,
                crate::held_back::base_narrow_claim_after_rounds(root, &pull_request.base_oid),
            )
        })
        .flatten();
    // With the base branch's `hosting.min_thread_confidence`, a less
    // confident medium or lower finding opens no thread either (#169).
    let thread_confidence =
        crate::held_back::base_min_thread_confidence(root, &pull_request.base_oid);
    let below_confidence: Vec<vee_core::Finding> = crate::held_back::below_thread_confidence(
        &review.findings,
        &review.gate.blocking_findings,
        thread_confidence,
    )
    .into_iter()
    .filter(|finding| {
        !held_back
            .iter()
            .any(|item| item.finding.fingerprint == finding.fingerprint)
    })
    .collect();
    let mut dismissed_fingerprints =
        decisions.dismissed_fingerprints(&review.findings, decision_same_wording);
    dismissed_fingerprints.extend(
        held_back
            .iter()
            .map(|item| item.finding.fingerprint.clone()),
    );
    dismissed_fingerprints.extend(
        below_confidence
            .iter()
            .map(|finding| finding.fingerprint.clone()),
    );
    // A limit the pull request's own text names, as a reviewer marked it:
    // the text is untrusted, so it only moves a medium or lower finding that
    // does not block to its own list (#169).
    let stated_limits: Vec<vee_core::Finding> = crate::held_back::stated_limits(
        &review.findings,
        &review.gate.blocking_findings,
        pull_request_text.as_ref(),
    )
    .into_iter()
    .filter(|finding| !dismissed_fingerprints.contains(&finding.fingerprint))
    .collect();
    dismissed_fingerprints.extend(
        stated_limits
            .iter()
            .map(|finding| finding.fingerprint.clone()),
    );
    // A defect the base has too, as Vee verified: listed, and no thread
    // unless it is high or critical or blocks (#169).
    let in_base: Vec<vee_core::Finding> =
        crate::held_back::in_base(&review.findings, &review.gate.blocking_findings)
            .into_iter()
            .filter(|finding| !dismissed_fingerprints.contains(&finding.fingerprint))
            .collect();
    dismissed_fingerprints.extend(in_base.iter().map(|finding| finding.fingerprint.clone()));
    let publication = crate::hosting::publish_review(
        workspace,
        crate::hosting::PublishRequest {
            review_id: &review.review_id,
            repository: &pull_request.repository,
            number: pull_request.number,
            flags: crate::hosting::PublishFlags {
                hosting: hosting_flags,
                webhook_secret_env: None,
                actor_login: actor_login.clone(),
            },
            approval: options.approval,
            pull_request_threads,
            dismissed_fingerprints,
        },
    )?;
    if let Some(warning) = refused_resolution_warning(
        pull_request.system,
        &pull_request.provider,
        publication.resolution_refused.len(),
    ) {
        eprintln!("{warning}");
    }
    // Every run says whether it asked the model, so a pass from carried
    // findings never reads as a fresh review (#144).
    let review_scope = crate::review_scope::ReviewScope::of(&review);
    eprintln!("Vee: {}", review_scope.line());
    let gate = publication.gate.unwrap_or(review.gate.status);
    // The author's confirmation that they read the findings, kept only for
    // the head it was given for (ADR 0059).
    let self_review_on =
        pull_request.provider == "github" && workspace.effective_config(None)?.self_review;
    let confirmed = earlier_record
        .as_ref()
        .and_then(|record| record.self_review.clone())
        .filter(|confirmation| self_review_on && confirmation.head_oid == pull_request.head_oid);
    let mut labels = Vec::new();
    let mut approval_review_id = None;
    let mut verdict = None;
    if let Some((host, _)) = &conversation {
        let reference = pull_request_ref(&pull_request);
        if options.labels {
            match apply_labels(
                workspace,
                host.as_ref(),
                &reference,
                &review.review_id,
                gate,
            ) {
                Ok(applied) => labels = applied,
                Err(error) => eprintln!("warning: Vee's labels were not updated: {error:#}"),
            }
        }
        if options.approve {
            let earlier_verdicts = earlier_record
                .as_ref()
                .map(|record| record.approvals.as_slice())
                .unwrap_or_default();
            match apply_approval(
                workspace,
                host.as_ref(),
                &reference,
                &review,
                &pull_request.head_oid,
                actor_login.as_deref().unwrap_or_default(),
                EarlierOnPullRequest {
                    verdicts: earlier_verdicts,
                    self_review: confirmed.as_ref(),
                },
            ) {
                Ok((approved, given)) => {
                    approval_review_id = given;
                    verdict = Some(approved);
                }
                Err(error) => eprintln!("warning: Vee's approval was not updated: {error:#}"),
            }
        }
        let approvals = match verdict {
            Some(verdict) => crate::incremental::append_verdict(
                earlier_record
                    .map(|record| record.approvals)
                    .unwrap_or_default(),
                verdict,
            ),
            None => earlier_record
                .map(|record| record.approvals)
                .unwrap_or_default(),
        };
        let walkthrough = if options.describe != DescribeMode::Off {
            walkthrough_inputs(
                workspace,
                &review,
                options.describe == DescribeMode::Comment,
            )
            .map_err(|error| eprintln!("warning: the walkthrough was left out: {error:#}"))
            .ok()
        } else {
            None
        };
        if let Err(error) = publish_summary(
            root,
            host.as_ref(),
            &pull_request,
            &review,
            SummaryUpdate {
                gate,
                approvals,
                existing: summary.as_ref(),
                walkthrough: walkthrough.as_ref(),
                self_review: self_review_on
                    .then(|| (pull_request.author.clone(), confirmed.clone())),
                held_back: crate::held_back::summary_section(&held_back),
                below_confidence: thread_confidence.and_then(|threshold| {
                    crate::held_back::below_confidence_section(&below_confidence, threshold)
                }),
                stated_limits: crate::held_back::stated_limits_section(&stated_limits),
                in_base: crate::held_back::in_base_section(&in_base),
                since_last_review: since_last_review.as_ref().map(crate::review_rounds::line),
                narrow_claim,
                rounds,
            },
        ) {
            // The next review is then a full one.
            eprintln!("warning: Vee's summary comment was not updated: {error:#}");
        }
        if options.describe == DescribeMode::Body {
            if let Err(error) = write_description(
                workspace,
                host.as_ref(),
                &reference,
                &review,
                &pull_request.head_oid,
            ) {
                eprintln!("warning: the pull request's description was not updated: {error:#}");
            }
        }
        if self_review_on {
            let check = crate::self_review::check_run(
                &reference,
                &pull_request.head_oid,
                confirmed.as_ref(),
            );
            if let Err(error) = crate::self_review::publish_github_check(
                &pull_request.api_base,
                &pull_request.token_env,
                check,
            ) {
                eprintln!("warning: the self-review check was not published: {error:#}");
            }
        }
    } else if options.labels || options.approve {
        eprintln!(
            "warning: labels and approvals need the pull request's comments, which could not be read; {} gets the check",
            pull_request.provider
        );
    }
    Ok(CiRun {
        schema_version: 1,
        gate,
        review_id: review.review_id,
        pull_request,
        publication,
        review_scope,
        labels,
        approval_review_id,
        reused_review: reused,
        since_last_review,
    })
}

/// The job log's warning when the host refused to resolve or reopen `refused`
/// of Vee's threads: otherwise a fixed finding's thread stays open with
/// nothing saying why (#148). On GitHub Actions it is an annotation.
fn refused_resolution_warning(system: CiSystem, provider: &str, refused: usize) -> Option<String> {
    if refused == 0 {
        return None;
    }
    let cause = if provider == "github" {
        "GitHub resolves and reopens a review thread only for a token with `contents: write`. Give the job that permission, and the next review changes them; until then, resolve them by hand."
    } else {
        "Resolve or reopen them by hand."
    };
    let message = format!(
        "{refused} of Vee's review threads kept their state: the host refused to resolve or reopen them, so a fixed finding's thread stays open. {cause}"
    );
    Some(match system {
        CiSystem::GithubActions => format!("::warning title=Vee threads left open::{message}"),
        CiSystem::GitlabCi | CiSystem::BitbucketPipelines => format!("warning: {message}"),
    })
}

/// Store the classification an earlier run on `head_oid` recorded, so this
/// run reads it instead of asking the model again. The store is keyed by
/// snapshot and conditions, so one for another change is never read.
fn replay_classification(
    workspace: &Workspace,
    earlier: &[crate::incremental::ApprovalVerdict],
    head_oid: &str,
) -> Result<()> {
    let Some(recorded) = earlier
        .iter()
        .rev()
        .filter(|verdict| verdict.head_oid == head_oid)
        .find_map(|verdict| verdict.conditions.as_ref())
    else {
        return Ok(());
    };
    workspace
        .store()?
        .save_condition_classification(
            &recorded.snapshot_id,
            &recorded.conditions_digest,
            &serde_json::to_string(recorded)?,
        )
        .map_err(anyhow::Error::msg)
}

/// People whose approval of `head_oid` stands on the pull request.
fn owner_approvers(
    host: &dyn vee_hosting::PullRequestConversationProvider,
    reference: &vee_hosting::PullRequestRef,
    head_oid: &str,
    actor_login: &str,
) -> Result<Vec<String>> {
    let reviews = host
        .reviews(reference)
        .map_err(|error| anyhow::anyhow!("reading the pull request's reviews: {error}"))?;
    Ok(crate::approval::standing_approvers(
        &reviews,
        head_oid,
        actor_login,
    ))
}

/// Labels name the gate and the risk tier, so teams can filter and route
/// pull requests by them.
const GATE_LABEL: &str = "vee:gate:";
const RISK_LABEL: &str = "vee:risk:";
const TOPIC_LABEL: &str = "vee:topic:";

fn apply_labels(
    workspace: &Workspace,
    host: &dyn vee_hosting::PullRequestConversationProvider,
    reference: &vee_hosting::PullRequestRef,
    review_id: &str,
    gate: vee_core::GateStatus,
) -> Result<Vec<String>> {
    let gate = format!(
        "{GATE_LABEL}{}",
        match gate {
            vee_core::GateStatus::Pass => "pass",
            vee_core::GateStatus::Block => "block",
            vee_core::GateStatus::Incomplete => "incomplete",
        }
    );
    let detail = crate::operations::review_detail(workspace, review_id)?;
    let risk = detail
        .risk
        .map(|risk| format!("{RISK_LABEL}{}", risk.tier.as_str()));
    let paths: Vec<&str> = detail
        .impact
        .changed_paths
        .iter()
        .map(String::as_str)
        .collect();
    let topics: Vec<String> = crate::walkthrough::topics(&paths)
        .into_iter()
        .map(|topic| format!("{TOPIC_LABEL}{topic}"))
        .collect();
    let host_error = |error: vee_hosting::HostingError| anyhow::anyhow!("{error}");
    host.set_labels(reference, GATE_LABEL, std::slice::from_ref(&gate))
        .map_err(host_error)?;
    let risk: Vec<String> = risk.into_iter().collect();
    host.set_labels(reference, RISK_LABEL, &risk)
        .map_err(host_error)?;
    host.set_labels(reference, TOPIC_LABEL, &topics)
        .map_err(host_error)?;
    Ok(std::iter::once(gate).chain(risk).chain(topics).collect())
}

/// What Vee's summary on the pull request recorded before this run.
struct EarlierOnPullRequest<'a> {
    /// Vee's approval verdicts, oldest first.
    verdicts: &'a [crate::incremental::ApprovalVerdict],
    /// The author's self-review confirmation for the current head.
    self_review: Option<&'a crate::incremental::SelfReview>,
}

/// Decide whether `head_oid` may be approved without a person. In
/// `approval.mode: enforce`, approve it when it may, and withdraw Vee's
/// approvals of other heads, or of this one when it may not. In observe
/// mode, approve nothing and withdraw every approval Vee gave.
fn apply_approval(
    workspace: &Workspace,
    host: &dyn vee_hosting::PullRequestConversationProvider,
    reference: &vee_hosting::PullRequestRef,
    review: &crate::ReviewResult,
    head_oid: &str,
    actor_login: &str,
    earlier: EarlierOnPullRequest<'_>,
) -> Result<(crate::incremental::ApprovalVerdict, Option<String>)> {
    let EarlierOnPullRequest {
        verdicts: earlier,
        self_review,
    } = earlier;
    let review_id = review.review_id.as_str();
    let guards = workspace.effective_config(None)?.approval;
    let mut classification = None;
    if !guards.conditions.is_empty() {
        replay_classification(workspace, earlier, head_oid)?;
        // Unclassified, the conditions stage fails and a person approves.
        match crate::operations::classify_conditions(workspace, review_id) {
            Ok(classified) => classification = Some(classified),
            Err(error) => {
                eprintln!("warning: the approval conditions were not classified: {error:#}")
            }
        }
    }
    let mut eligibility = crate::operations::approval_eligibility(workspace, review_id)?;
    // Owner approval (ADR 0034) and seats (ADR 0058) need the people whose
    // approval of the head stands, which only the pull request can say.
    if guards.require_owner_approval || !guards.seats.is_empty() {
        let payload = workspace
            .store()?
            .get(review_id)
            .map_err(anyhow::Error::msg)?
            .ok_or_else(|| anyhow::anyhow!("review {review_id} was not found"))?;
        let review = crate::deserialize_review_result(&payload).map_err(anyhow::Error::msg)?;
        let approvers = owner_approvers(host, reference, head_oid, actor_login)?;
        let is_member =
            |team: &str, login: &str| host.is_team_member(reference, team, login).unwrap_or(false);
        let mut replace = |stage: crate::ApprovalStage| {
            eligibility
                .stages
                .retain(|existing| existing.id != stage.id);
            eligibility.stages.push(stage);
        };
        if guards.require_owner_approval {
            replace(crate::approval::owner_approvals_stage(
                workspace.root(),
                &review.change_set,
                &approvers,
                &is_member,
            ));
        }
        if !guards.seats.is_empty() {
            replace(crate::approval::approval_seats_stage(
                &review.change_set,
                &guards.seats,
                &approvers,
                &is_member,
            ));
        }
        eligibility.eligible = eligibility.stages.iter().all(|stage| stage.passed);
    }
    if guards.require_self_review {
        let stage = crate::approval::self_review_stage(self_review, head_oid);
        eligibility
            .stages
            .retain(|existing| existing.id != stage.id);
        eligibility.stages.push(stage);
        eligibility.eligible = eligibility.stages.iter().all(|stage| stage.passed);
    }
    let enforce = guards.enforces();
    let mut verdict = crate::incremental::ApprovalVerdict {
        head_oid: head_oid.to_owned(),
        review_id: review_id.to_owned(),
        eligible: eligibility.eligible,
        approved: false,
        rate_limited: false,
        failed_stages: eligibility
            .stages
            .iter()
            .filter(|stage| !stage.passed)
            .map(|stage| stage.id.clone())
            .collect(),
        conditions: classification,
    };
    let host_error = |error: vee_hosting::HostingError| anyhow::anyhow!("{error}");
    let standing = host.approvals(reference, actor_login).map_err(host_error)?;
    let mut current = None;
    for approval in standing {
        if enforce && eligibility.eligible && approval.commit_id == head_oid {
            current = Some(approval.id);
            continue;
        }
        let why = if !enforce {
            "Vee withdrew its approval: approval.mode is observe, so Vee approves nothing."
        } else if approval.commit_id == head_oid {
            "Vee withdrew its approval: the change no longer qualifies for approval without a person."
        } else {
            "Vee withdrew its approval: the pull request changed since Vee approved it."
        };
        host.dismiss_approval(reference, &approval.id, why)
            .map_err(host_error)?;
    }
    if !enforce || !eligibility.eligible || current.is_some() {
        verdict.approved = current.is_some();
        return Ok((verdict, current));
    }
    if let Some(limit) = guards.max_per_day {
        let now = crate::current_unix_time().map_err(anyhow::Error::msg)?;
        let given = approvals_in_last_day(host, &reference.repository, actor_login, now)?;
        if given >= limit as usize {
            verdict.rate_limited = true;
            return Ok((verdict, None));
        }
    }
    let stages = eligibility
        .stages
        .iter()
        .map(|stage| format!("- {}: {}", stage.id, stage.detail))
        .collect::<Vec<_>>()
        .join("\n");
    let body = format!(
        "Vee approves this change without a person: every approval stage passed for `{}` (review `{review_id}`).\n\n{stages}\n\nA new push withdraws this approval until Vee reviews again.",
        head_oid.chars().take(12).collect::<String>()
    );
    let given = host
        .approve(reference, head_oid, &body)
        .map_err(host_error)?;
    verdict.approved = true;
    Ok((verdict, Some(given)))
}

/// Approvals Vee gave in the 24 hours before `now`, read from the 100 most
/// recently updated pull requests. Withdrawn approvals count: they were given.
fn approvals_in_last_day(
    host: &dyn vee_hosting::PullRequestConversationProvider,
    repository: &vee_hosting::RepositoryRef,
    actor_login: &str,
    now: i64,
) -> Result<usize> {
    let since = now - 24 * 60 * 60;
    let host_error = |error: vee_hosting::HostingError| anyhow::anyhow!("{error}");
    let recent = |time: Option<&str>| {
        time.and_then(crate::pr_commands::unix_time)
            .is_some_and(|time| time >= since)
    };
    let mut given = 0;
    for pull in host
        .recent_pull_requests(repository, 100)
        .map_err(host_error)?
        .iter()
        .filter(|pull| recent(pull.updated_at.as_deref()))
    {
        let reference = vee_hosting::PullRequestRef {
            repository: repository.clone(),
            number: pull.number,
        };
        given += host
            .reviews(&reference)
            .map_err(host_error)?
            .iter()
            .filter(|review| {
                review.author.eq_ignore_ascii_case(actor_login)
                    && matches!(review.state.as_str(), "APPROVED" | "DISMISSED")
                    && recent(review.submitted_at.as_deref())
            })
            .count();
    }
    Ok(given)
}

type Conversation = (
    Box<dyn vee_hosting::PullRequestConversationProvider>,
    Vec<vee_hosting::ConversationComment>,
);

fn pull_request_ref(pull_request: &CiPullRequest) -> vee_hosting::PullRequestRef {
    vee_hosting::PullRequestRef {
        repository: vee_hosting::RepositoryRef {
            host: pull_request.host.clone(),
            full_name: pull_request.repository.clone(),
        },
        number: pull_request.number,
    }
}

/// The pull request's own title and description, without Vee's section.
fn pull_request_text(pull_request: &CiPullRequest) -> Result<crate::held_back::PullRequestText> {
    let settings = crate::work_items::HostingSettings {
        provider: pull_request.provider.clone(),
        host: pull_request.host.clone(),
        api_base: pull_request.api_base.clone(),
        token_env: pull_request.token_env.clone(),
        named_by_user: true,
    };
    let own = crate::work_items::fetch_work_item(
        &settings,
        &format!("{}#{}", pull_request.repository, pull_request.number),
    )?;
    Ok(crate::held_back::PullRequestText {
        title: own.title,
        body: crate::pr_body::authored(own.body.as_deref().unwrap_or_default()),
    })
}

/// The pull requests and issues the pull request's description links to, on
/// the same host and read with the same credential (ADR 0050).
fn linked_items(pull_request: &CiPullRequest) -> Result<Vec<vee_hosting::WorkItemSnapshot>> {
    let settings = crate::work_items::HostingSettings {
        provider: pull_request.provider.clone(),
        host: pull_request.host.clone(),
        api_base: pull_request.api_base.clone(),
        token_env: pull_request.token_env.clone(),
        named_by_user: true,
    };
    let own = crate::work_items::fetch_work_item(
        &settings,
        &format!("{}#{}", pull_request.repository, pull_request.number),
    )?;
    // Only what the author wrote: Vee's own section is never read back.
    Ok(crate::linked_context::references(
        &crate::pr_body::authored(own.body.as_deref().unwrap_or_default()),
        &pull_request.host,
        &pull_request.repository,
        pull_request.number,
    )
    .iter()
    .filter_map(|reference| {
        crate::work_items::fetch_work_item(&settings, reference)
            .map_err(|error| eprintln!("warning: {reference} could not be read: {error:#}"))
            .ok()
    })
    .collect())
}

/// The pull request's comments, and the host to answer through.
fn read_conversation(pull_request: &CiPullRequest, actor_login: &str) -> Result<Conversation> {
    let host = crate::hosting::conversation_provider(
        &pull_request.provider,
        &pull_request.api_base,
        &pull_request.token_env,
        actor_login,
    )?;
    let comments = host
        .list_conversation(&pull_request_ref(pull_request))
        .map_err(|error| anyhow::anyhow!("reading the pull request's comments: {error}"))?;
    Ok((host, comments))
}

/// Marks Vee's summary comment, which it edits on every review.
const SUMMARY_MARKER: &str = "<!-- vee:summary -->";

/// Vee's summary comment: the newest conversation comment by Vee's own
/// account that carries the marker. Anyone else's copy is ignored.
fn summary_comment(
    comments: &[vee_hosting::ConversationComment],
    actor_login: &str,
) -> Option<vee_hosting::ConversationComment> {
    comments
        .iter()
        .filter(|comment| {
            comment.kind == vee_hosting::ConversationKind::Conversation
                && !actor_login.is_empty()
                && comment.author.eq_ignore_ascii_case(actor_login)
                && comment.body.contains(SUMMARY_MARKER)
        })
        .max_by(|a, b| a.created_at.cmp(&b.created_at))
        .cloned()
}

/// The record in Vee's summary comment among `comments`.
pub(crate) fn summary_record(
    comments: &[vee_hosting::ConversationComment],
    actor_login: &str,
) -> Option<crate::incremental::ReviewRecord> {
    summary_comment(comments, actor_login)
        .and_then(|comment| crate::incremental::decode(&comment.body))
}

/// Post or update Vee's summary of `review`, with the record the next
/// review builds on.
/// What Vee's summary comment says, and the comment it replaces.
struct SummaryUpdate<'a> {
    gate: vee_core::GateStatus,
    approvals: Vec<crate::incremental::ApprovalVerdict>,
    existing: Option<&'a vee_hosting::ConversationComment>,
    walkthrough: Option<&'a WalkthroughInputs>,
    /// With `self_review: true`: the pull request's author and their
    /// confirmation for this head, if given (ADR 0059).
    self_review: Option<(Option<String>, Option<crate::incremental::SelfReview>)>,
    /// The findings held back by earlier dismissals, collapsed (#169).
    held_back: Option<String>,
    /// The findings below the base's thread confidence, collapsed (#169).
    below_confidence: Option<String>,
    /// The findings the pull request names as known limits, collapsed (#169).
    stated_limits: Option<String>,
    /// The findings the base branch has too, collapsed (#169).
    in_base: Option<String>,
    /// What changed since the last review, in one line (ADR 0082).
    since_last_review: Option<String>,
    /// Advice about a function that keeps getting findings (#169).
    narrow_claim: Option<String>,
    /// This pull request's reviews so far, for the record (ADR 0082).
    rounds: Vec<crate::review_rounds::ReviewRound>,
}

fn publish_summary(
    root: &Path,
    host: &dyn vee_hosting::PullRequestConversationProvider,
    pull_request: &CiPullRequest,
    review: &crate::ReviewResult,
    update: SummaryUpdate<'_>,
) -> Result<()> {
    let SummaryUpdate {
        gate,
        approvals,
        existing,
        walkthrough,
        self_review,
        held_back,
        below_confidence,
        stated_limits,
        in_base,
        since_last_review,
        narrow_claim,
        rounds,
    } = update;
    let self_review_section = self_review.as_ref().map(|(author, confirmed)| {
        crate::self_review::section(
            author.as_deref(),
            &pull_request.head_oid,
            confirmed.is_some(),
        )
    });
    let record = crate::incremental::ReviewRecord {
        schema_version: 1,
        repository: pull_request.repository.clone(),
        number: pull_request.number,
        head_oid: pull_request.head_oid.clone(),
        review_id: review.review_id.clone(),
        config_digest: review.effective_config_digest.clone(),
        standards_digest: review.standards_digest.clone(),
        files: crate::incremental::files_for_record(root, review).map_err(anyhow::Error::msg)?,
        findings: review
            .policy_findings
            .clone()
            .unwrap_or_else(|| review.findings.clone()),
        approvals,
        self_review: self_review.and_then(|(_, confirmed)| confirmed),
        rounds,
        vee_version: review.vee_version.clone(),
        base_oid: review.change_set.base_oid.clone(),
        reviewed_at: None,
    };
    let approval = record
        .approvals
        .last()
        .filter(|verdict| verdict.head_oid == pull_request.head_oid);
    let encoded = crate::incremental::encode(&record);
    let without = summary_text(
        review,
        gate,
        &pull_request.head_oid,
        approval,
        encoded.clone(),
        SummarySections {
            walkthrough: None,
            self_review: self_review_section.as_deref(),
            held_back: held_back.as_deref(),
            below_confidence: below_confidence.as_deref(),
            stated_limits: stated_limits.as_deref(),
            in_base: in_base.as_deref(),
            since_last_review: since_last_review.as_deref(),
            narrow_claim: narrow_claim.as_deref(),
        },
    );
    let walkthrough = walkthrough.and_then(|inputs| {
        let budget = MAX_SUMMARY_CHARS.saturating_sub(without.chars().count() + 4);
        let section = crate::walkthrough::section(
            inputs.draft.as_ref(),
            inputs.risk.as_ref(),
            &inputs.impact,
            budget,
        );
        if section.is_none() {
            eprintln!("warning: the walkthrough did not fit in the summary comment");
        }
        section
    });
    let body = match walkthrough {
        Some(section) => summary_text(
            review,
            gate,
            &pull_request.head_oid,
            approval,
            encoded,
            SummarySections {
                walkthrough: Some(&section),
                self_review: self_review_section.as_deref(),
                held_back: held_back.as_deref(),
                below_confidence: below_confidence.as_deref(),
                stated_limits: stated_limits.as_deref(),
                in_base: in_base.as_deref(),
                since_last_review: since_last_review.as_deref(),
                narrow_claim: narrow_claim.as_deref(),
            },
        ),
        None => without,
    };
    let reference = pull_request_ref(pull_request);
    match existing {
        Some(comment) => host
            .edit_comment(&reference, &comment.id, &body)
            .map_err(|error| anyhow::anyhow!("editing the summary: {error}")),
        None => host
            .reply(&reference, &vee_hosting::ReplyTarget::Conversation, &body)
            .map(|_| ())
            .map_err(|error| anyhow::anyhow!("posting the summary: {error}")),
    }
}

/// The optional sections of Vee's summary comment.
#[derive(Clone, Copy, Default)]
pub(crate) struct SummarySections<'a> {
    walkthrough: Option<&'a str>,
    self_review: Option<&'a str>,
    /// The findings held back by earlier dismissals (#169).
    held_back: Option<&'a str>,
    /// The findings below the base's thread confidence (#169).
    below_confidence: Option<&'a str>,
    /// The findings the pull request names as known limits (#169).
    stated_limits: Option<&'a str>,
    /// The findings the base branch has too (#169).
    in_base: Option<&'a str>,
    /// What changed since the last review, in one line (ADR 0082).
    pub(crate) since_last_review: Option<&'a str>,
    /// Advice about a function that keeps getting findings (#169).
    pub(crate) narrow_claim: Option<&'a str>,
}

pub(crate) fn summary_text(
    review: &crate::ReviewResult,
    gate: vee_core::GateStatus,
    head_oid: &str,
    approval: Option<&crate::incremental::ApprovalVerdict>,
    record: Option<String>,
    sections: SummarySections<'_>,
) -> String {
    let SummarySections {
        walkthrough,
        self_review,
        held_back,
        below_confidence,
        stated_limits,
        in_base,
        since_last_review,
        narrow_claim,
    } = sections;
    let short = |oid: &str| oid.chars().take(7).collect::<String>();
    let verdict = match gate {
        vee_core::GateStatus::Pass => "passed",
        vee_core::GateStatus::Block => "blocked",
        vee_core::GateStatus::Incomplete => "incomplete",
    };
    let mut text = format!(
        "**Vee** reviewed `{}`: **{verdict}**, with {} finding(s), {} blocking.",
        short(head_oid),
        review.findings.len(),
        review.gate.blocking_findings.len()
    );
    // The verdict says nothing about these files (#228).
    if let Some(files) = crate::review_scope::NotReviewed::of(review) {
        text.push_str(&format!(
            "\n\n**Not everything was reviewed.** {}.",
            files.markdown()
        ));
    }
    // Directly under the verdict, never collapsed: a right finding that lost
    // its weight must be easy to notice (#212).
    if let Some(held) = crate::cited_lines::held_section(&review.held_by_citations) {
        text.push_str("\n\n");
        text.push_str(&held);
    }
    for line in [since_last_review, narrow_claim].into_iter().flatten() {
        text.push_str("\n\n");
        text.push_str(line);
    }
    if let Some(carried) = &review.carried {
        let changed = review.change_set.files.len();
        let partial = match carried.partial_paths.len() {
            0 => String::new(),
            count => format!(", {count} more kept the parts that did not change"),
        };
        text.push_str(&format!(
            "\n\nOnly the changes since `{}` were reviewed again: {} of {changed} changed file(s) were the same as then{partial}, and {} earlier finding(s) are carried over.",
            short(&carried.from_head),
            carried.paths.len(),
            carried.findings
        ));
        if let Some(line) = crate::incremental::taken_over_markdown(review) {
            text.push_str(&format!(" {line}."));
        }
    }
    if let Some(verdict) = approval {
        text.push_str(&match (verdict.eligible, verdict.approved) {
            (true, true) => "\n\nVee approved this head: it is eligible for approval without a person.".to_owned(),
            (true, false) if verdict.rate_limited => "\n\nThis head is eligible for approval without a person, but Vee reached `approval.max_per_day` and leaves it to a person.".to_owned(),
            (true, false) => "\n\nVee would approve this head without a person. It approves nothing while `approval.mode` is `observe`.".to_owned(),
            (false, _) => format!(
                "\n\nThis head needs a person to approve it (failed: {}).",
                verdict.failed_stages.join(", ")
            ),
        });
    }
    if let Some(walkthrough) = walkthrough {
        text.push_str("\n\n");
        text.push_str(walkthrough);
    }
    if let Some(self_review) = self_review {
        text.push_str("\n\n");
        text.push_str(self_review);
    }
    for section in [held_back, below_confidence, stated_limits, in_base]
        .into_iter()
        .flatten()
    {
        text.push_str("\n\n");
        text.push_str(section);
    }
    text.push_str(
        "\n\n<sub>Vee updates this comment after each review. Comment `@vee review` to review the whole change again.</sub>\n\n",
    );
    text.push_str(SUMMARY_MARKER);
    match record {
        Some(record) => {
            text.push('\n');
            text.push_str(&record);
        }
        None => text.push_str(
            "\n<!-- vee: the review record is too large for a comment; the next review is a full one -->",
        ),
    }
    text
}

/// The dismissals and waivers people gave in comments that still stand.
fn decisions_on_pull_request(
    root: &Path,
    pull_request: &CiPullRequest,
    host: &dyn vee_hosting::PullRequestConversationProvider,
    comments: &[vee_hosting::ConversationComment],
    actor_login: &str,
) -> Result<crate::pr_commands::PullRequestDecisions> {
    let reference = pull_request_ref(pull_request);
    let waived = comments.iter().any(|comment| {
        comment.body.contains("<!-- vee:ack:") && comment.body.contains("\"waive\"")
    });
    let codeowners = if waived {
        crate::pr_commands::base_codeowners(
            root,
            &pull_request.base_oid,
            remote_fetch_auth(root, pull_request).as_ref(),
        )?
    } else {
        None
    };
    let mut authorizer = crate::pr_commands::Authorizer::new(host, &reference, codeowners);
    crate::pr_commands::pull_request_decisions(comments, actor_login, &mut authorizer)
}

/// Record the waivers given on this head, so the published gate applies them.
fn apply_waivers(
    workspace: &Workspace,
    review: &crate::ReviewResult,
    pull_request: &CiPullRequest,
    decisions: &crate::pr_commands::PullRequestDecisions,
) -> Result<()> {
    let now = crate::current_unix_time().map_err(anyhow::Error::msg)?;
    let mut store = workspace.store()?;
    for waiver in decisions
        .waivers
        .iter()
        .filter(|waiver| waiver.head_oid == pull_request.head_oid && waiver.expires_at_unix > now)
    {
        crate::operations::record_waiver(
            &mut *store,
            crate::operations::RecordedWaiver {
                fingerprint: waiver.fingerprint.clone(),
                finding: waiver.decided.clone(),
                snapshot_id: review.snapshot_id.clone(),
                reason: &waiver.reason,
                author: &waiver.author,
                provenance: "pull_request_command",
                created_at_unix: waiver.created_at_unix,
                expires_at_unix: waiver.expires_at_unix,
            },
        )?;
    }
    Ok(())
}

/// CI checks out a merge commit by default; Vee reviews and publishes the
/// pull request's own head.
fn ensure_checkout_is_head(root: &Path, pull_request: &CiPullRequest) -> Result<()> {
    let head = crate::repository_map::repository_head_oid(root).map_err(|error| {
        configuration_failure(format!("cannot read the checked-out commit: {error}"))
    })?;
    if head == pull_request.head_oid {
        return Ok(());
    }
    let hint = match pull_request.system {
        CiSystem::GithubActions => {
            "check out the head with `actions/checkout` and `ref: ${{ github.event.pull_request.head.sha }}`"
        }
        CiSystem::GitlabCi => "run in a merge request pipeline, not a merged-results pipeline",
        CiSystem::BitbucketPipelines => {
            "Bitbucket builds the pull request merged into its destination; run `git checkout --detach \"$BITBUCKET_COMMIT\"` first"
        }
    };
    Err(configuration_failure(format!(
        "the checkout is at {head}, not the pull request head {}; {hint}",
        pull_request.head_oid
    )))
}

/// Vee writes its store under `.vee/`. On a fresh CI checkout those files are
/// untracked and would make the worktree look changed, which publication
/// refuses. The local exclude file hides only untracked files, so committed
/// reviewer instructions and policy still count.
pub(crate) fn exclude_vee_runtime_files(root: &Path) -> Result<()> {
    let output = std::process::Command::new("git")
        .args(["rev-parse", "--git-path", "info/exclude"])
        .current_dir(root)
        .output()?;
    anyhow::ensure!(
        output.status.success(),
        "cannot locate the Git exclude file"
    );
    let path = root.join(String::from_utf8(output.stdout)?.trim());
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    if existing.lines().any(|line| line.trim() == "/.vee/") {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let separator = if existing.is_empty() || existing.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    std::fs::write(&path, format!("{existing}{separator}/.vee/\n"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn environment(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: BTreeMap<String, String> = pairs
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect();
        move |name| map.get(name).cloned()
    }

    #[test]
    fn github_actions_pull_requests_are_read_from_the_event_payload() {
        let directory = tempfile::tempdir().unwrap();
        let event = directory.path().join("event.json");
        std::fs::write(
            &event,
            serde_json::json!({"pull_request": {"number": 42, "base": {"sha": "a".repeat(40)}, "head": {"sha": "b".repeat(40)}}}).to_string(),
        )
        .unwrap();
        let event = event.to_string_lossy().into_owned();
        let pull_request = detect(&environment(&[
            ("GITHUB_ACTIONS", "true"),
            ("GITHUB_EVENT_NAME", "pull_request"),
            ("GITHUB_EVENT_PATH", &event),
            ("GITHUB_REPOSITORY", "octo/repo"),
            ("GITHUB_SERVER_URL", "https://git.example.com"),
            ("GITHUB_API_URL", "https://git.example.com/api/v3"),
            ("GH_TOKEN", "token"),
        ]))
        .unwrap();
        assert_eq!(
            pull_request,
            CiPullRequest {
                system: CiSystem::GithubActions,
                provider: "github".into(),
                host: "git.example.com".into(),
                api_base: "https://git.example.com/api/v3/".into(),
                repository: "octo/repo".into(),
                number: 42,
                base_oid: "a".repeat(40),
                head_oid: "b".repeat(40),
                token_env: "GH_TOKEN".into(),
                actor_login: Some("github-actions[bot]".into()),
                author: None,
                fork_safe: false,
            }
        );

        // `pull_request_target` runs with the base's secrets, so the change
        // is reviewed fork-safe (ADR 0066).
        let target = detect(&environment(&[
            ("GITHUB_ACTIONS", "true"),
            ("GITHUB_EVENT_NAME", "pull_request_target"),
            ("GITHUB_EVENT_PATH", &event),
            ("GITHUB_REPOSITORY", "octo/repo"),
            ("GH_TOKEN", "token"),
        ]))
        .unwrap();
        assert!(target.fork_safe);

        // A submitted review carries the same pull request.
        let on_review = detect(&environment(&[
            ("GITHUB_ACTIONS", "true"),
            ("GITHUB_EVENT_NAME", "pull_request_review"),
            ("GITHUB_EVENT_PATH", &event),
            ("GITHUB_REPOSITORY", "octo/repo"),
            ("GITHUB_SERVER_URL", "https://git.example.com"),
            ("GITHUB_API_URL", "https://git.example.com/api/v3"),
            ("GH_TOKEN", "token"),
        ]))
        .unwrap();
        assert_eq!(on_review.number, 42);

        let push = detect(&environment(&[
            ("GITHUB_ACTIONS", "true"),
            ("GITHUB_EVENT_NAME", "push"),
        ]))
        .unwrap_err()
        .to_string();
        assert!(push.contains("pull_request"), "{push}");
    }

    #[test]
    fn gitlab_merge_request_pipelines_are_read_from_predefined_variables() {
        let pull_request = detect(&environment(&[
            ("GITLAB_CI", "true"),
            ("CI_MERGE_REQUEST_IID", "7"),
            ("CI_SERVER_URL", "https://gitlab.example.com:8443"),
            ("CI_API_V4_URL", "https://gitlab.example.com:8443/api/v4"),
            ("CI_PROJECT_PATH", "group/project"),
            ("CI_MERGE_REQUEST_DIFF_BASE_SHA", &"a".repeat(40)),
            ("CI_COMMIT_SHA", &"c".repeat(40)),
            ("CI_MERGE_REQUEST_SOURCE_BRANCH_SHA", &"b".repeat(40)),
        ]))
        .unwrap();
        assert_eq!(pull_request.system, CiSystem::GitlabCi);
        assert_eq!(pull_request.host, "gitlab.example.com:8443");
        assert_eq!(
            pull_request.api_base,
            "https://gitlab.example.com:8443/api/v4/"
        );
        assert_eq!(pull_request.repository, "group/project");
        assert_eq!(pull_request.number, 7);
        assert_eq!(pull_request.head_oid, "b".repeat(40));
        assert_eq!(pull_request.token_env, "GL_TOKEN");

        let branch = detect(&environment(&[("GITLAB_CI", "true")]))
            .unwrap_err()
            .to_string();
        assert!(branch.contains("merge request pipeline"), "{branch}");
        assert!(detect(&environment(&[])).is_err());
    }

    #[test]
    fn bitbucket_pipelines_pull_requests_are_read_from_the_pipeline_variables() {
        let pull_request = detect(&environment(&[
            ("BITBUCKET_BUILD_NUMBER", "41"),
            ("BITBUCKET_PR_ID", "9"),
            ("BITBUCKET_REPO_FULL_NAME", "team/repo"),
            ("BITBUCKET_COMMIT", &"b".repeat(40)),
            ("BITBUCKET_PR_DESTINATION_COMMIT", "aaaaaaaaaaaa"),
        ]))
        .unwrap();
        assert_eq!(pull_request.system, CiSystem::BitbucketPipelines);
        assert_eq!(pull_request.provider, "bitbucket");
        assert_eq!(pull_request.host, "bitbucket.org");
        assert_eq!(pull_request.api_base, "https://api.bitbucket.org/2.0/");
        assert_eq!(pull_request.repository, "team/repo");
        assert_eq!(pull_request.number, 9);
        assert_eq!(pull_request.head_oid, "b".repeat(40));
        // Bitbucket names the destination by a short hash; `run` resolves it.
        assert_eq!(pull_request.base_oid, "aaaaaaaaaaaa");
        assert_eq!(pull_request.token_env, "BB_TOKEN");
        assert!(!pull_request.fork_safe);

        // A fixture API: the repository's host follows the API's.
        let fixture = detect(&environment(&[
            ("BITBUCKET_BUILD_NUMBER", "41"),
            ("BITBUCKET_PR_ID", "9"),
            ("BITBUCKET_REPO_FULL_NAME", "team/repo"),
            ("BITBUCKET_COMMIT", &"b".repeat(40)),
            ("BITBUCKET_PR_DESTINATION_COMMIT", &"a".repeat(40)),
            ("VEE_BITBUCKET_API_URL", "http://127.0.0.1:8080/2.0"),
        ]))
        .unwrap();
        assert_eq!(fixture.api_base, "http://127.0.0.1:8080/2.0/");
        assert_eq!(fixture.host, "127.0.0.1");

        for plain in [
            "http://bitbucket.example.com/2.0",
            "http://10.0.0.5/2.0",
            "ftp://127.0.0.1/2.0",
        ] {
            let error = detect(&environment(&[
                ("BITBUCKET_BUILD_NUMBER", "41"),
                ("BITBUCKET_PR_ID", "9"),
                ("BITBUCKET_REPO_FULL_NAME", "team/repo"),
                ("BITBUCKET_COMMIT", &"b".repeat(40)),
                ("BITBUCKET_PR_DESTINATION_COMMIT", &"a".repeat(40)),
                ("VEE_BITBUCKET_API_URL", plain),
            ]))
            .unwrap_err()
            .to_string();
            assert!(error.contains("https://"), "{plain}: {error}");
        }

        let branch = detect(&environment(&[("BITBUCKET_BUILD_NUMBER", "41")]))
            .unwrap_err()
            .to_string();
        assert!(branch.contains("pull-requests"), "{branch}");
    }

    #[test]
    fn a_refused_resolution_is_a_warning_in_the_job_log() {
        assert_eq!(
            refused_resolution_warning(CiSystem::GithubActions, "github", 0),
            None
        );
        // An annotation on GitHub Actions, so the run's page shows it too.
        let github = refused_resolution_warning(CiSystem::GithubActions, "github", 2).unwrap();
        assert!(github.starts_with("::warning title=Vee threads left open::"));
        assert!(github.contains("2 of Vee's review threads"));
        assert!(github.contains("`contents: write`"));
        assert!(!github.contains('\n'));
        let one = refused_resolution_warning(CiSystem::GithubActions, "github", 1).unwrap();
        assert!(one.contains("1 of Vee's review threads"));
        let elsewhere = refused_resolution_warning(CiSystem::GitlabCi, "gitlab", 1).unwrap();
        assert!(elsewhere.starts_with("warning: "));
        assert!(!elsewhere.contains("contents: write"));
    }

    #[test]
    fn vee_runtime_files_are_excluded_once_without_hiding_tracked_files() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        assert!(std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(root)
            .status()
            .unwrap()
            .success());
        exclude_vee_runtime_files(root).unwrap();
        exclude_vee_runtime_files(root).unwrap();
        let exclude = std::fs::read_to_string(root.join(".git/info/exclude")).unwrap();
        assert_eq!(exclude.matches("/.vee/").count(), 1, "{exclude}");
    }
}
