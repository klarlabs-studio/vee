//! Gitea (1.20 or later) and Forgejo adapter, over API v1 (ADR 0056).
//!
//! Context, publication, review issues, approval and webhooks for a
//! self-hosted server. A repository is `owner/repo`; the server is named by
//! its base URL, e.g. `https://git.example.com/` or one with a context path
//! such as `https://example.com/gitea/`. Publication writes one commit
//! status per check name on the head commit, one summary comment, and inline
//! comments as one review per publication, each found again on republish
//! through markers in Vee's own comments and edited in place. Gitea's API
//! cannot resolve a conversation, so a fixed finding's comment says so and
//! the thread is reported under `resolution_refused`.

use crate::bitbucket::{decode_hex, header_value};
use crate::bitbucket_data_center::{line_counts, parse_raw_diff};
use crate::{
    same_head, CheckConclusion, CheckStatus, DiffSide, FileChange, GitHostingProvider,
    HostingError, PublicationReceipt, PullRequestContextProvider, PullRequestFile, PullRequestRef,
    PullRequestReviewIssue, PullRequestReviewIssues, PullRequestSnapshot, PullRequestState,
    RepositoryRef, ReviewPublication, ReviewThread, SuggestionStyle, ThreadResolution,
    WebhookEnvelope,
};
use hmac::{Hmac, Mac};
use reqwest::{blocking::Client, header, Method, StatusCode, Url};
use serde::{de::DeserializeOwned, Deserialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, io::Read, sync::OnceLock, time::Duration};

/// The provider ID: in configuration, receipts and the webhook path.
pub const PROVIDER_ID: &str = "gitea";
const MAX_RESPONSE_BYTES: u64 = 5_242_880;
const MAX_ERROR_BYTES: u64 = 65_536;
const PAGE_SIZE: usize = 50;
const MAX_PAGES: usize = 60;
/// Gitea stores a commit status description in 255 characters.
const MAX_STATUS_TEXT: usize = 255;
const SUMMARY_MARKER: &str = "<!-- vee:summary:";
const FIXED_NOTE: &str = "**Fixed** in the latest Vee review. Gitea's API cannot resolve a conversation, so resolve it by hand.";
const RESOLUTION_REFUSED: &str =
    "Gitea's API cannot resolve a conversation; the comment says the finding is fixed";
type HmacSha256 = Hmac<Sha256>;

#[derive(Clone)]
pub struct GiteaConfig {
    /// The server's base URL, ending in `/`; `api/v1/` is joined to it.
    pub base_url: Url,
    pub token: String,
    pub webhook_secret: String,
    pub timeout: Duration,
}

impl GiteaConfig {
    /// A configuration for the server at `base_url`. HTTPS is required; plain
    /// HTTP is accepted only on loopback, for tests and local tunnels.
    pub fn new(base_url: &str, token: String) -> Result<Self, String> {
        let mut base_url = Url::parse(base_url).map_err(|error| error.to_string())?;
        let loopback = matches!(
            base_url.host_str(),
            Some("127.0.0.1" | "localhost" | "[::1]" | "::1")
        );
        if !matches!(base_url.scheme(), "https" | "http")
            || (base_url.scheme() == "http" && !loopback)
            || base_url.host_str().is_none()
            || !base_url.username().is_empty()
            || base_url.password().is_some()
            || base_url.query().is_some()
            || base_url.fragment().is_some()
            || token.trim().is_empty()
        {
            return Err(
                "Gitea needs an https:// base URL without credentials, query or fragment, and a token; HTTP is allowed only on loopback"
                    .into(),
            );
        }
        if !base_url.path().ends_with('/') {
            let path = format!("{}/", base_url.path());
            base_url.set_path(&path);
        }
        Ok(Self {
            base_url,
            token,
            webhook_secret: String::new(),
            timeout: Duration::from_secs(30),
        })
    }

    pub fn with_webhook_secret(mut self, secret: String) -> Self {
        self.webhook_secret = secret;
        self
    }
}

pub struct GiteaAdapter {
    config: GiteaConfig,
    client: Client,
    /// The token's user login, read once from `/user`.
    current_user: OnceLock<String>,
}

#[derive(Deserialize)]
struct ApiPullRequest {
    number: u64,
    title: String,
    #[serde(default)]
    body: Option<String>,
    state: String,
    #[serde(default)]
    merged: bool,
    #[serde(default)]
    html_url: Option<String>,
    base: ApiBranch,
    head: ApiBranch,
}

#[derive(Deserialize)]
struct ApiBranch {
    sha: String,
}

