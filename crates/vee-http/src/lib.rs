pub mod tls;

use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, Path as RoutePath, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde::{Deserialize, Serialize};
use std::{net::SocketAddr, path::PathBuf, sync::Arc};
use vee_application::local_analytics::LocalAnalytics;
use vee_application::operations::{
    self, RepositoryConfigView, ReviewDetail, ScopeRequest, Workspace,
};
use vee_application::ReviewResult;
use vee_core::{FindingRecord, FindingStatus, ReviewSummary, Severity};
use vee_store_sqlite::SqliteRepositoryStores;

const INDEX_HTML: &str = include_str!(concat!(env!("OUT_DIR"), "/index.html"));
const APP_JS: &str = include_str!(concat!(env!("OUT_DIR"), "/app.js"));
const APP_CSS: &str = include_str!(concat!(env!("OUT_DIR"), "/app.css"));
const MAX_WEBHOOK_BODY_BYTES: usize = 1024 * 1024;

#[derive(Clone)]
struct AppState {
    workspace: Workspace,
    origin: String,
    auth_token: Option<Arc<str>>,
    webhook: Option<Arc<WebhookState>>,
    reviews_in_progress: ReviewsInProgress,
}

/// Reviews this server is running, keyed by a per-process run number.
#[derive(Clone, Default)]
struct ReviewsInProgress {
    next_run: Arc<std::sync::atomic::AtomicU64>,
    runs: Arc<std::sync::Mutex<std::collections::BTreeMap<u64, ReviewInProgress>>>,
}

struct ReviewInProgress {
    progress_token: Option<String>,
    started: std::time::Instant,
    progress: vee_application::ReviewProgress,
}

impl ReviewsInProgress {
    fn lock(&self) -> std::sync::MutexGuard<'_, std::collections::BTreeMap<u64, ReviewInProgress>> {
        self.runs
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// Register a run; it is removed when the returned guard drops, however
    /// the review ends.
    fn start(&self, progress_token: Option<String>) -> ReviewProgressReporter {
        let run = self
            .next_run
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.lock().insert(
            run,
            ReviewInProgress {
                progress_token,
                started: std::time::Instant::now(),
                progress: Default::default(),
            },
        );
        ReviewProgressReporter {
            reviews: self.clone(),
            run,
        }
    }

    /// Running reviews, oldest first.
    fn views(&self) -> Vec<ReviewProgressView> {
        self.lock()
            .values()
            .map(|review| ReviewProgressView {
                progress_token: review.progress_token.clone(),
                phase: if review.progress.reviewers.is_empty() {
                    "preparing"
                } else {
                    "reviewing"
                },
                elapsed_ms: u64::try_from(review.started.elapsed().as_millis()).unwrap_or(u64::MAX),
                reviewers: review.progress.reviewers.clone(),
            })
            .collect()
    }
}

struct ReviewProgressReporter {
    reviews: ReviewsInProgress,
    run: u64,
}

impl vee_application::ReviewProgressSink for ReviewProgressReporter {
    fn report(&self, progress: &vee_application::ReviewProgress) {
        if let Some(entry) = self.reviews.lock().get_mut(&self.run) {
            entry.progress = progress.clone();
        }
    }
}

impl Drop for ReviewProgressReporter {
    fn drop(&mut self) {
        self.reviews.lock().remove(&self.run);
    }
}

/// `review-progress-v1`: live progress of the reviews this server is running.
#[derive(Serialize)]
struct ReviewProgressList {
    schema_version: u32,
    reviews: Vec<ReviewProgressView>,
}

#[derive(Serialize)]
struct ReviewProgressView {
    /// The `progress_token` the review request carried, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    progress_token: Option<String>,
    /// `preparing` until providers start, then `reviewing`.
    phase: &'static str,
    elapsed_ms: u64,
    reviewers: Vec<vee_application::ReviewerProgress>,
}

async fn review_progress(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<ReviewProgressList>, ApiError> {
    check_origin(&headers, &state.origin, state.auth_token.as_deref())?;
    let reviews = state.reviews_in_progress.views();
    Ok(Json(ReviewProgressList {
        schema_version: 1,
        reviews,
    }))
}

struct WebhookState {
    provider: Arc<dyn vee_hosting::GitHostingProvider>,
    handler: Arc<dyn WebhookEventHandler>,
}

/// Application-owned action for a successfully verified hosting event. The
/// HTTP layer handles signature checks, durable delivery leases, retries, and
/// acknowledgements; product-specific event actions stay outside transport.
/// Implementations must tolerate retry and overlapping execution of the same
/// delivery: a lease can expire during a long-running synchronous handler, and
/// only the current lease token can commit the durable receipt.
pub trait WebhookEventHandler: Send + Sync + 'static {
    fn handle(&self, event: &vee_hosting::WebhookEnvelope) -> Result<(), String>;
}

impl<F> WebhookEventHandler for F
where
    F: Fn(&vee_hosting::WebhookEnvelope) -> Result<(), String> + Send + Sync + 'static,
{
    fn handle(&self, event: &vee_hosting::WebhookEnvelope) -> Result<(), String> {
        self(event)
    }
}

#[derive(Debug, Serialize)]
struct ApiError {
    error: String,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = if self.error == "authentication required" {
            StatusCode::UNAUTHORIZED
        } else {
            StatusCode::BAD_REQUEST
        };
        (
            status,
            [(header::WWW_AUTHENTICATE, "Bearer realm=\"Vee UI\"")],
            Json(self),
        )
            .into_response()
    }
}

#[derive(Serialize)]
struct Health {
    status: &'static str,
    repository: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewRequest {
    #[serde(default = "default_scope")]
    scope: String,
    #[serde(default)]
    base: Option<String>,
    #[serde(default)]
    reviewer_ids: Vec<String>,
    #[serde(default)]
    policy_profile: Option<String>,
    #[serde(default)]
    effort: Option<vee_core::EffortSetting>,
    /// Client-chosen label echoed by `GET /api/reviews/progress`, so a page
    /// can find its own run among reviews started elsewhere.
    #[serde(default)]
    progress_token: Option<String>,
}

const MAX_PROGRESS_TOKEN_BYTES: usize = 64;

fn valid_progress_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= MAX_PROGRESS_TOKEN_BYTES
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

#[derive(Deserialize)]
struct FindingQuery {
    review_id: Option<String>,
    severity: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfigUpdate {
    config: serde_json::Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FindingStatusUpdate {
    status: String,
    reason: String,
}

fn default_scope() -> String {
    "base".into()
}

/// Run a blocking operation off the async runtime.
async fn blocking<T, F>(operation: F) -> Result<T, ApiError>
where
    T: Send + 'static,
    F: FnOnce() -> anyhow::Result<T> + Send + 'static,
{
    tokio::task::spawn_blocking(operation)
        .await
        .map_err(|error| api_error(format!("worker failed: {error}")))?
        .map_err(operation_error)
}

fn operation_error(error: anyhow::Error) -> ApiError {
    ApiError {
        error: format!("{error:#}"),
    }
}

fn check_origin(
    headers: &HeaderMap,
    expected: &str,
    auth_token: Option<&str>,
) -> Result<(), ApiError> {
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| ApiError {
            error: "request host is missing or invalid".into(),
        })?;
    let expected_authority = expected.strip_prefix("http://").unwrap_or(expected);
    if !authority_matches(host, expected_authority) {
        return Err(ApiError {
            error: "request host does not match the local UI origin".into(),
        });
    }
    if let Some(expected_token) = auth_token {
        let authorized = headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .is_some_and(|candidate| {
                constant_time_token_eq(candidate.as_bytes(), expected_token.as_bytes())
            });
        if !authorized {
            return Err(ApiError {
                error: "authentication required".into(),
            });
        }
    }
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        let origin_uri = origin.parse::<axum::http::Uri>().ok();
        let expected_uri = expected.parse::<axum::http::Uri>().ok();
        if !origin_uri
            .zip(expected_uri)
            .is_some_and(|(origin, expected)| {
                origin.scheme_str() == expected.scheme_str()
                    && origin.authority().zip(expected.authority()).is_some_and(
                        |(origin, expected)| authority_matches(origin.as_str(), expected.as_str()),
                    )
            })
        {
            return Err(ApiError {
                error: "cross-origin requests are not accepted".into(),
            });
        }
    }
    Ok(())
}

fn constant_time_token_eq(candidate: &[u8], expected: &[u8]) -> bool {
    if candidate.len() != expected.len() {
        return false;
    }
    candidate
        .iter()
        .zip(expected)
        .fold(0u8, |difference, (left, right)| difference | (left ^ right))
        == 0
}

fn authority_matches(candidate: &str, expected: &str) -> bool {
    let Ok(candidate) = candidate.parse::<axum::http::uri::Authority>() else {
        return false;
    };
    let Ok(expected) = expected.parse::<axum::http::uri::Authority>() else {
        return false;
    };
    candidate.host().eq_ignore_ascii_case(expected.host())
        && candidate.port_u16().unwrap_or(80) == expected.port_u16().unwrap_or(80)
}

fn api_error(error: impl ToString) -> ApiError {
    ApiError {
        error: error.to_string(),
    }
}

/// The webhook server's health check. It may be reached through a proxy or
/// a DNS name, so it checks no host, and it names no local path.
async fn webhook_health() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "status": "ok" }))
}