#[derive(Clone, Deserialize)]
struct ApiUser {
    login: String,
}

#[derive(Clone, Deserialize)]
struct ApiComment {
    id: u64,
    #[serde(default)]
    body: String,
    #[serde(default)]
    user: Option<ApiUser>,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    updated_at: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    /// Inline comments: the file and the new or old line.
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    position: Option<u64>,
    #[serde(default)]
    original_position: Option<u64>,
}

impl ApiComment {
    fn authored_by(&self, login: &str) -> bool {
        self.user
            .as_ref()
            .is_some_and(|user| user.login.eq_ignore_ascii_case(login))
    }

    /// The line an inline comment is on, and its side: the new line when
    /// there is one, otherwise the old.
    fn line(&self) -> Option<(u64, DiffSide)> {
        match (self.position, self.original_position) {
            (Some(line), _) if line > 0 => Some((line, DiffSide::New)),
            (_, Some(line)) if line > 0 => Some((line, DiffSide::Old)),
            _ => None,
        }
    }
}

#[derive(Deserialize)]
struct ApiReview {
    id: u64,
    #[serde(default)]
    user: Option<ApiUser>,
    #[serde(default)]
    state: String,
    #[serde(default)]
    commit_id: Option<String>,
    #[serde(default)]
    stale: bool,
    #[serde(default)]
    dismissed: bool,
}

impl GiteaAdapter {
    pub fn new(config: GiteaConfig) -> Result<Self, String> {
        let client = Client::builder()
            .user_agent(crate::USER_AGENT)
            .timeout(config.timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| error.to_string())?;
        Ok(Self {
            config,
            client,
            current_user: OnceLock::new(),
        })
    }

    /// The host a repository on this server is named by: the base URL's host,
    /// with its port when the URL names one.
    pub fn repository_host(&self) -> String {
        let host = self.config.base_url.host_str().unwrap_or_default();
        match self.config.base_url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_owned(),
        }
    }

    /// `owner/repo`, checked against the configured server.
    fn repository_path(&self, repository: &RepositoryRef) -> Result<String, HostingError> {
        repository
            .validate()
            .map_err(HostingError::InvalidResponse)?;
        let host = self.config.base_url.host_str().unwrap_or_default();
        if !(repository.host.eq_ignore_ascii_case(host)
            || repository
                .host
                .eq_ignore_ascii_case(&self.repository_host()))
        {
            return Err(HostingError::InvalidResponse(
                "repository host does not match the configured Gitea server".into(),
            ));
        }
        match repository.full_name.split('/').collect::<Vec<_>>()[..] {
            [owner, name] if !owner.is_empty() && !name.is_empty() => Ok(format!("{owner}/{name}")),
            _ => Err(HostingError::InvalidResponse(
                "a Gitea repository is owner/repository".into(),
            )),
        }
    }

    fn api_url(&self, path: &str) -> Url {
        let mut url = self.config.base_url.clone();
        let prefix = url.path().trim_end_matches('/').to_owned();
        url.set_path(&format!("{prefix}/api/v1/{path}"));
        url
    }

    fn repository_url(
        &self,
        repository: &RepositoryRef,
        suffix: &str,
    ) -> Result<Url, HostingError> {
        let path = self.repository_path(repository)?;
        Ok(self.api_url(&format!("repos/{path}/{suffix}")))
    }

    fn pull_url(&self, reference: &PullRequestRef, suffix: &str) -> Result<Url, HostingError> {
        reference
            .validate()
            .map_err(HostingError::InvalidResponse)?;
        self.repository_url(
            &reference.repository,
            &format!("pulls/{}{suffix}", reference.number),
        )
    }

    fn issue_url(&self, reference: &PullRequestRef, suffix: &str) -> Result<Url, HostingError> {
        reference
            .validate()
            .map_err(HostingError::InvalidResponse)?;
        self.repository_url(
            &reference.repository,
            &format!("issues/{}{suffix}", reference.number),
        )
    }

    fn send(
        &self,
        method: Method,
        url: Url,
        accept: &str,
        body: Option<serde_json::Value>,
    ) -> Result<reqwest::blocking::Response, HostingError> {
        let mut request = self
            .client
            .request(method, url)
            .header(
                header::AUTHORIZATION,
                format!("token {}", self.config.token),
            )
            .header(header::ACCEPT, accept);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request
            .send()
            .map_err(|error| HostingError::Transport(format!("requesting Gitea API: {error}")))?;
        match response.status() {
            StatusCode::OK | StatusCode::CREATED | StatusCode::NO_CONTENT => Ok(response),
            StatusCode::NOT_FOUND => Err(HostingError::NotFound),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(HostingError::Unauthorized),
            StatusCode::TOO_MANY_REQUESTS => Err(HostingError::RateLimited {
                retry_after_seconds: response
                    .headers()
                    .get(header::RETRY_AFTER)
                    .and_then(|value| value.to_str().ok())
                    .and_then(|value| value.parse().ok()),
            }),
            status => Err(HostingError::Transport(format!(
                "Gitea returned HTTP {status}{}",
                error_message(response)
                    .map(|message| format!(": {message}"))
                    .unwrap_or_default()
            ))),
        }
    }

    fn get<T: DeserializeOwned>(&self, url: Url) -> Result<T, HostingError> {
        json(self.send(Method::GET, url, "application/json", None)?)
    }

    fn write<T: DeserializeOwned>(
        &self,
        method: Method,
        url: Url,
        body: serde_json::Value,
    ) -> Result<T, HostingError> {
        json(self.send(method, url, "application/json", Some(body))?)
    }

    /// Every page of a list, up to the page bound. The flag says whether the
    /// last page was reached; bodies are bounded in aggregate.
    fn paged<T: DeserializeOwned>(&self, base: &Url) -> Result<(Vec<T>, bool), HostingError> {
        let mut values = Vec::new();
        let mut aggregate_bytes = 0_u64;
        for page in 1..=MAX_PAGES {
            let mut url = base.clone();
            url.query_pairs_mut()
                .append_pair("page", &page.to_string())
                .append_pair("limit", &PAGE_SIZE.to_string());
            let bytes = bounded_body(
                self.send(Method::GET, url, "application/json", None)?,
                "response",
            )?;
            aggregate_bytes = aggregate_bytes.saturating_add(bytes.len() as u64);
            if aggregate_bytes > MAX_RESPONSE_BYTES {
                return Err(HostingError::InvalidResponse(
                    "Gitea pages exceed the 5 MiB aggregate response limit".into(),
                ));
            }
            let items: Vec<T> = parse(&bytes)?;
            let count = items.len();
            values.extend(items);
            if count < PAGE_SIZE {
                return Ok((values, true));
            }
        }
        Ok((values, false))
    }

    fn fetch_pull_request(
        &self,
        reference: &PullRequestRef,
    ) -> Result<ApiPullRequest, HostingError> {
        let pull_request: ApiPullRequest = self.get(self.pull_url(reference, "")?)?;
        if pull_request.number != reference.number {
            return Err(HostingError::InvalidResponse(
                "Gitea returned a different pull request".into(),
            ));
        }
        Ok(pull_request)
    }

    fn snapshot(
        reference: &PullRequestRef,
        pull_request: &ApiPullRequest,
    ) -> Result<PullRequestSnapshot, HostingError> {
        let base_oid = full_hash(&pull_request.base.sha)?;
        let head_oid = full_hash(&pull_request.head.sha)?;
        let state = match (pull_request.state.as_str(), pull_request.merged) {
            (_, true) => PullRequestState::Merged,
            ("open", false) => PullRequestState::Open,
            _ => PullRequestState::Closed,
        };
        Ok(PullRequestSnapshot {
            pull_request: reference.clone(),
            revision: format!("{base_oid}:{head_oid}"),
            base_oid,
            head_oid,
            title: pull_request.title.clone(),
            body: pull_request.body.clone().filter(|body| !body.is_empty()),
            state,
        })
    }

    /// The login the token acts as.
    fn current_user(&self) -> Result<String, HostingError> {
        if let Some(login) = self.current_user.get() {
            return Ok(login.clone());
        }
        let user: ApiUser = self.get(self.api_url("user"))?;
        if user.login.trim().is_empty() {
            return Err(HostingError::InvalidResponse(
                "Gitea did not name the token's user".into(),
            ));
        }
        Ok(self.current_user.get_or_init(|| user.login).clone())
    }

    /// The pull request's conversation comments. Gitea returns them all in
    /// one bounded response.
    fn issue_comments(&self, reference: &PullRequestRef) -> Result<Vec<ApiComment>, HostingError> {
        self.get(self.issue_url(reference, "/comments")?)
    }

    fn reviews(&self, reference: &PullRequestRef) -> Result<(Vec<ApiReview>, bool), HostingError> {
        self.paged(&self.pull_url(reference, "/reviews")?)
    }

    /// Every inline comment of every review, and whether all reviews were read.
    fn review_comments(
        &self,
        reference: &PullRequestRef,
    ) -> Result<(Vec<ApiComment>, bool), HostingError> {
        let (reviews, complete) = self.reviews(reference)?;
        let mut comments = Vec::new();
        let mut total_bytes = 0_usize;
        for review in reviews {
            let page: Vec<ApiComment> =
                self.get(self.pull_url(reference, &format!("/reviews/{}/comments", review.id))?)?;
            total_bytes = page.iter().fold(total_bytes, |total, comment| {
                total.saturating_add(comment.body.len())
            });
            if total_bytes > MAX_RESPONSE_BYTES as usize {
                return Err(HostingError::InvalidResponse(
                    "Gitea review comments exceed the aggregate response limit".into(),
                ));
            }
            comments.extend(page);
        }
        Ok((comments, complete))
    }

    fn post_status(
        &self,
        publication: &ReviewPublication,
        head_oid: &str,
        target_url: Option<&str>,
    ) -> Result<(), HostingError> {
        let state = status_state(publication.check.status, publication.check.conclusion)?;
        let mut body = serde_json::json!({
            "state": state,
            "context": truncate_chars(&publication.check.name, MAX_STATUS_TEXT),
            "description": truncate_chars(&publication.check.summary, MAX_STATUS_TEXT),
        });
        if let Some(url) = target_url {
            body["target_url"] = url.into();
        }
        let url = self.repository_url(
            &publication.pull_request.repository,
            &format!("statuses/{head_oid}"),
        )?;
        self.send(Method::POST, url, "application/json", Some(body))?;
        Ok(())
    }

    fn edit_comment(
        &self,
        reference: &PullRequestRef,
        id: u64,
        text: &str,
    ) -> Result<(), HostingError> {
        let url = self.repository_url(&reference.repository, &format!("issues/comments/{id}"))?;
        self.send(
            Method::PATCH,
            url,
            "application/json",
            Some(serde_json::json!({ "body": text })),
        )?;
        Ok(())
    }

    /// One summary comment per check name, kept current on republish.
    fn sync_summary(
        &self,
        publication: &ReviewPublication,
        own: &[ApiComment],
    ) -> Result<(), HostingError> {
        if publication.check.status != CheckStatus::Completed {
            return Ok(());
        }
        let marker = format!(
            "{SUMMARY_MARKER}{} -->",
            status_key(&publication.check.name)
        );
        let text = format!(
            "**{}**\n\n{}\n\n{marker}\n<!-- vee:idempotency:{} -->",
            neutralize_markers(&publication.check.title),
            neutralize_markers(&publication.check.summary),
            publication.check.idempotency_key
        );
        match own.iter().find(|comment| comment.body.contains(&marker)) {
            Some(comment) if comment.body == text => Ok(()),
            Some(comment) => self.edit_comment(&publication.pull_request, comment.id, &text),
            None => {
                let _: ApiComment = self.write(
                    Method::POST,
                    self.issue_url(&publication.pull_request, "/comments")?,
                    serde_json::json!({ "body": text }),
                )?;
                Ok(())
            }
        }
    }

    /// Post the new findings as one review and return their comments' IDs
    /// by fingerprint.
    fn post_review(
        &self,
        reference: &PullRequestRef,
        head_oid: &str,
        threads: &[(&ReviewThread, String)],
    ) -> Result<BTreeMap<String, String>, HostingError> {
        if threads.is_empty() {
            return Ok(BTreeMap::new());
        }
        let comments = threads
            .iter()
            .map(|(thread, text)| {
                let (new, old) = match thread.side {
                    DiffSide::New => (thread.line, 0),
                    DiffSide::Old => (0, thread.line),
                };
                serde_json::json!({
                    "path": thread.path, "body": text,
                    "new_position": new, "old_position": old,
                })
            })
            .collect::<Vec<_>>();
        let review: ApiReview = self.write(
            Method::POST,
            self.pull_url(reference, "/reviews")?,
            serde_json::json!({
                "event": "COMMENT", "body": "", "commit_id": head_oid, "comments": comments,
            }),
        )?;
        let posted: Vec<ApiComment> =
            self.get(self.pull_url(reference, &format!("/reviews/{}/comments", review.id))?)?;
        Ok(threads
            .iter()
            .filter_map(|(thread, _)| {
                let marker = fingerprint_marker(&thread.fingerprint);
                posted
                    .iter()
                    .find(|comment| comment.body.contains(&marker))
                    .map(|comment| (thread.fingerprint.clone(), comment.id.to_string()))
            })
            .collect())
    }

    fn webhook_pull_request(&self, payload: &serde_json::Value) -> Option<PullRequestRef> {
        let number = payload
            .pointer("/pull_request/number")
            .or_else(|| payload.get("number"))?
            .as_u64()?;
        let full_name = payload.pointer("/repository/full_name")?.as_str()?;
        Some(PullRequestRef {
            repository: RepositoryRef {
                host: self.repository_host(),
                full_name: full_name.to_owned(),
            },
            number,
        })
    }

    fn verify_signature(
        &self,
        headers: &BTreeMap<String, String>,
        body: &[u8],
    ) -> Result<(), HostingError> {
        if self.config.webhook_secret.is_empty() {
            return Err(HostingError::InvalidResponse(
                "Gitea webhook secret is not configured".into(),
            ));
        }
        let invalid = || HostingError::InvalidResponse("invalid Gitea webhook signature".into());
        let signature = header_value(headers, "x-gitea-signature")
            .or_else(|| header_value(headers, "x-forgejo-signature"))
            .ok_or_else(|| {
                HostingError::InvalidResponse("missing Gitea webhook signature".into())
            })?;
        if signature.len() != 64 {
            return Err(invalid());
        }
        let supplied = decode_hex(signature).ok_or_else(invalid)?;
        let mut mac = HmacSha256::new_from_slice(self.config.webhook_secret.as_bytes())
            .map_err(|_| invalid())?;
        mac.update(body);
        mac.verify_slice(&supplied).map_err(|_| {
            HostingError::InvalidResponse("Gitea webhook signature verification failed".into())
        })
    }

    /// Vee's own approvals that still count: not dismissed.
    fn own_approvals(
        &self,
        reference: &PullRequestRef,
        user: &str,
    ) -> Result<Vec<ApiReview>, HostingError> {
        let (reviews, _) = self.reviews(reference)?;
        Ok(reviews
            .into_iter()
            .filter(|review| {
                review.state == "APPROVED"
                    && !review.dismissed
                    && review
                        .user
                        .as_ref()
                        .is_some_and(|author| author.login.eq_ignore_ascii_case(user))
            })
            .collect())
    }

    fn review_issue(comment: ApiComment) -> PullRequestReviewIssue {
        let line = comment.line();
        PullRequestReviewIssue {
            external_id: comment.id.to_string(),
            author: comment.user.map(|user| user.login),
            body: comment.body,
            path: comment.path.filter(|path| !path.is_empty()),
            line: line.map(|(line, _)| line),
            side: line.map(|(_, side)| side),
            source_url: comment.html_url,
            created_at: comment.created_at,
            updated_at: comment.updated_at,
            classification: "untrusted_external_review".into(),
        }
    }
}