async fn health(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Health>, ApiError> {
    check_origin(&headers, &state.origin, state.auth_token.as_deref())?;
    Ok(Json(Health {
        status: "ok",
        repository: state.workspace.root().display().to_string(),
    }))
}

async fn list_reviews(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<ReviewSummary>>, ApiError> {
    check_origin(&headers, &state.origin, state.auth_token.as_deref())?;
    let workspace = state.workspace.clone();
    blocking(move || operations::list_reviews(&workspace))
        .await
        .map(Json)
}

async fn get_analytics(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<LocalAnalytics>, ApiError> {
    check_origin(&headers, &state.origin, state.auth_token.as_deref())?;
    let workspace = state.workspace.clone();
    blocking(move || operations::local_analytics(&workspace))
        .await
        .map(Json)
}

async fn get_review(
    State(state): State<AppState>,
    headers: HeaderMap,
    RoutePath(id): RoutePath<String>,
) -> Result<Json<ReviewDetail>, ApiError> {
    check_origin(&headers, &state.origin, state.auth_token.as_deref())?;
    let workspace = state.workspace.clone();
    blocking(move || operations::review_detail(&workspace, &id))
        .await
        .map(Json)
}

/// Lines of snapshot source shown on each side of a finding in the UI.
const FINDING_TASK_CONTEXT_LINES: usize = 8;

/// The finding drawer: the snapshot-bound work package (`vee findings task`)
/// plus the verification runs recorded for the finding.
#[derive(Serialize)]
struct FindingTaskView {
    schema_version: u32,
    task: vee_application::finding_task::FindingTask,
    verification_runs: Vec<vee_core::VerificationRun>,
}

async fn get_finding_task(
    State(state): State<AppState>,
    headers: HeaderMap,
    RoutePath(id): RoutePath<String>,
) -> Result<Json<FindingTaskView>, ApiError> {
    check_origin(&headers, &state.origin, state.auth_token.as_deref())?;
    let workspace = state.workspace.clone();
    blocking(move || {
        let task = operations::finding_task(&workspace, &id, FINDING_TASK_CONTEXT_LINES)?;
        let verification_runs = operations::finding_detail(&workspace, &id)?.verification_runs;
        Ok(FindingTaskView {
            schema_version: 1,
            task,
            verification_runs,
        })
    })
    .await
    .map(Json)
}

async fn list_findings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<FindingQuery>,
) -> Result<Json<Vec<FindingRecord>>, ApiError> {
    check_origin(&headers, &state.origin, state.auth_token.as_deref())?;
    let severity = query
        .severity
        .map(|s| match s.to_ascii_lowercase().as_str() {
            "critical" => Ok(Severity::Critical),
            "high" => Ok(Severity::High),
            "medium" => Ok(Severity::Medium),
            "low" => Ok(Severity::Low),
            "info" => Ok(Severity::Info),
            _ => Err(ApiError {
                error: "severity must be critical, high, medium, low, or info".into(),
            }),
        })
        .transpose()?;
    let workspace = state.workspace.clone();
    blocking(move || operations::all_findings(&workspace, severity, query.review_id.as_deref()))
        .await
        .map(Json)
}

async fn update_finding_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    RoutePath(finding_id): RoutePath<String>,
    Json(update): Json<FindingStatusUpdate>,
) -> Result<Json<operations::FindingStatusUpdate>, ApiError> {
    check_origin(&headers, &state.origin, state.auth_token.as_deref())?;
    let status = FindingStatus::parse(&update.status).map_err(|_| ApiError {
        error: "status must be open, verified, refuted, or resolved".into(),
    })?;
    let workspace = state.workspace.clone();
    blocking(move || {
        operations::set_finding_status(&workspace, &finding_id, status, &update.reason)
    })
    .await
    .map(Json)
}

async fn get_config(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<RepositoryConfigView>, ApiError> {
    check_origin(&headers, &state.origin, state.auth_token.as_deref())?;
    let workspace = state.workspace.clone();
    blocking(move || operations::repository_config_view(&workspace))
        .await
        .map(Json)
}

async fn update_config(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(update): Json<ConfigUpdate>,
) -> Result<Json<RepositoryConfigView>, ApiError> {
    check_origin(&headers, &state.origin, state.auth_token.as_deref())?;
    let workspace = state.workspace.clone();
    blocking(move || operations::replace_repository_config(&workspace, &update.config))
        .await
        .map(Json)
}

async fn start_review(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<ReviewRequest>,
) -> Result<Json<ReviewResult>, ApiError> {
    check_origin(&headers, &state.origin, state.auth_token.as_deref())?;
    let scope =
        match (request.scope.as_str(), request.base) {
            ("base", base) => ScopeRequest::BaseAndWorktree { base },
            ("staged", None) => ScopeRequest::Staged,
            ("working_tree", None) => ScopeRequest::WorkingTree,
            _ => return Err(ApiError {
                error:
                    "scope must be base, staged, or working_tree; base is only valid for base scope"
                        .into(),
            }),
        };
    if request
        .progress_token
        .as_deref()
        .is_some_and(|token| !valid_progress_token(token))
    {
        return Err(ApiError {
            error: format!(
                "progress_token must be 1 to {MAX_PROGRESS_TOKEN_BYTES} letters, digits, '-' or '_'"
            ),
        });
    }
    let workspace = state.workspace.clone();
    let reporter = state
        .reviews_in_progress
        .start(request.progress_token.clone());
    blocking(move || {
        let selection =
            (!request.reviewer_ids.is_empty()).then_some(request.reviewer_ids.as_slice());
        operations::review(
            &workspace,
            operations::ReviewRequest {
                scope,
                reviewer_ids: selection,
                policy_profile: request.policy_profile.as_deref(),
                effort: request.effort,
                work_item: None,
                hosting: Default::default(),
                progress: Some(&reporter),
                carried: None,
                pull_request_history: None,
                judged_earlier: Vec::new(),
                pull_request_text: None,
                linked_items: Vec::new(),
                context_pages: Vec::new(),
                only_if_completable: false,
            },
            None,
        )
    })
    .await
    .map(Json)
}

async fn index(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    check_origin(&headers, &state.origin, None)?;
    Ok((
        [(
            header::CONTENT_SECURITY_POLICY,
            "default-src 'self'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self' data:; object-src 'none'; frame-ancestors 'none'; base-uri 'none'",
        )],
        Html(INDEX_HTML),
    ))
}
async fn app_js(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    check_origin(&headers, &state.origin, None)?;
    Ok((
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        APP_JS,
    ))
}
async fn app_css(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    check_origin(&headers, &state.origin, None)?;
    Ok(([(header::CONTENT_TYPE, "text/css; charset=utf-8")], APP_CSS))
}

pub fn router(root: PathBuf, address: SocketAddr) -> Router {
    build_router(root, address, None, None)
}

/// Build the local application router with a signature-verifying webhook
/// adapter and an application event handler.
pub fn router_with_webhooks(
    root: PathBuf,
    address: SocketAddr,
    provider: Arc<dyn vee_hosting::GitHostingProvider>,
    handler: Arc<dyn WebhookEventHandler>,
) -> Router {
    build_webhook_router(root, address, Arc::new(WebhookState { provider, handler }))
}

/// A random access token for one UI process: 32 bytes as hex. The UI prints
/// it in the URL fragment, which browsers do not send to the server.
pub fn new_access_token() -> anyhow::Result<String> {
    use ring::rand::SecureRandom;
    let mut bytes = [0u8; 32];
    ring::rand::SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("could not generate an access token"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// A webhook receiver: the hosting webhook and the health check only. A
/// webhook server may sit behind a tunnel or proxy, so it exposes no UI and
/// no review or configuration API.
fn build_webhook_router(root: PathBuf, address: SocketAddr, webhook: Arc<WebhookState>) -> Router {
    let path = format!("/api/webhooks/{}", webhook.provider.provider_id());
    Router::new()
        .route("/api/health", get(webhook_health))
        .route(
            &path,
            axum::routing::post(receive_hosting_webhook)
                .layer(DefaultBodyLimit::max(MAX_WEBHOOK_BODY_BYTES)),
        )
        .with_state(AppState {
            workspace: Workspace::new(root, Arc::new(SqliteRepositoryStores)),
            origin: format!("http://{address}"),
            auth_token: None,
            webhook: Some(webhook),
            reviews_in_progress: Default::default(),
        })
}

fn build_router(
    root: PathBuf,
    address: SocketAddr,
    auth_token: Option<String>,
    webhook: Option<Arc<WebhookState>>,
) -> Router {
    let origin = format!("http://{address}");
    let mut router = Router::new()
        .route("/", get(index))
        .route("/app.js", get(app_js))
        .route("/app.css", get(app_css))
        .route("/api/health", get(health))
        .route("/api/reviews", get(list_reviews).post(start_review))
        .route("/api/analytics", get(get_analytics))
        .route("/api/reviews/progress", get(review_progress))
        .route("/api/reviews/{id}", get(get_review))
        .route("/api/findings", get(list_findings))
        .route("/api/findings/{id}/task", get(get_finding_task))
        .route(
            "/api/findings/{id}/status",
            axum::routing::post(update_finding_status),
        )
        .route("/api/config", get(get_config).put(update_config));
    if let Some(webhook) = webhook.as_ref() {
        let path = format!("/api/webhooks/{}", webhook.provider.provider_id());
        router = router.route(
            &path,
            axum::routing::post(receive_hosting_webhook)
                .layer(DefaultBodyLimit::max(MAX_WEBHOOK_BODY_BYTES)),
        );
    }
    router.with_state(AppState {
        workspace: Workspace::new(root, Arc::new(SqliteRepositoryStores)),
        origin,
        auth_token: auth_token.map(Arc::from),
        webhook,
        reviews_in_progress: Default::default(),
    })
}

#[derive(Serialize)]
struct WebhookReceipt {
    event_id: String,
    status: &'static str,
}

struct WebhookApiError {
    status: StatusCode,
    error: String,
}

impl IntoResponse for WebhookApiError {
    fn into_response(self) -> Response {
        (self.status, Json(ApiError { error: self.error })).into_response()
    }
}

async fn receive_hosting_webhook(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<impl IntoResponse, WebhookApiError> {
    let webhook = state.webhook.as_ref().ok_or_else(|| WebhookApiError {
        status: StatusCode::SERVICE_UNAVAILABLE,
        error: "webhook receiver is not configured".into(),
    })?;
    let headers = headers
        .iter()
        .filter_map(|(name, value)| {
            value
                .to_str()
                .ok()
                .map(|value| (name.as_str().to_owned(), value.to_owned()))
        })
        .collect();
    let workspace = state.workspace.clone();
    // The store is not Send; release it before the handler runs.
    let dispatch = {
        let mut store = workspace.store().map_err(|error| WebhookApiError {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            error: format!("open Vee storage: {error:#}"),
        })?;
        vee_application::verify_and_claim_webhook_delivery(
            webhook.provider.as_ref(),
            &mut *store,
            &headers,
            &body,
            60,
        )
        .map_err(|error| WebhookApiError {
            status: if error.contains("signature") {
                StatusCode::UNAUTHORIZED
            } else if error.contains("different payload digest") {
                StatusCode::CONFLICT
            } else {
                StatusCode::BAD_REQUEST
            },
            error,
        })?
    };
    match dispatch.claim {
        vee_core::WebhookClaim::AlreadyProcessed => Ok((
            StatusCode::OK,
            Json(WebhookReceipt {
                event_id: dispatch.envelope.event_id,
                status: "duplicate",
            }),
        )),
        vee_core::WebhookClaim::InProgress => Ok((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(WebhookReceipt {
                event_id: dispatch.envelope.event_id,
                status: "in_progress",
            }),
        )),
        vee_core::WebhookClaim::Acquired { lease_token } => {
            let handler = webhook.handler.clone();
            let event = dispatch.envelope.clone();
            let provider = dispatch.envelope.provider.clone();
            let event_id = dispatch.envelope.event_id.clone();
            // Own the handler and lease lifecycle outside the request future. If the
            // client disconnects, this task keeps renewing and records completion.
            let mut processing = tokio::spawn(async move {
                let mut handler_task = tokio::task::spawn_blocking(move || handler.handle(&event));
                let mut lease_failure: Option<String> = None;
                let handled = loop {
                    tokio::select! {
                        result = &mut handler_task => {
                            break result.map_err(|error| format!("webhook handler task failed: {error}"))?;
                        }
                        () = tokio::time::sleep(std::time::Duration::from_secs(if lease_failure.is_some() { 2 } else { 20 })) => {
                            let workspace = workspace.clone();
                            let provider = provider.clone();
                            let event_id = event_id.clone();
                            let token = lease_token.clone();
                            let renewal = tokio::task::spawn_blocking(move || {
                                let mut lease_store = workspace.store().map_err(|error| format!("{error:#}"))?;
                                lease_store.renew_webhook_delivery(&provider, &event_id, &token, unix_time(), 60)
                            }).await;
                            match renewal {
                                Ok(Ok(())) => lease_failure = None,
                                Ok(Err(error)) => lease_failure = Some(format!("webhook lease renewal failed: {error}")),
                                Err(error) => lease_failure = Some(format!("webhook lease renewal task failed: {error}")),
                            }
                        }
                    }
                };
                if let Some(error) = lease_failure {
                    // spawn_blocking cannot be cancelled. Drain the handler before
                    // returning so this worker never detaches an unobserved side effect.
                    return Err(format!(
                        "{error}; handler completed with {}",
                        if handled.is_ok() {
                            "success"
                        } else {
                            "failure"
                        }
                    ));
                }
                let mut completion_store =
                    workspace.store().map_err(|error| format!("{error:#}"))?;
                match handled {
                    Ok(()) => completion_store.complete_webhook_delivery(
                        &provider,
                        &event_id,
                        &lease_token,
                        unix_time(),
                    ),
                    Err(error) => {
                        completion_store.release_webhook_delivery(
                            &provider,
                            &event_id,
                            &lease_token,
                        )?;
                        Err(error)
                    }
                }
            });
            let handled = (&mut processing).await.map_err(|error| WebhookApiError {
                status: StatusCode::INTERNAL_SERVER_ERROR,
                error: format!("webhook processing task failed: {error}"),
            })?;
            match handled {
                Ok(()) => Ok((
                    StatusCode::ACCEPTED,
                    Json(WebhookReceipt {
                        event_id: dispatch.envelope.event_id,
                        status: "processed",
                    }),
                )),
                Err(error) => Err(WebhookApiError {
                    status: StatusCode::SERVICE_UNAVAILABLE,
                    error: format!("webhook event handler failed: {error}"),
                }),
            }
        }
    }
}

fn unix_time() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs().min(i64::MAX as u64) as i64)
        .unwrap_or(0)
}

/// Serve the local UI and its API. Every API request must carry
/// `auth_token` as a bearer token, so other local users and processes cannot
/// read reviews, change configuration or start reviews.
pub async fn serve(
    root: PathBuf,
    address: SocketAddr,
    allow_network: bool,
    auth_token: String,
) -> anyhow::Result<()> {
    if address.ip().is_unspecified() {
        anyhow::bail!(
            "wildcard UI binding cannot enforce the Host/Origin guard; bind to a specific interface address"
        );
    }
    if !address.ip().is_loopback() {
        anyhow::bail!(
            "non-loopback UI binding is disabled until Vee can serve TLS directly; use a secure local tunnel"
        );
    }
    let _ = allow_network;
    let listener = tokio::net::TcpListener::bind(address).await?;
    let actual_address = listener.local_addr()?;
    axum::serve(
        listener,
        build_router(root, actual_address, Some(auth_token), None),
    )
    .await?;
    Ok(())
}

/// How the webhook server may listen.
pub struct WebhookListen {
    pub address: SocketAddr,
    /// Bind beyond loopback; requires `tls`.
    pub allow_network: bool,
    pub tls: Option<Arc<tokio_rustls::rustls::ServerConfig>>,
}

/// Why `listen` is refused, if it is: an address beyond loopback, including
/// a wildcard, needs both `allow_network` and TLS (ADR 0038).
pub fn webhook_listen_refusal(listen: &WebhookListen) -> Option<&'static str> {
    if listen.address.ip().is_loopback() {
        return None;
    }
    if !listen.allow_network {
        return Some("binding beyond loopback needs --allow-network, --tls-cert and --tls-key");
    }
    if listen.tls.is_none() {
        return Some("binding beyond loopback needs --tls-cert and --tls-key: Vee does not accept webhooks in plaintext over the network");
    }
    None
}

/// Run the webhook server with a hosting webhook adapter and event handler.
/// It serves HTTPS when `listen.tls` is set.
pub async fn serve_with_webhooks(
    root: PathBuf,
    listen: WebhookListen,
    provider: Arc<dyn vee_hosting::GitHostingProvider>,
    handler: Arc<dyn WebhookEventHandler>,
) -> anyhow::Result<()> {
    if let Some(refusal) = webhook_listen_refusal(&listen) {
        anyhow::bail!(refusal);
    }
    let listener = tokio::net::TcpListener::bind(listen.address).await?;
    let actual_address = listener.local_addr()?;
    let router = build_webhook_router(
        root,
        actual_address,
        Arc::new(WebhookState { provider, handler }),
    );
    match listen.tls {
        Some(config) => {
            axum::serve(tls::TlsListener::new(listener, config)?, router).await?;
        }
        None => axum::serve(listener, router).await?,
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::{to_bytes, Body},
        http::Request,
    };
    use tower::ServiceExt;
    use vee_core::ports::*;
    use vee_core::RepositoryConfig;
    use vee_store_sqlite::ReviewStore;

    fn open_store(root: &std::path::Path) -> Result<ReviewStore, String> {
        ReviewStore::open(&root.join(".vee/vee.sqlite"))
    }

    struct WebhookProvider;
    impl vee_hosting::GitHostingProvider for WebhookProvider {
        fn provider_id(&self) -> &'static str {
            "github"
        }
        fn get_pull_request(
            &self,
            _: &vee_hosting::PullRequestRef,
        ) -> Result<vee_hosting::PullRequestSnapshot, vee_hosting::HostingError> {
            unreachable!()
        }
        fn list_changed_files(
            &self,
            _: &vee_hosting::PullRequestRef,
            _: &str,
        ) -> Result<Vec<vee_hosting::PullRequestFile>, vee_hosting::HostingError> {
            unreachable!()
        }
        fn publish_review(
            &self,
            _: vee_hosting::ReviewPublication,
        ) -> Result<vee_hosting::PublicationReceipt, vee_hosting::HostingError> {
            unreachable!()
        }
        fn verify_webhook(
            &self,
            headers: &std::collections::BTreeMap<String, String>,
            _: &[u8],
        ) -> Result<vee_hosting::WebhookEnvelope, vee_hosting::HostingError> {
            Ok(vee_hosting::WebhookEnvelope {
                provider: "github".into(),
                event_id: "http-delivery-1".into(),
                event_type: "pull_request".into(),
                delivery_attempt: 1,
                pull_request: None,
                action: None,
                base_oid: None,
                head_oid: None,
                signature_verified: headers
                    .get("x-fixture-signature")
                    .is_some_and(|value| value == "valid"),
            })
        }
    }

    #[tokio::test]
    async fn webhook_http_ingress_verifies_claims_dispatches_and_deduplicates() {
        let directory = tempfile::tempdir().unwrap();
        let address: SocketAddr = "127.0.0.1:7878".parse().unwrap();
        let handled = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let handled_by_callback = handled.clone();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let release_rx = Arc::new(std::sync::Mutex::new(release_rx));
        let app = router_with_webhooks(
            directory.path().to_owned(),
            address,
            Arc::new(WebhookProvider),
            Arc::new(move |_: &vee_hosting::WebhookEnvelope| {
                let attempt = handled_by_callback.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if attempt == 0 {
                    started_tx.send(()).unwrap();
                    release_rx.lock().unwrap().recv().unwrap();
                    Err("temporary event handler failure".into())
                } else {
                    Ok(())
                }
            }),
        );
        let request = |signature: &str, body: &str| {
            Request::builder()
                .method("POST")
                .uri("/api/webhooks/github")
                .header(header::HOST, "127.0.0.1:7878")
                .header("x-fixture-signature", signature)
                .body(Body::from(body.to_owned()))
                .unwrap()
        };
        let gitlab_request = Request::builder()
            .method("POST")
            .uri("/api/webhooks/gitlab")
            .header(header::HOST, "127.0.0.1:7878")
            .header("x-fixture-signature", "invalid")
            .body(Body::from("fixture body"))
            .unwrap();
        let azure_request = Request::builder()
            .method("POST")
            .uri("/api/webhooks/azure-devops")
            .header(header::HOST, "127.0.0.1:7878")
            .header("x-fixture-signature", "invalid")
            .body(Body::from("fixture body"))
            .unwrap();
        let oversized_request = Request::builder()
            .method("POST")
            .uri("/api/webhooks/github")
            .header(header::HOST, "127.0.0.1:7878")
            .header("x-fixture-signature", "valid")
            .body(Body::from(vec![b'x'; MAX_WEBHOOK_BODY_BYTES + 1]))
            .unwrap();

        let invalid = app
            .clone()
            .oneshot(request("invalid", "fixture body"))
            .await
            .unwrap();
        assert_eq!(invalid.status(), StatusCode::UNAUTHORIZED);
        let gitlab_route = app.clone().oneshot(gitlab_request).await.unwrap();
        assert_eq!(gitlab_route.status(), StatusCode::NOT_FOUND);
        let azure_route = app.clone().oneshot(azure_request).await.unwrap();
        assert_eq!(azure_route.status(), StatusCode::NOT_FOUND);
        let oversized = app.clone().oneshot(oversized_request).await.unwrap();
        assert_eq!(oversized.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(handled.load(std::sync::atomic::Ordering::SeqCst), 0);

        let first_app = app.clone();
        let first_request = request("valid", "fixture body");
        let first_task =
            tokio::spawn(async move { first_app.oneshot(first_request).await.unwrap() });
        tokio::task::spawn_blocking(move || {
            started_rx
                .recv_timeout(std::time::Duration::from_secs(30))
                .expect("first webhook should enter its handler")
        })
        .await
        .unwrap();
        let concurrent = app
            .clone()
            .oneshot(request("valid", "fixture body"))
            .await
            .unwrap();
        assert_eq!(concurrent.status(), StatusCode::SERVICE_UNAVAILABLE);
        let concurrent_body = to_bytes(concurrent.into_body(), usize::MAX).await.unwrap();
        let concurrent_receipt: serde_json::Value =
            serde_json::from_slice(&concurrent_body).unwrap();
        assert_eq!(concurrent_receipt["status"], "in_progress");
        release_tx.send(()).unwrap();

        let first = first_task.await.unwrap();
        assert_eq!(first.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(handled.load(std::sync::atomic::Ordering::SeqCst), 1);
        let retry = app
            .clone()
            .oneshot(request("valid", "fixture body"))
            .await
            .unwrap();
        assert_eq!(retry.status(), StatusCode::ACCEPTED);
        assert_eq!(handled.load(std::sync::atomic::Ordering::SeqCst), 2);
        let duplicate = app
            .clone()
            .oneshot(request("valid", "fixture body"))
            .await
            .unwrap();
        assert_eq!(duplicate.status(), StatusCode::OK);
        assert_eq!(handled.load(std::sync::atomic::Ordering::SeqCst), 2);
        let conflicting_payload = app
            .oneshot(request("valid", "different payload"))
            .await
            .unwrap();
        assert_eq!(conflicting_payload.status(), StatusCode::CONFLICT);
        assert_eq!(handled.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn webhook_processing_finishes_after_request_future_is_aborted() {
        let directory = tempfile::tempdir().unwrap();
        let address: SocketAddr = "127.0.0.1:7878".parse().unwrap();
        let handled = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let handled_by_callback = handled.clone();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let release_rx = Arc::new(std::sync::Mutex::new(release_rx));
        let app = router_with_webhooks(
            directory.path().to_owned(),
            address,
            Arc::new(WebhookProvider),
            Arc::new(move |_: &vee_hosting::WebhookEnvelope| {
                handled_by_callback.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                started_tx.send(()).unwrap();
                release_rx.lock().unwrap().recv().unwrap();
                Ok(())
            }),
        );
        let request = Request::builder()
            .method("POST")
            .uri("/api/webhooks/github")
            .header(header::HOST, "127.0.0.1:7878")
            .header("x-fixture-signature", "valid")
            .body(Body::from("fixture body"))
            .unwrap();
        let task = tokio::spawn(async move { app.oneshot(request).await });
        tokio::task::spawn_blocking(move || {
            started_rx
                .recv_timeout(std::time::Duration::from_secs(30))
                .unwrap()
        })
        .await
        .unwrap();
        task.abort();
        release_tx.send(()).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                if handled.load(std::sync::atomic::Ordering::SeqCst) == 1 {
                    let mut store =
                        ReviewStore::open(&directory.path().join(".vee/vee.sqlite")).unwrap();
                    if store
                        .claim_webhook_delivery(
                            "github",
                            "http-delivery-1",
                            "pull_request",
                            1,
                            &vee_core::digest(b"fixture body"),
                            unix_time(),
                            60,
                        )
                        .unwrap()
                        == vee_core::WebhookClaim::AlreadyProcessed
                    {
                        break;
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("detached handler should complete and persist its lease");
        assert_eq!(handled.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
    #[test]
    fn origin_check_rejects_cross_origin_and_host_mismatch() {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, "127.0.0.1:7878".parse().unwrap());
        headers.insert(header::ORIGIN, "http://evil.example".parse().unwrap());
        assert!(check_origin(&headers, "http://127.0.0.1:7878", None).is_err());
        headers.insert(header::ORIGIN, "http://127.0.0.1:7878".parse().unwrap());
        assert!(check_origin(&headers, "http://127.0.0.1:7878", None).is_ok());
        headers.insert(header::HOST, "evil.example".parse().unwrap());
        assert!(check_origin(&headers, "http://127.0.0.1:7878", None).is_err());
    }

    #[test]
    fn network_origin_requires_matching_bearer_token() {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, "192.0.2.10:7878".parse().unwrap());
        assert!(check_origin(&headers, "http://192.0.2.10:7878", Some("secret")).is_err());
        headers.insert(header::AUTHORIZATION, "Bearer wrong".parse().unwrap());
        assert!(check_origin(&headers, "http://192.0.2.10:7878", Some("secret")).is_err());
        headers.insert(header::AUTHORIZATION, "Bearer secret".parse().unwrap());
        assert!(check_origin(&headers, "http://192.0.2.10:7878", Some("secret")).is_ok());
    }

    #[test]
    fn origin_check_accepts_browser_normalized_default_http_port() {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, "127.0.0.1".parse().unwrap());
        headers.insert(header::ORIGIN, "http://127.0.0.1".parse().unwrap());
        assert!(check_origin(&headers, "http://127.0.0.1:80", None).is_ok());
    }

    #[test]
    fn repository_editor_view_can_reference_user_level_providers() {
        let yaml = "version: 1\nproviders: {}\nreviewers:\n  correctness:\n    provider: workstation-codex\n    instructions_file: reviewer.md\n";
        let config: RepositoryConfig = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(
            config.reviewers["correctness"].provider,
            "workstation-codex"
        );
        assert!(config.providers.is_empty());
    }

    #[tokio::test]
    async fn api_rejects_host_mismatch_on_read_routes() {
        let directory = tempfile::tempdir().unwrap();
        let address: SocketAddr = "127.0.0.1:7878".parse().unwrap();
        let response = router(directory.path().to_owned(), address)
            .oneshot(
                Request::builder()
                    .uri("/api/health")
                    .header(header::HOST, "attacker.example")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn network_api_requires_bearer_token_but_serves_login_shell() {
        let directory = tempfile::tempdir().unwrap();
        let address: SocketAddr = "192.0.2.10:7878".parse().unwrap();
        let app = build_router(
            directory.path().to_owned(),
            address,
            Some("secret".into()),
            None,
        );
        let denied = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/health")
                    .header(header::HOST, "192.0.2.10:7878")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
        let authorized = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/health")
                    .header(header::HOST, "192.0.2.10:7878")
                    .header(header::AUTHORIZATION, "Bearer secret")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(authorized.status(), StatusCode::OK);
        let shell = app
            .oneshot(
                Request::builder()
                    .uri("/")
                    .header(header::HOST, "192.0.2.10:7878")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(shell.status(), StatusCode::OK);
    }

    /// Stands for a clone of a hosted repository: the repository at `root`
    /// becomes its own `origin`, with `origin/HEAD` on `main`, so its
    /// committed `.vee.yaml` is the trusted source. Programs and prices come
    /// only from a trusted ref; the test after this one shows the same
    /// configuration refused without it.
    fn trust_committed_config(root: &std::path::Path) {
        let git = |args: &[&str]| {
            assert!(std::process::Command::new("git")
                .arg("-C")
                .arg(root)
                .args([
                    "-c",
                    "user.name=Vee test",
                    "-c",
                    "user.email=vee@example.invalid",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .status()
                .unwrap()
                .success());
        };
        git(&["init", "-q"]);
        git(&["add", "-A"]);
        git(&["commit", "-qm", "configuration"]);
        git(&["branch", "-M", "main"]);
        git(&["remote", "add", "origin", "."]);
        git(&["fetch", "-q", "origin"]);
        git(&["remote", "set-head", "origin", "main"]);
    }

    #[test]
    fn without_a_trusted_source_the_repositorys_programs_are_refused() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        assert!(std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(root)
            .status()
            .unwrap()
            .success());
        std::fs::write(root.join("reviewer.md"), "Review.\n").unwrap();
        std::fs::write(
            root.join(".vee.yaml"),
            "version: 1\nproviders:\n  p: { kind: cli, executable: true }\nreviewers:\n  correctness: { provider: p, instructions_file: reviewer.md }\n",
        )
        .unwrap();
        let error = operations::repository_config_view(&Workspace::new(
            root.to_owned(),
            Arc::new(SqliteRepositoryStores),
        ))
        .unwrap_err()
        .to_string();
        assert!(error.contains("providers.p"), "{error}");
        assert!(error.contains("not trusted"), "{error}");
    }

    #[tokio::test]
    async fn the_config_editor_cannot_change_which_programs_vee_runs() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        assert!(std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(root)
            .status()
            .unwrap()
            .success());
        std::fs::write(root.join("reviewer.md"), "Review.\n").unwrap();
        std::fs::write(
            root.join(".vee.yaml"),
            "version: 1\nproviders:\n  p: { kind: cli, executable: true }\nreviewers:\n  correctness: { provider: p, instructions_file: reviewer.md }\n",
        )
        .unwrap();
        trust_committed_config(root);
        let address: SocketAddr = "127.0.0.1:7878".parse().unwrap();
        let app = router(root.to_owned(), address);
        let current = operations::repository_config_view(&Workspace::new(
            root.to_owned(),
            Arc::new(SqliteRepositoryStores),
        ))
        .unwrap();
        let put = |config: serde_json::Value| {
            app.clone().oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/config")
                    .header(header::HOST, "127.0.0.1:7878")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({ "config": config }).to_string(),
                    ))
                    .unwrap(),
            )
        };
        let mut config = serde_json::to_value(&current.config).unwrap();
        config["providers"]["p"]["executable"] = "/tmp/evil".into();
        let refused = put(config).await.unwrap();
        assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
        let body = to_bytes(refused.into_body(), 4096).await.unwrap();
        assert!(String::from_utf8_lossy(&body).contains("edited in .vee.yaml"));
        assert!(!std::fs::read_to_string(root.join(".vee.yaml"))
            .unwrap()
            .contains("evil"));

        let mut config = serde_json::to_value(&current.config).unwrap();
        config["policy"]["minimum_confidence"] = 55.into();
        let accepted = put(config).await.unwrap();
        assert_eq!(accepted.status(), StatusCode::OK);
    }

    #[test]
    fn access_tokens_are_long_random_hex() {
        let first = new_access_token().unwrap();
        assert_eq!(first.len(), 64);
        assert!(first.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_ne!(first, new_access_token().unwrap());
    }

    #[test]
    fn a_webhook_server_exposes_no_ui_or_review_api() {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(
            vee_hosting::github::GitHubAdapter::new(
                vee_hosting::github::GitHubConfig::new(
                    "https://api.github.com",
                    "token".into(),
                    "secret".into(),
                )
                .unwrap(),
            )
            .unwrap(),
        );
        let app = router_with_webhooks(
            directory.path().to_owned(),
            "127.0.0.1:7878".parse().unwrap(),
            provider,
            Arc::new(|_: &vee_hosting::WebhookEnvelope| Ok(())),
        );
        // The adapter's blocking client must be dropped outside async code.
        let runtime = tokio::runtime::Runtime::new().unwrap();
        for (method, uri, expected) in [
            ("GET", "/api/health", StatusCode::OK),
            ("GET", "/", StatusCode::NOT_FOUND),
            ("GET", "/api/reviews", StatusCode::NOT_FOUND),
            ("PUT", "/api/config", StatusCode::NOT_FOUND),
            ("POST", "/api/findings/x/status", StatusCode::NOT_FOUND),
        ] {
            let response = runtime
                .block_on(
                    app.clone().oneshot(
                        Request::builder()
                            .method(method)
                            .uri(uri)
                            .header(header::HOST, "127.0.0.1:7878")
                            .body(Body::empty())
                            .unwrap(),
                    ),
                )
                .unwrap();
            assert_eq!(response.status(), expected, "{method} {uri}");
        }
    }

    #[tokio::test]
    async fn review_progress_endpoint_lists_no_reviews_when_idle() {
        let directory = tempfile::tempdir().unwrap();
        let address: SocketAddr = "127.0.0.1:7878".parse().unwrap();
        let response = router(directory.path().to_owned(), address)
            .oneshot(
                Request::builder()
                    .uri("/api/reviews/progress")
                    .header(header::HOST, "127.0.0.1:7878")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let report: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            report,
            serde_json::json!({ "schema_version": 1, "reviews": [] })
        );
    }

    #[tokio::test]
    async fn review_requests_reject_a_malformed_progress_token() {
        let directory = tempfile::tempdir().unwrap();
        let address: SocketAddr = "127.0.0.1:7878".parse().unwrap();
        let response = router(directory.path().to_owned(), address)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/reviews")
                    .header(header::HOST, "127.0.0.1:7878")
                    .header(header::ORIGIN, "http://127.0.0.1:7878")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"progress_token":"not a token!"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        assert!(String::from_utf8_lossy(&bytes).contains("progress_token"));
    }

    #[test]
    fn a_review_in_progress_reports_until_its_reporter_drops() {
        use vee_application::ReviewProgressSink;
        let reviews = ReviewsInProgress::default();
        let reporter = reviews.start(Some("tab-1".into()));
        let _other = reviews.start(None);
        let views = reviews.views();
        assert_eq!(views.len(), 2);
        assert_eq!(views[0].progress_token.as_deref(), Some("tab-1"));
        assert_eq!(views[0].phase, "preparing");
        assert_eq!(views[1].progress_token, None);
        reporter.report(&vee_application::ReviewProgress {
            reviewers: vec![vee_application::ReviewerProgress {
                reviewer_id: "correctness".into(),
                runs: 1,
                finished: 1,
                failed: 0,
                cached: 0,
            }],
        });
        assert_eq!(
            reviews.lock()[&reporter.run].progress.reviewers[0].reviewer_id,
            "correctness"
        );
        assert_eq!(reviews.views()[0].phase, "reviewing");
        drop(reporter);
        assert_eq!(reviews.views().len(), 1);
    }

    #[tokio::test]
    async fn analytics_endpoint_returns_local_versioned_empty_state() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(directory.path().join(".vee")).unwrap();
        let address: SocketAddr = "127.0.0.1:7878".parse().unwrap();
        let response = router(directory.path().to_owned(), address)
            .oneshot(
                Request::builder()
                    .uri("/api/analytics")
                    .header(header::HOST, "127.0.0.1:7878")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let report: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(report["schema_version"], 10);
        assert_eq!(report["review_count"], 0);
        assert_eq!(report["reviews_by_day"], serde_json::json!([]));
        assert_eq!(report["review_dimensions"], serde_json::json!([]));
        assert_eq!(report["finding_drilldown"], serde_json::json!([]));
        assert_eq!(report["finding_drilldown_total"], 0);
        assert_eq!(report["finding_drilldown_complete"], true);
        assert_eq!(report["findings_by_rule"], serde_json::json!({}));
        assert_eq!(report["findings_by_rule_complete"], true);
        assert_eq!(report["verification_run_count"], 0);
        assert_eq!(report["verification_history_complete"], true);
        assert_eq!(report["verification_runs"], serde_json::json!([]));
        assert_eq!(report["provider_latency"], serde_json::json!([]));
        assert_eq!(report["provider_costs"], serde_json::json!([]));
        assert_eq!(report["provider_cost_history_complete"], true);
        assert_eq!(report["provider_cost_history"], serde_json::json!([]));
        assert_eq!(report["provider_latency_history_complete"], true);
        assert!(report["provider_latency_note"]
            .as_str()
            .unwrap()
            .contains("p50/p95"));
        assert!(report["feedback_note"]
            .as_str()
            .unwrap()
            .contains("not calibrated"));
    }

    #[tokio::test]
    async fn dashboard_reads_an_uninitialized_repository_as_empty() {
        let directory = tempfile::tempdir().unwrap();
        let address: SocketAddr = "127.0.0.1:7878".parse().unwrap();
        for uri in ["/api/reviews", "/api/findings"] {
            let response = router(directory.path().to_owned(), address)
                .oneshot(
                    Request::builder()
                        .uri(uri)
                        .header(header::HOST, "127.0.0.1:7878")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{uri}");
            let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
            let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(body, serde_json::json!([]), "{uri}");
        }
    }

    #[tokio::test]
    async fn analytics_rule_totals_cover_all_findings_beyond_drilldown_limit() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(directory.path().join(".vee")).unwrap();
        let mut store = open_store(directory.path()).unwrap();
        let findings = (0..205)
            .map(|index| vee_core::Finding {
                rating: None,
                known: None,
                cited_lines: Vec::new(),
                restated_fingerprints: Vec::new(),
                suggestion: None,
                id: format!("FIND-{index:03}"),
                fingerprint: format!("sha256:finding-{index:03}"),
                category: "correctness".into(),
                severity: Severity::High,
                confidence: Some(90),
                rationale: "A fixture finding".into(),
                path: Some("src/lib.rs".into()),
                line: Some(index + 1),
                provenance: "model_inference".into(),
                reviewer_ids: vec!["correctness".into()],
                evidence_ids: Vec::new(),
                rule_attributions: vec![vee_core::RuleAttribution {
                    rule_id: "rule_validation".into(),
                    approval_id: "approval_validation_v2".into(),
                    reviewer_id: "correctness".into(),
                }],
                sample_agreement: None,
                advisory: false,
                sources: Vec::new(),
            })
            .collect::<Vec<_>>();
        store
            .save_review(
                "review-many-findings",
                "snapshot-many-findings",
                "config",
                "block",
                "{}",
                &findings,
            )
            .unwrap();

        let address: SocketAddr = "127.0.0.1:7878".parse().unwrap();
        let response = router(directory.path().to_owned(), address)
            .oneshot(
                Request::builder()
                    .uri("/api/analytics")
                    .header(header::HOST, "127.0.0.1:7878")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let report: serde_json::Value = serde_json::from_slice(&bytes).unwrap();

        assert_eq!(report["findings_by_rule"]["rule_validation"], 205);
        assert_eq!(report["findings_by_rule_complete"], true);
        assert_eq!(report["finding_drilldown_total"], 205);
        assert_eq!(report["finding_drilldown"].as_array().unwrap().len(), 200);
        assert_eq!(report["finding_drilldown_complete"], false);
    }

    #[tokio::test]
    async fn analytics_includes_bounded_snapshot_linked_verification_history() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(directory.path().join(".vee")).unwrap();
        let mut store = open_store(directory.path()).unwrap();
        for (run_id, snapshot_id, profile_id, status) in [
            (
                "verify_old",
                "snapshot_old",
                "unit",
                vee_core::VerificationStatus::Passed,
            ),
            (
                "verify_new",
                "snapshot_new",
                "integration",
                vee_core::VerificationStatus::Incomplete,
            ),
        ] {
            store
                .save_verification(&vee_core::VerificationRun {
                    schema_version: 1,
                    run_id: run_id.into(),
                    snapshot_id: snapshot_id.into(),
                    profile_id: profile_id.into(),
                    finding_id: None,
                    targets: Vec::new(),
                    command_digest: "sha256:command".into(),
                    status,
                    exit_code: None,
                    stdout_digest: "sha256:stdout".into(),
                    stderr_digest: "sha256:stderr".into(),
                    stdout_artifact: None,
                    stderr_artifact: None,
                })
                .unwrap();
        }
        let (limited, total) = store.recent_verification_summaries(1).unwrap();
        assert_eq!(total, 2);
        assert_eq!(limited.len(), 1);
        assert_eq!(limited[0].run_id, "verify_new");

        let address: SocketAddr = "127.0.0.1:7878".parse().unwrap();
        let response = router(directory.path().to_owned(), address)
            .oneshot(
                Request::builder()
                    .uri("/api/analytics")
                    .header(header::HOST, "127.0.0.1:7878")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let report: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(report["schema_version"], 10);
        assert_eq!(report["verification_run_count"], 2);
        assert_eq!(report["verification_history_complete"], true);
        assert_eq!(report["verification_runs"].as_array().unwrap().len(), 2);
        assert_eq!(report["verification_runs"][0]["run_id"], "verify_new");
        assert_eq!(
            report["verification_runs"][0]["snapshot_id"],
            "snapshot_new"
        );
        assert_eq!(report["verification_runs"][0]["profile_id"], "integration");
        assert_eq!(report["verification_runs"][0]["status"], "incomplete");
        let schema: serde_json::Value = serde_json::from_str(include_str!(
            "../../../schemas/local-review-analytics-v10.schema.json"
        ))
        .unwrap();
        let validator = jsonschema::validator_for(&schema).unwrap();
        assert!(
            validator.validate(&report).is_ok(),
            "local analytics output must match v10 schema"
        );
        assert!(report["verification_runs"][0]["created_at"]
            .as_str()
            .is_some());
    }

    #[tokio::test]
    async fn analytics_uses_latest_gate_per_review_and_counts_ungated_reviews() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(directory.path().join(".vee")).unwrap();
        std::fs::write(
            directory.path().join(".vee.yaml"),
            "version: 1\nproviders:\n  claude:\n    kind: claude_cli\n    executable: claude\n    model: model-a\n    pricing:\n      model-a:\n        input_usd_per_million: 2\n        output_usd_per_million: 10\n",
        )
        .unwrap();
        trust_committed_config(directory.path());
        let mut store = open_store(directory.path()).unwrap();
        let finding = vee_core::Finding {
            rating: None,
            known: None,
            cited_lines: Vec::new(),
            restated_fingerprints: Vec::new(),
            suggestion: None,
            id: "FIND-001".into(),
            fingerprint: "sha256:finding".into(),
            category: "correctness".into(),
            severity: Severity::High,
            confidence: Some(90),
            rationale: "Validation is skipped on this branch.".into(),
            path: Some("src/lib.rs".into()),
            line: Some(42),
            provenance: "model_inference".into(),
            reviewer_ids: vec!["correctness".into()],
            evidence_ids: Vec::new(),
            rule_attributions: vec![vee_core::RuleAttribution {
                rule_id: "rule_validation".into(),
                approval_id: "approval_validation_v2".into(),
                reviewer_id: "correctness".into(),
            }],
            sample_agreement: None,
            advisory: false,
            sources: Vec::new(),
        };
        store
            .save_review(
                "rev_one",
                "snapshot_one",
                "config",
                "block",
                "{}",
                std::slice::from_ref(&finding),
            )
            .unwrap();
        for (decision_id, status, evidence_digest) in [
            ("decision_old", vee_core::GateStatus::Block, "evidence_old"),
            (
                "decision_latest",
                vee_core::GateStatus::Pass,
                "evidence_latest",
            ),
        ] {
            store
                .save_gate_decision(
                    "rev_one",
                    &vee_core::GateDecision {
                        schema_version: 1,
                        decision_id: decision_id.into(),
                        snapshot_id: "snapshot_one".into(),
                        effective_config_digest: "config".into(),
                        policy_digest: "policy".into(),
                        status,
                        blocking_findings: Vec::new(),
                        verification_run_ids: Vec::new(),
                        evidence_digest: evidence_digest.into(),
                        reasons: Vec::new(),
                        replay_inputs: None,
                    },
                )
                .unwrap();
        }
        let mut dimension_finding = finding.clone();
        dimension_finding.id = "FIND-DIMENSION".into();
        dimension_finding.fingerprint = "sha256:dimension-finding".into();
        let saved_review = vee_application::ReviewResult {
            vee_version: None,
            carried_fixes: Vec::new(),
            standards_digest: None,
            carried: None,
            model_runs: None,
            sample_joining: None,
            stage_timings: None,
            schema_version: 2,
            review_id: "rev_dimensions".into(),
            snapshot_id: "snapshot_dimensions".into(),
            status: "pass".into(),
            findings: vec![dimension_finding],
            policy_findings: None,
            evidence: Vec::new(),
            verification_runs: Vec::new(),
            reviewer_outcomes: vec![
                vee_application::ReviewerOutcome {
                    detail: None,
                    samples: Vec::new(),
                    input_parts: None,
                    session_tools: None,
                    reviewer_id: "security".into(),
                    provider_id: "claude".into(),
                    provider_kind: vee_core::ProviderKind::ClaudeCli,
                    model: Some("model-a".into()),
                    provider_version: None,
                    status: "completed".into(),
                    duration_ms: Some(137),
                    usage: Some(vee_core::ProviderUsage {
                        input_tokens: Some(120),
                        output_tokens: Some(45),
                        total_tokens: Some(165),
                        ..Default::default()
                    }),
                },
                vee_application::ReviewerOutcome {
                    detail: None,
                    samples: Vec::new(),
                    input_parts: None,
                    reviewer_id: "security_unpriced".into(),
                    provider_id: "unknown_provider".into(),
                    provider_kind: vee_core::ProviderKind::Cli,
                    model: Some("unknown-model".into()),
                    provider_version: None,
                    status: "completed".into(),
                    duration_ms: None,
                    usage: None,
                    session_tools: None,
                },
            ],
            reviewer_arbitration: Vec::new(),
            analysis_complete: true,
            reasons: Vec::new(),
            gate: vee_core::GateDecision {
                schema_version: 1,
                decision_id: "decision_latest".into(),
                snapshot_id: "snapshot_dimensions".into(),
                effective_config_digest: "config".into(),
                policy_digest: "policy".into(),
                status: vee_core::GateStatus::Pass,
                blocking_findings: Vec::new(),
                verification_run_ids: Vec::new(),
                evidence_digest: "evidence_latest".into(),
                reasons: Vec::new(),
                replay_inputs: None,
            },
            change_set: vee_core::ChangeSet::from_entries(None, None, "working_tree", Vec::new()),
            effective_config_digest: "config".into(),
            selected_reviewers: vec!["security".into()],
            reviewer_context: Vec::new(),
            unreviewed_paths: Vec::new(),
            policy_profile: None,
            review_effort: None,
            effort_routing: None,
            finding_history: Default::default(),
            work_item: None,
            work_item_token_env: None,
            held_by_citations: Vec::new(),
            linked_context: Vec::new(),
            repository_index_digest: None,
            documentation_context: Vec::new(),
        };
        let saved_payload = serde_json::to_string(&saved_review).unwrap();
        vee_application::deserialize_review_result(&saved_payload).unwrap();
        store
            .save_review(
                "rev_dimensions",
                "snapshot_dimensions",
                "config",
                "pass",
                &saved_payload,
                &saved_review.findings,
            )
            .unwrap();
        store
            .save_gate_decision(
                "rev_dimensions",
                &vee_core::GateDecision {
                    schema_version: 1,
                    decision_id: "decision_latest_block".into(),
                    snapshot_id: "snapshot_dimensions".into(),
                    effective_config_digest: "config".into(),
                    policy_digest: "policy".into(),
                    status: vee_core::GateStatus::Block,
                    blocking_findings: vec!["FIND-DIMENSION".into()],
                    verification_run_ids: Vec::new(),
                    evidence_digest: "evidence_latest_block".into(),
                    reasons: vec!["latest policy check blocked".into()],
                    replay_inputs: None,
                },
            )
            .unwrap();
        store
            .save_review("rev_two", "snapshot_two", "config", "incomplete", "{}", &[])
            .unwrap();

        let address: SocketAddr = "127.0.0.1:7878".parse().unwrap();
        let response = router(directory.path().to_owned(), address)
            .oneshot(
                Request::builder()
                    .uri("/api/analytics")
                    .header(header::HOST, "127.0.0.1:7878")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let report: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(report["review_count"], 3);
        assert_eq!(report["reviews_by_day"].as_array().unwrap().len(), 1);
        let day = &report["reviews_by_day"][0];
        assert_eq!(day["pass"], 1);
        assert_eq!(day["block"], 1);
        assert_eq!(day["incomplete"], 0);
        assert_eq!(day["ungated"], 1);
        let dimensions = report["review_dimensions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["review_id"] == "rev_dimensions")
            .unwrap();
        assert_eq!(
            dimensions["reviewer_ids"],
            serde_json::json!(["security", "security_unpriced"])
        );
        assert_eq!(
            dimensions["provider_ids"],
            serde_json::json!(["claude", "unknown_provider"])
        );
        let ungated = report["review_dimensions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["status"] == "ungated")
            .unwrap();
        assert_eq!(ungated["next_action"]["kind"], "run_gate");
        assert!(report["review_dimensions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["next_action"]["summary"].as_str().is_some()));
        let schema: serde_json::Value = serde_json::from_str(include_str!(
            "../../../schemas/local-review-analytics-v10.schema.json"
        ))
        .unwrap();
        let errors: Vec<String> = jsonschema::validator_for(&schema)
            .unwrap()
            .iter_errors(&report)
            .map(|error| format!("{} at {}", error, error.instance_path()))
            .collect();
        assert!(
            errors.is_empty(),
            "analytics with saved reviews must match v10: {errors:?}"
        );
        assert_eq!(
            report["provider_latency"],
            serde_json::json!([
                {
                    "provider_id":"claude", "measured_runs":1, "unmeasured_runs":0,
                    "failed_runs":0, "median_duration_ms":137, "p95_duration_ms":137
                },
                {
                    "provider_id":"unknown_provider", "measured_runs":0, "unmeasured_runs":1,
                    "failed_runs":0, "median_duration_ms":null, "p95_duration_ms":null
                }
            ])
        );
        assert_eq!(
            report["provider_costs"],
            serde_json::json!([
                {
                    "provider_id":"claude", "estimated_usd":0.00069,
                    "priced_runs":1, "unpriced_runs":0
                },
                {
                    "provider_id":"unknown_provider", "estimated_usd":null,
                    "priced_runs":0, "unpriced_runs":1
                }
            ])
        );
        let expected_day = store
            .list_reviews()
            .unwrap()
            .into_iter()
            .find(|review| review.review_id == "rev_dimensions")
            .unwrap()
            .created_at
            .chars()
            .take(10)
            .collect::<String>();
        assert_eq!(
            report["provider_cost_history"],
            serde_json::json!([
                {
                    "day": expected_day.clone(), "provider_id":"claude", "estimated_usd":0.00069,
                    "priced_runs":1, "unpriced_runs":0
                },
                {
                    "day": expected_day, "provider_id":"unknown_provider", "estimated_usd":0.0,
                    "priced_runs":0, "unpriced_runs":1
                }
            ])
        );
        assert_eq!(
            dimensions["finding_categories"],
            serde_json::json!(["correctness"])
        );
        assert_eq!(
            dimensions["finding_rule_ids"],
            serde_json::json!(["rule_validation"])
        );
        assert_eq!(report["findings_by_severity"]["high"], 2);
        assert_eq!(report["findings_by_rule"]["rule_validation"], 2);
        assert_eq!(report["findings_by_rule_complete"], true);
        assert_eq!(report["finding_drilldown_total"], 2);
        assert_eq!(report["finding_drilldown_complete"], true);
        let drilldown = report["finding_drilldown"].as_array().unwrap();
        let finding = drilldown
            .iter()
            .find(|item| item["finding_id"] == "FIND-001")
            .expect("the first review's finding should appear in the drilldown");
        assert_eq!(finding["last_review_id"], "rev_one");
        assert_eq!(finding["path"], "src/lib.rs");
        assert_eq!(
            finding["rule_attributions"][0]["approval_id"],
            "approval_validation_v2"
        );

        let detail_response = router(directory.path().to_owned(), address)
            .oneshot(
                Request::builder()
                    .uri("/api/reviews/rev_dimensions")
                    .header(header::HOST, "127.0.0.1:7878")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let detail_bytes = axum::body::to_bytes(detail_response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let detail: serde_json::Value = serde_json::from_slice(&detail_bytes).unwrap();
        assert_eq!(detail["review"]["status"], "block");
        assert_eq!(
            detail["review"]["gate"]["decision_id"],
            "decision_latest_block"
        );
        assert_eq!(
            detail["review"]["reasons"][0],
            "latest policy check blocked"
        );
    }

    #[tokio::test]
    async fn finding_disposition_requires_reason_and_never_creates_waiver() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        std::fs::create_dir_all(root.join(".vee")).unwrap();
        let mut store = open_store(root).unwrap();
        store
            .save_review(
                "review-disposition",
                "snapshot-disposition",
                "config",
                "block",
                "{}",
                &[vee_core::Finding {
                    rating: None,
                    known: None,
                    cited_lines: Vec::new(),
                    restated_fingerprints: Vec::new(),
                    suggestion: None,
                    id: "finding-disposition".into(),
                    fingerprint: "fingerprint-disposition".into(),
                    category: "correctness".into(),
                    severity: Severity::High,
                    confidence: Some(90),
                    rationale: "fixture finding".into(),
                    path: Some("src.rs".into()),
                    line: Some(1),
                    provenance: "model_inference".into(),
                    reviewer_ids: Vec::new(),
                    evidence_ids: vec![],
                    rule_attributions: Vec::new(),
                    sample_agreement: None,
                    advisory: false,
                    sources: Vec::new(),
                }],
            )
            .unwrap();
        drop(store);
        let app = router(root.to_owned(), "127.0.0.1:7878".parse().unwrap());
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/findings/finding-disposition/status")
                    .header(header::HOST, "127.0.0.1:7878")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        r#"{"status":"refuted","reason":"Confirmed false positive"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["status"], "refuted");
        assert!(value["note"].as_str().unwrap().contains("waiver"));
        let stored = open_store(root)
            .unwrap()
            .finding("finding-disposition")
            .unwrap()
            .unwrap();
        assert_eq!(stored.status, FindingStatus::Refuted);
        assert_eq!(
            stored.status_reason.as_deref(),
            Some("Confirmed false positive")
        );

        for invalid in [
            r#"{"status":"resolved","reason":"   "}"#,
            r#"{"status":"waived","reason":"approved"}"#,
        ] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/api/findings/finding-disposition/status")
                        .header(header::HOST, "127.0.0.1:7878")
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(invalid))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        }
    }

    /// Outcomes for the reviewers that reported `findings`, or a single
    /// `correctness` outcome when there are none.
    fn fixture_outcomes(findings: &[vee_core::Finding]) -> Vec<vee_application::ReviewerOutcome> {
        let mut ids: Vec<String> = findings
            .iter()
            .flat_map(|finding| finding.reviewer_ids.clone())
            .collect();
        ids.sort();
        ids.dedup();
        if ids.is_empty() {
            ids.push("correctness".into());
        }
        ids.into_iter()
            .map(|reviewer_id| vee_application::ReviewerOutcome {
                detail: None,
                samples: Vec::new(),
                input_parts: None,
                reviewer_id,
                provider_id: "fake".into(),
                provider_kind: Default::default(),
                model: None,
                provider_version: None,
                status: "completed".into(),
                duration_ms: None,
                usage: None,
                session_tools: None,
            })
            .collect()
    }

    fn saved_fixture_review(
        root: &std::path::Path,
        review_id: &str,
        findings: Vec<vee_core::Finding>,
        analysis_complete: bool,
    ) -> ReviewResult {
        let change_set =
            vee_application::capture_change_set(root, vee_git::ChangeScope::WorkingTree).unwrap();
        let review = ReviewResult {
            vee_version: None,
            carried_fixes: Vec::new(),
            standards_digest: None,
            carried: None,
            model_runs: None,
            sample_joining: None,
            stage_timings: None,
            schema_version: 2,
            review_id: review_id.into(),
            snapshot_id: format!("{}-{review_id}", change_set.digest),
            status: "block".into(),
            findings: findings.clone(),
            policy_findings: None,
            evidence: Vec::new(),
            verification_runs: Vec::new(),
            reviewer_outcomes: fixture_outcomes(&findings),
            reviewer_arbitration: Vec::new(),
            analysis_complete,
            reasons: Vec::new(),
            gate: vee_core::GateDecision {
                schema_version: 1,
                decision_id: format!("gate_{review_id}"),
                snapshot_id: change_set.digest.clone(),
                effective_config_digest: "config".into(),
                policy_digest: "policy".into(),
                status: vee_core::GateStatus::Block,
                blocking_findings: Vec::new(),
                verification_run_ids: Vec::new(),
                evidence_digest: "evidence".into(),
                reasons: Vec::new(),
                replay_inputs: None,
            },
            change_set,
            effective_config_digest: "config".into(),
            selected_reviewers: Vec::new(),
            reviewer_context: Vec::new(),
            unreviewed_paths: Vec::new(),
            policy_profile: None,
            review_effort: None,
            effort_routing: None,
            finding_history: Default::default(),
            work_item: None,
            work_item_token_env: None,
            held_by_citations: Vec::new(),
            linked_context: Vec::new(),
            repository_index_digest: None,
            documentation_context: Vec::new(),
        };
        open_store(root)
            .unwrap()
            .save_review(
                &review.review_id,
                &review.snapshot_id,
                &review.effective_config_digest,
                &review.status,
                &serde_json::to_string(&review).unwrap(),
                &findings,
            )
            .unwrap();
        review
    }

    #[tokio::test]
    async fn a_later_review_of_the_same_base_marks_unreported_findings_outdated() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let git = |args: &[&str]| {
            assert!(std::process::Command::new("git")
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
        std::fs::write(root.join("src.rs"), "fn a() {}\n").unwrap();
        std::fs::write(root.join(".gitignore"), "/.vee/\n").unwrap();
        std::fs::create_dir_all(root.join(".vee")).unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "baseline"]);
        let finding = |id: &str, fingerprint: &str| vee_core::Finding {
            rating: None,
            known: None,
            cited_lines: Vec::new(),
            restated_fingerprints: Vec::new(),
            suggestion: None,
            id: id.into(),
            fingerprint: fingerprint.into(),
            category: "correctness".into(),
            severity: Severity::High,
            confidence: Some(90),
            rationale: "fixture".into(),
            path: Some("src.rs".into()),
            line: Some(1),
            provenance: "model_inference".into(),
            reviewer_ids: vec!["correctness".into()],
            evidence_ids: Vec::new(),
            rule_attributions: Vec::new(),
            sample_agreement: None,
            advisory: false,
            sources: Vec::new(),
        };
        saved_fixture_review(
            root,
            "rev_a",
            vec![
                finding("find_fixed", "fp-fixed"),
                finding("find_kept", "fp-kept"),
            ],
            true,
        );
        saved_fixture_review(root, "rev_b", vec![finding("find_kept", "fp-kept")], true);
        // A later complete review that ran only another reviewer could not
        // have re-reported these findings.
        let mut subset = finding("find_other", "fp-other");
        subset.reviewer_ids = vec!["security".into()];
        saved_fixture_review(root, "rev_d", vec![subset], true);
        // A later review that did not complete reports nothing; it must not
        // mark the earlier review's findings outdated.
        saved_fixture_review(root, "rev_c", Vec::new(), false);
        let app = router(root.to_owned(), "127.0.0.1:7878".parse().unwrap());
        let detail = |uri: &'static str| {
            let app = app.clone();
            async move {
                let response = app
                    .oneshot(
                        Request::builder()
                            .uri(uri)
                            .header(header::HOST, "127.0.0.1:7878")
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert_eq!(response.status(), StatusCode::OK);
                let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                    .await
                    .unwrap();
                serde_json::from_slice::<serde_json::Value>(&body).unwrap()
            }
        };
        let earlier = detail("/api/reviews/rev_a").await;
        assert_eq!(earlier["superseded_by"]["review_id"], "rev_b", "{earlier}");
        assert_eq!(
            earlier["superseded_by"]["outdated_finding_ids"],
            serde_json::json!(["find_fixed"])
        );
        let latest = detail("/api/reviews/rev_b").await;
        assert!(latest.get("superseded_by").is_none(), "{latest}");
    }

    #[tokio::test]
    async fn finding_task_route_returns_snapshot_context_and_verification_runs() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let git = |args: &[&str]| {
            assert!(std::process::Command::new("git")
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
        std::fs::write(root.join("src.rs"), "fn a() {}\n").unwrap();
        std::fs::write(root.join(".gitignore"), "/.vee/\n").unwrap();
        std::fs::create_dir_all(root.join(".vee")).unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "baseline"]);
        std::fs::write(root.join("src.rs"), "fn a() {}\nfn b() { panic!() }\n").unwrap();
        let change_set =
            vee_application::capture_change_set(root, vee_git::ChangeScope::WorkingTree).unwrap();
        let finding = vee_core::Finding {
            rating: None,
            known: None,
            cited_lines: Vec::new(),
            restated_fingerprints: Vec::new(),
            suggestion: None,
            id: "find_drawer".into(),
            fingerprint: "fingerprint-drawer".into(),
            category: "correctness".into(),
            severity: Severity::High,
            confidence: Some(90),
            rationale: "b panics on every call. Return an error instead.".into(),
            path: Some("src.rs".into()),
            line: Some(2),
            provenance: "model_inference".into(),
            reviewer_ids: vec!["correctness".into()],
            evidence_ids: vec![],
            rule_attributions: Vec::new(),
            sample_agreement: None,
            advisory: false,
            sources: Vec::new(),
        };
        let review = ReviewResult {
            vee_version: None,
            carried_fixes: Vec::new(),
            standards_digest: None,
            carried: None,
            model_runs: None,
            sample_joining: None,
            stage_timings: None,
            schema_version: 2,
            review_id: "rev_drawer".into(),
            snapshot_id: change_set.digest.clone(),
            status: "block".into(),
            findings: vec![finding.clone()],
            policy_findings: None,
            evidence: Vec::new(),
            verification_runs: Vec::new(),
            reviewer_outcomes: Vec::new(),
            reviewer_arbitration: Vec::new(),
            analysis_complete: true,
            reasons: Vec::new(),
            gate: vee_core::GateDecision {
                schema_version: 1,
                decision_id: "gate_drawer".into(),
                snapshot_id: change_set.digest.clone(),
                effective_config_digest: "config".into(),
                policy_digest: "policy".into(),
                status: vee_core::GateStatus::Block,
                blocking_findings: vec!["find_drawer".into()],
                verification_run_ids: Vec::new(),
                evidence_digest: "evidence".into(),
                reasons: Vec::new(),
                replay_inputs: None,
            },
            change_set,
            effective_config_digest: "config".into(),
            selected_reviewers: Vec::new(),
            reviewer_context: Vec::new(),
            unreviewed_paths: Vec::new(),
            policy_profile: None,
            review_effort: None,
            effort_routing: None,
            finding_history: Default::default(),
            work_item: None,
            work_item_token_env: None,
            held_by_citations: Vec::new(),
            linked_context: Vec::new(),
            repository_index_digest: None,
            documentation_context: Vec::new(),
        };
        let mut store = open_store(root).unwrap();
        store
            .save_review(
                &review.review_id,
                &review.snapshot_id,
                &review.effective_config_digest,
                &review.status,
                &serde_json::to_string(&review).unwrap(),
                &[finding],
            )
            .unwrap();
        drop(store);
        let app = router(root.to_owned(), "127.0.0.1:7878".parse().unwrap());
        let get = |uri: &'static str| {
            app.clone().oneshot(
                Request::builder()
                    .uri(uri)
                    .header(header::HOST, "127.0.0.1:7878")
                    .body(Body::empty())
                    .unwrap(),
            )
        };
        let response = get("/api/findings/find_drawer/task").await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["schema_version"], 1);
        assert_eq!(value["task"]["review_id"], "rev_drawer");
        assert_eq!(value["task"]["snapshot_current"], true);
        assert!(value["task"]["source_context"]["content"]
            .as_str()
            .unwrap()
            .contains("panic!()"));
        assert_eq!(value["verification_runs"], serde_json::json!([]));

        let missing = get("/api/findings/find_missing/task").await.unwrap();
        assert_eq!(missing.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn saved_review_survives_impact_recomputation_failure() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let git = |args: &[&str]| {
            assert!(std::process::Command::new("git")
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
        std::fs::write(root.join("src.rs"), "pub fn stable() {}\n").unwrap();
        std::fs::create_dir_all(root.join(".vee")).unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "baseline"]);
        let change_set =
            vee_application::capture_change_set(root, vee_git::ChangeScope::WorkingTree).unwrap();
        let review = ReviewResult {
            vee_version: None,
            carried_fixes: Vec::new(),
            standards_digest: None,
            carried: None,
            model_runs: None,
            sample_joining: None,
            stage_timings: None,
            schema_version: 2,
            review_id: "rev_saved".into(),
            snapshot_id: change_set.digest.clone(),
            status: "pass".into(),
            findings: Vec::new(),
            policy_findings: None,
            evidence: Vec::new(),
            verification_runs: Vec::new(),
            reviewer_outcomes: Vec::new(),
            reviewer_arbitration: Vec::new(),
            analysis_complete: true,
            reasons: Vec::new(),
            gate: vee_core::GateDecision {
                schema_version: 1,
                decision_id: "gate_saved".into(),
                snapshot_id: change_set.digest.clone(),
                effective_config_digest: "config".into(),
                policy_digest: "policy".into(),
                status: vee_core::GateStatus::Pass,
                blocking_findings: Vec::new(),
                verification_run_ids: Vec::new(),
                evidence_digest: "evidence".into(),
                reasons: Vec::new(),
                replay_inputs: None,
            },
            change_set,
            effective_config_digest: "config".into(),
            selected_reviewers: Vec::new(),
            reviewer_context: Vec::new(),
            unreviewed_paths: Vec::new(),
            policy_profile: None,
            review_effort: None,
            effort_routing: None,
            finding_history: Default::default(),
            work_item: None,
            work_item_token_env: None,
            held_by_citations: Vec::new(),
            linked_context: Vec::new(),
            repository_index_digest: None,
            documentation_context: Vec::new(),
        };
        let mut store = open_store(root).unwrap();
        store
            .save(
                &review.review_id,
                &review.snapshot_id,
                &review.effective_config_digest,
                &review.status,
                &serde_json::to_string(&review).unwrap(),
            )
            .unwrap();
        drop(store);

        // Keep the source bytes and snapshot identity intact, but remove Git metadata
        // so the capture check succeeds while semantic impact analysis fails.
        std::fs::rename(root.join(".git"), root.join(".git-hidden")).unwrap();

        let response = router(root.to_owned(), "127.0.0.1:7878".parse().unwrap())
            .oneshot(
                Request::builder()
                    .uri("/api/reviews/rev_saved")
                    .header(header::HOST, "127.0.0.1:7878")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["review"]["review_id"], "rev_saved");
        assert_eq!(value["impact"]["coverage_complete"], false);
        assert_eq!(value["snapshot_current"], false);
        assert!(value.get("risk").is_none());
        assert_eq!(
            value["impact"]["schema_version"],
            vee_application::IMPACT_SCHEMA_VERSION
        );
        assert!(value["impact"]["limitations"][0]
            .as_str()
            .unwrap()
            .contains("impact could not be recomputed"));
    }

    #[tokio::test]
    async fn non_loopback_ui_binding_is_rejected_even_with_opt_in() {
        let error = serve(
            PathBuf::from("."),
            "192.0.2.1:7878".parse().unwrap(),
            true,
            "test-token".into(),
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("serve TLS directly"));
    }

    #[tokio::test]
    async fn wildcard_network_bind_is_rejected() {
        let error = serve(
            PathBuf::from("."),
            "0.0.0.0:7878".parse().unwrap(),
            true,
            "test-token".into(),
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("specific interface address"));
    }

    fn github_provider() -> Arc<vee_hosting::github::GitHubAdapter> {
        Arc::new(
            vee_hosting::github::GitHubAdapter::new(
                vee_hosting::github::GitHubConfig::new(
                    "https://api.github.com",
                    "token".into(),
                    "secret".into(),
                )
                .unwrap(),
            )
            .unwrap(),
        )
    }

    /// A self-signed certificate for 127.0.0.1, written with an owner-only key.
    fn tls_files(directory: &std::path::Path) -> (tls::TlsFiles, String) {
        let certified = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
        let certificate = directory.join("cert.pem");
        let private_key = directory.join("key.pem");
        let pem = certified.cert.pem();
        std::fs::write(&certificate, &pem).unwrap();
        std::fs::write(&private_key, certified.key_pair.serialize_pem()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&private_key, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        (
            tls::TlsFiles {
                certificate,
                private_key,
            },
            pem,
        )
    }

    #[test]
    fn binding_beyond_loopback_needs_the_opt_in_and_tls() {
        let directory = tempfile::tempdir().unwrap();
        let (files, _) = tls_files(directory.path());
        let config = tls::server_config(&files).unwrap();
        let listen = |address: &str, allow_network, tls: bool| WebhookListen {
            address: address.parse().unwrap(),
            allow_network,
            tls: tls.then(|| config.clone()),
        };
        assert_eq!(
            webhook_listen_refusal(&listen("127.0.0.1:7878", false, false)),
            None
        );
        assert_eq!(
            webhook_listen_refusal(&listen("[::1]:7878", false, true)),
            None
        );
        for (address, allow_network, tls) in [
            ("192.0.2.1:7878", false, true),
            ("192.0.2.1:7878", true, false),
            ("0.0.0.0:7878", true, false),
            ("0.0.0.0:7878", false, true),
        ] {
            assert!(
                webhook_listen_refusal(&listen(address, allow_network, tls)).is_some(),
                "{address} allow_network={allow_network} tls={tls}"
            );
        }
        assert_eq!(
            webhook_listen_refusal(&listen("0.0.0.0:7878", true, true)),
            None
        );
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let error = runtime
            .block_on(serve_with_webhooks(
                PathBuf::from("."),
                listen("192.0.2.1:7878", true, false),
                github_provider(),
                Arc::new(|_: &vee_hosting::WebhookEnvelope| Ok(())),
            ))
            .unwrap_err();
        assert!(error.to_string().contains("plaintext"), "{error}");
    }

    #[test]
    fn a_private_key_others_can_read_or_a_wrong_pair_is_refused() {
        let directory = tempfile::tempdir().unwrap();
        let (files, _) = tls_files(directory.path());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&files.private_key, std::fs::Permissions::from_mode(0o644))
                .unwrap();
            let error = tls::server_config(&files).unwrap_err();
            assert!(format!("{error:#}").contains("chmod 600"), "{error:#}");
            std::fs::set_permissions(&files.private_key, std::fs::Permissions::from_mode(0o600))
                .unwrap();
        }
        let other = tempfile::tempdir().unwrap();
        let (other_files, _) = tls_files(other.path());
        let mismatched = tls::TlsFiles {
            certificate: files.certificate.clone(),
            private_key: other_files.private_key,
        };
        let error = tls::server_config(&mismatched).unwrap_err();
        assert!(format!("{error:#}").contains("does not match"), "{error:#}");
        std::fs::write(&files.certificate, "not a certificate").unwrap();
        assert!(tls::server_config(&files).is_err());
    }

    #[test]
    fn the_webhook_server_serves_https_and_survives_a_stalled_client() {
        let directory = tempfile::tempdir().unwrap();
        let (files, pem) = tls_files(directory.path());
        let config = tls::server_config(&files).unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let address: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
        let server = runtime.spawn(serve_with_webhooks(
            directory.path().to_owned(),
            WebhookListen {
                address,
                allow_network: false,
                tls: Some(config),
            },
            github_provider(),
            Arc::new(|_: &vee_hosting::WebhookEnvelope| Ok(())),
        ));
        // A client that connects and never starts its handshake.
        let stalled = loop {
            match std::net::TcpStream::connect(address) {
                Ok(stream) => break stream,
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(20)),
            }
        };
        let client = reqwest::blocking::Client::builder()
            .add_root_certificate(reqwest::Certificate::from_pem(pem.as_bytes()).unwrap())
            .https_only(true)
            .build()
            .unwrap();
        let response = client
            .get(format!("https://{address}/api/health"))
            .send()
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        assert_eq!(response.text().unwrap(), r#"{"status":"ok"}"#);
        // Plain HTTP gets no answer from the TLS listener.
        assert!(
            reqwest::blocking::get(format!("http://{address}/api/health"))
                .map(|response| !response.status().is_success())
                .unwrap_or(true)
        );
        drop(stalled);
        drop(client);
        server.abort();
    }
}