impl PullRequestContextProvider for GiteaAdapter {
    fn context_provider_id(&self) -> &'static str {
        PROVIDER_ID
    }

    fn get_pull_request_context(
        &self,
        reference: &PullRequestRef,
    ) -> Result<PullRequestSnapshot, HostingError> {
        let pull_request = self.fetch_pull_request(reference)?;
        Self::snapshot(reference, &pull_request)
    }

    fn list_pull_request_context_files(
        &self,
        reference: &PullRequestRef,
        expected_revision: &str,
    ) -> Result<Vec<PullRequestFile>, HostingError> {
        #[derive(Deserialize)]
        struct ApiFile {
            filename: String,
            #[serde(default)]
            previous_filename: Option<String>,
            #[serde(default)]
            status: String,
            #[serde(default)]
            additions: u64,
            #[serde(default)]
            deletions: u64,
        }

        let current = self.get_pull_request_context(reference)?;
        if current.revision != expected_revision {
            return Err(HostingError::StaleRevision {
                expected: expected_revision.into(),
                actual: current.revision,
            });
        }
        let (files, complete): (Vec<ApiFile>, bool) =
            self.paged(&self.pull_url(reference, "/files")?)?;
        if !complete {
            return Err(HostingError::InvalidResponse(
                "Gitea changed files exceed the 3000-file context bound".into(),
            ));
        }
        let diff = String::from_utf8(bounded_body(
            self.send(
                Method::GET,
                self.pull_url(reference, ".diff")?,
                "text/plain",
                None,
            )?,
            "diff",
        )?)
        .map_err(|_| HostingError::InvalidResponse("Gitea diff is not UTF-8".into()))?;
        let patches = parse_raw_diff(&diff);
        Ok(files
            .into_iter()
            .map(|file| {
                let patch = patches.get(&file.filename).cloned();
                let (additions, deletions) = patch
                    .as_deref()
                    .map(line_counts)
                    .unwrap_or((file.additions, file.deletions));
                PullRequestFile {
                    change: match file.status.as_str() {
                        "added" => FileChange::Added,
                        "deleted" | "removed" => FileChange::Deleted,
                        "renamed" => FileChange::Renamed,
                        "copied" => FileChange::Copied,
                        _ => FileChange::Modified,
                    },
                    previous_path: file
                        .previous_filename
                        .filter(|previous| !previous.is_empty() && previous != &file.filename),
                    path: file.filename,
                    patch,
                    additions,
                    deletions,
                }
            })
            .collect())
    }
}

impl crate::PullRequestReviewIssuesProvider for GiteaAdapter {
    fn list_pull_request_review_issues(
        &self,
        reference: &PullRequestRef,
    ) -> Result<PullRequestReviewIssues, HostingError> {
        let before = self.get_pull_request_context(reference)?;
        let conversation = self.issue_comments(reference)?;
        let (inline, complete) = self.review_comments(reference)?;
        let mut issues = BTreeMap::new();
        let mut total_bytes = 0_usize;
        for comment in conversation.into_iter().chain(inline) {
            total_bytes = total_bytes.saturating_add(comment.body.len());
            if total_bytes > MAX_RESPONSE_BYTES as usize {
                return Err(HostingError::InvalidResponse(
                    "Gitea review issue bodies exceed the aggregate response limit".into(),
                ));
            }
            issues.insert(comment.id, Self::review_issue(comment));
        }
        let after = self.get_pull_request_context(reference)?;
        if before.revision != after.revision {
            return Err(HostingError::StaleRevision {
                expected: before.revision,
                actual: after.revision,
            });
        }
        Ok(PullRequestReviewIssues {
            schema_version: 1,
            provider: PROVIDER_ID.into(),
            pull_request: reference.clone(),
            revision: before.revision,
            complete,
            gate_eligible: false,
            issues: issues.into_values().collect(),
        })
    }
}

impl GitHostingProvider for GiteaAdapter {
    fn provider_id(&self) -> &'static str {
        PROVIDER_ID
    }

    fn get_pull_request(
        &self,
        reference: &PullRequestRef,
    ) -> Result<PullRequestSnapshot, HostingError> {
        self.get_pull_request_context(reference)
    }

    fn list_changed_files(
        &self,
        reference: &PullRequestRef,
        expected_revision: &str,
    ) -> Result<Vec<PullRequestFile>, HostingError> {
        self.list_pull_request_context_files(reference, expected_revision)
    }

    fn publish_review(
        &self,
        publication: ReviewPublication,
    ) -> Result<PublicationReceipt, HostingError> {
        publication
            .validate()
            .map_err(HostingError::InvalidResponse)?;
        let reference = &publication.pull_request;
        let pull_request = self.fetch_pull_request(reference)?;
        let current = Self::snapshot(reference, &pull_request)?;
        if current.revision != publication.expected_revision {
            return Err(HostingError::StaleRevision {
                expected: publication.expected_revision,
                actual: current.revision,
            });
        }
        if current.state != PullRequestState::Open {
            return Err(HostingError::InvalidResponse(
                "cannot publish to a closed Gitea pull request".into(),
            ));
        }
        let user = self.current_user()?;
        // Read everything Vee wrote before writing anything, so an
        // incomplete read cannot lead to a duplicate.
        let own_conversation: Vec<ApiComment> = self
            .issue_comments(reference)?
            .into_iter()
            .filter(|comment| comment.authored_by(&user))
            .collect();
        let (inline, complete) = self.review_comments(reference)?;
        if !complete {
            return Err(HostingError::InvalidResponse(
                "pull request reviews exceed the 3000-review API bound".into(),
            ));
        }
        let own_inline: Vec<ApiComment> = inline
            .into_iter()
            .filter(|comment| comment.authored_by(&user) && comment.path.is_some())
            .collect();

        self.post_status(
            &publication,
            &current.head_oid,
            pull_request.html_url.as_deref(),
        )?;
        self.sync_summary(&publication, &own_conversation)?;

        let mut thread_ids = BTreeMap::new();
        let mut resolution_refused = BTreeMap::new();
        let mut new_threads = Vec::new();
        for thread in &publication.threads {
            let marker = fingerprint_marker(&thread.fingerprint);
            let resolved = thread.resolution == ThreadResolution::Resolved;
            let mut text = format!(
                "{}\n\n{marker}\n<!-- vee:idempotency:{} -->",
                neutralize_markers(&thread.body_with_suggestion(SuggestionStyle::Diff)),
                thread.idempotency_key
            );
            if resolved {
                text = format!("{FIXED_NOTE}\n\n{text}");
            }
            match own_inline
                .iter()
                .find(|comment| comment.body.contains(&marker))
            {
                Some(comment) => {
                    if comment.body != text {
                        self.edit_comment(reference, comment.id, &text)?;
                    }
                    thread_ids.insert(thread.fingerprint.clone(), comment.id.to_string());
                    if resolved {
                        resolution_refused
                            .insert(thread.fingerprint.clone(), RESOLUTION_REFUSED.into());
                    }
                }
                // Never created only to be resolved.
                None if resolved => {}
                None => new_threads.push((thread, text)),
            }
        }
        thread_ids.extend(self.post_review(reference, &current.head_oid, &new_threads)?);
        Ok(PublicationReceipt {
            provider_check_id: truncate_chars(&publication.check.name, MAX_STATUS_TEXT),
            thread_ids,
            resolution_refused,
            resulting_revision: publication.expected_revision,
            warnings: Vec::new(),
        })
    }

    fn verify_webhook(
        &self,
        headers: &BTreeMap<String, String>,
        body: &[u8],
    ) -> Result<WebhookEnvelope, HostingError> {
        self.verify_signature(headers, body)?;
        let event = header_value(headers, "x-gitea-event")
            .or_else(|| header_value(headers, "x-forgejo-event"))
            .ok_or_else(|| HostingError::InvalidResponse("missing Gitea event header".into()))?;
        let event_id = header_value(headers, "x-gitea-delivery")
            .or_else(|| header_value(headers, "x-forgejo-delivery"))
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("sha256:{}", hex_digest(body)));
        let payload: serde_json::Value = serde_json::from_slice(body).map_err(|error| {
            HostingError::InvalidResponse(format!("invalid Gitea webhook JSON: {error}"))
        })?;
        let commit = |pointer: &str| {
            payload
                .pointer(pointer)
                .and_then(serde_json::Value::as_str)
                .map(str::to_ascii_lowercase)
        };
        let (event_type, action) = webhook_action(event, &payload);
        let is_pull_request = event_type == "pull_request";
        let envelope = WebhookEnvelope {
            provider: PROVIDER_ID.into(),
            event_id,
            event_type: event_type.into(),
            delivery_attempt: 1,
            pull_request: self.webhook_pull_request(&payload),
            action: action.map(str::to_owned),
            base_oid: is_pull_request
                .then(|| commit("/pull_request/base/sha"))
                .flatten(),
            head_oid: is_pull_request
                .then(|| commit("/pull_request/head/sha"))
                .flatten(),
            signature_verified: true,
        };
        envelope.validate().map_err(HostingError::InvalidResponse)?;
        Ok(envelope)
    }
}

/// The event type and action of a Gitea event. A push to the source branch
/// (`synchronized`) is a `synchronize`; label, assignee and milestone
/// changes are acknowledged without a review.
fn webhook_action(
    event: &str,
    payload: &serde_json::Value,
) -> (&'static str, Option<&'static str>) {
    let action = payload["action"].as_str().unwrap_or_default();
    match event {
        "pull_request" => (
            "pull_request",
            match action {
                "opened" => Some("opened"),
                "reopened" => Some("reopened"),
                "synchronized" => Some("synchronize"),
                "closed" => Some("closed"),
                "edited" => Some("edited"),
                _ => None,
            },
        ),
        "pull_request_comment" | "pull_request_review_comment" => ("pull_request_comment", None),
        "issue_comment" if payload["is_pull"] == true => ("pull_request_comment", None),
        event if event.starts_with("pull_request") => ("pull_request", None),
        _ => ("other", None),
    }
}

/// Vee's own approval: an `APPROVED` review at the checked head, withdrawn
/// by dismissing it, which needs a user who may dismiss reviews.
impl crate::PullRequestApprovalProvider for GiteaAdapter {
    fn own_approval_stands(&self, reference: &PullRequestRef) -> Result<bool, HostingError> {
        let user = self.current_user()?;
        let pull_request = self.fetch_pull_request(reference)?;
        let current = Self::snapshot(reference, &pull_request)?;
        Ok(self.own_approvals(reference, &user)?.iter().any(|review| {
            !review.stale
                && review
                    .commit_id
                    .as_deref()
                    .is_some_and(|commit| same_head(commit, &current.head_oid))
        }))
    }

    fn approve_head(
        &self,
        reference: &PullRequestRef,
        head_oid: &str,
        message: &str,
    ) -> Result<(), HostingError> {
        let pull_request = self.fetch_pull_request(reference)?;
        let current = Self::snapshot(reference, &pull_request)?;
        if current.state != PullRequestState::Open || !same_head(&current.head_oid, head_oid) {
            return Err(HostingError::StaleRevision {
                expected: head_oid.to_owned(),
                actual: current.head_oid,
            });
        }
        // The commit ID makes the approval apply to the head Vee checked.
        let _: ApiReview = self.write(
            Method::POST,
            self.pull_url(reference, "/reviews")?,
            serde_json::json!({
                "event": "APPROVED", "body": message, "commit_id": current.head_oid,
            }),
        )?;
        Ok(())
    }

    fn withdraw_approval(
        &self,
        reference: &PullRequestRef,
        message: &str,
    ) -> Result<(), HostingError> {
        let user = self.current_user()?;
        for review in self.own_approvals(reference, &user)? {
            let url = self.pull_url(reference, &format!("/reviews/{}/dismissals", review.id))?;
            match self.send(
                Method::POST,
                url,
                "application/json",
                Some(serde_json::json!({ "message": message })),
            ) {
                Ok(_) | Err(HostingError::NotFound) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}

fn status_state(
    status: CheckStatus,
    conclusion: Option<CheckConclusion>,
) -> Result<&'static str, HostingError> {
    Ok(match (status, conclusion) {
        (CheckStatus::Queued | CheckStatus::InProgress, _) => "pending",
        (_, Some(CheckConclusion::Success)) => "success",
        // A neutral check must never read as a success.
        (_, Some(CheckConclusion::Neutral)) => "warning",
        (_, Some(CheckConclusion::Failure | CheckConclusion::ActionRequired)) => "failure",
        (_, Some(CheckConclusion::Cancelled | CheckConclusion::TimedOut)) => "error",
        (_, None) => {
            return Err(HostingError::InvalidResponse(
                "a completed Gitea status requires a conclusion".into(),
            ))
        }
    })
}

/// The summary marker's key per check name: `vee` for "Vee".
fn status_key(name: &str) -> String {
    let slug = name
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .split('-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if slug.is_empty() {
        format!("vee-{}", &hex_digest(name.as_bytes())[..16])
    } else {
        truncate_chars(&slug, MAX_STATUS_TEXT)
    }
}

fn fingerprint_marker(fingerprint: &str) -> String {
    format!("<!-- vee:fingerprint:{fingerprint} -->")
}

/// Text from findings or checks cannot carry a marker of its own, so no
/// comment can claim another finding's thread.
fn neutralize_markers(text: &str) -> String {
    text.replace("<!-- vee:", "&lt;!-- vee:")
}

fn truncate_chars(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

fn hex_digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// A commit hash as Vee compares it: full length, lowercase.
fn full_hash(hash: &str) -> Result<String, HostingError> {
    let hash = hash.to_ascii_lowercase();
    if !matches!(hash.len(), 40 | 64) || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(HostingError::InvalidResponse(
            "Gitea returned an invalid commit hash".into(),
        ));
    }
    Ok(hash)
}

fn json<T: DeserializeOwned>(response: reqwest::blocking::Response) -> Result<T, HostingError> {
    parse(&bounded_body(response, "response")?)
}

fn parse<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, HostingError> {
    serde_json::from_slice(bytes)
        .map_err(|error| HostingError::InvalidResponse(format!("invalid Gitea JSON: {error}")))
}

fn bounded_body(
    response: reqwest::blocking::Response,
    what: &str,
) -> Result<Vec<u8>, HostingError> {
    let too_large =
        || HostingError::InvalidResponse(format!("Gitea {what} exceeds the 5 MiB limit"));
    if response
        .content_length()
        .is_some_and(|size| size > MAX_RESPONSE_BYTES)
    {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    response
        .take(MAX_RESPONSE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| HostingError::InvalidResponse(format!("reading Gitea {what}: {error}")))?;
    if bytes.len() as u64 > MAX_RESPONSE_BYTES {
        return Err(too_large());
    }
    Ok(bytes)
}

/// The message of a rejected request, bounded and printable.
fn error_message(response: reqwest::blocking::Response) -> Option<String> {
    #[derive(Deserialize)]
    struct Error {
        message: String,
    }
    let mut bytes = Vec::new();
    response
        .take(MAX_ERROR_BYTES)
        .read_to_end(&mut bytes)
        .ok()?;
    let error: Error = serde_json::from_slice(&bytes).ok()?;
    let clean = error
        .message
        .chars()
        .filter(|character| !character.is_control())
        .take(300)
        .collect::<String>();
    (!clean.trim().is_empty()).then_some(clean)
}
