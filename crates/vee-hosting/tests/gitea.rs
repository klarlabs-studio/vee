//! The Gitea (and Forgejo) adapter against a fake server that keeps pull
//! request state (comments, reviews, statuses) across requests, so
//! republishing can be checked for duplicates (ADR 0056). Each fake server
//! stops when its test ends.

use hmac::{Hmac, Mac};
use serde_json::{json, Value};
use sha2::Sha256;
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
};
use vee_hosting::{
    gitea::{GiteaAdapter, GiteaConfig},
    CheckConclusion, CheckRun, CheckStatus, DiffSide, FileChange, GitHostingProvider, HostingError,
    PullRequestApprovalProvider, PullRequestContextProvider, PullRequestRef,
    PullRequestReviewIssuesProvider, PullRequestState, RepositoryRef, ReviewPublication,
    ReviewThread, ThreadResolution,
};

const HEAD: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const BASE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const REPO: &str = "/api/v1/repos/team/service";
const BOT: &str = "vee-bot";

struct Reply {
    status: &'static str,
    content_type: &'static str,
    body: String,
}

fn ok(body: Value) -> Reply {
    Reply {
        status: "200 OK",
        content_type: "application/json",
        body: body.to_string(),
    }
}

fn created(body: Value) -> Reply {
    Reply {
        status: "201 Created",
        content_type: "application/json",
        body: body.to_string(),
    }
}

fn status(status: &'static str) -> Reply {
    Reply {
        status,
        content_type: "application/json",
        body: String::new(),
    }
}

/// What the fake server knows about pull request 7.
struct Server {
    head: String,
    state: String,
    merged: bool,
    next_id: u64,
    issue_comments: Vec<Value>,
    reviews: Vec<Value>,
    review_comments: Vec<Value>,
    statuses: BTreeMap<String, Value>,
    /// Whether the token's user may dismiss reviews.
    may_dismiss: bool,
}

impl Server {
    fn new() -> Self {
        Self {
            head: HEAD.into(),
            state: "open".into(),
            merged: false,
            next_id: 100,
            issue_comments: Vec::new(),
            reviews: Vec::new(),
            review_comments: Vec::new(),
            statuses: BTreeMap::new(),
            may_dismiss: true,
        }
    }

    fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn pull_request(&self) -> Value {
        json!({
            "number": 7, "title": "Improve validation", "body": "Details",
            "state": self.state, "merged": self.merged,
            "html_url": "https://git.example.com/team/service/pulls/7",
            "user": {"login": "ana"},
            "base": {"ref": "main", "sha": BASE},
            "head": {"ref": "feature", "sha": self.head},
        })
    }

    fn comment(&mut self, login: &str, body: &str) -> Value {
        json!({
            "id": self.id(), "body": body, "user": {"login": login},
            "created_at": "2026-12-01T10:00:00Z", "updated_at": "2026-12-01T10:00:00Z",
            "html_url": "https://git.example.com/team/service/pulls/7#issuecomment-1",
        })
    }

    fn create_review(&mut self, body: &Value) -> Reply {
        let id = self.id();
        let state = match body["event"].as_str().unwrap_or_default() {
            "APPROVED" => "APPROVED",
            "REQUEST_CHANGES" => "REQUEST_CHANGES",
            _ => "COMMENT",
        };
        let review = json!({
            "id": id, "user": {"login": BOT}, "state": state, "body": body["body"],
            "commit_id": body["commit_id"], "stale": false, "dismissed": false,
            "comments_count": body["comments"].as_array().map_or(0, Vec::len),
        });
        for comment in body["comments"].as_array().cloned().unwrap_or_default() {
            let comment_id = self.id();
            self.review_comments.push(json!({
                "id": comment_id, "pull_request_review_id": id,
                "body": comment["body"], "path": comment["path"],
                "position": comment["new_position"], "original_position": comment["old_position"],
                "user": {"login": BOT}, "commit_id": body["commit_id"],
                "created_at": "2026-12-01T10:00:00Z", "updated_at": "2026-12-01T10:00:00Z",
                "html_url": format!("https://git.example.com/team/service/pulls/7/files#issuecomment-{comment_id}"),
            }));
        }
        self.reviews.push(review.clone());
        ok(review)
    }

    fn edit_comment(&mut self, id: u64, body: &Value) -> Reply {
        let text = body["body"].clone();
        for comment in self
            .issue_comments
            .iter_mut()
            .chain(self.review_comments.iter_mut())
        {
            if comment["id"] == id {
                comment["body"] = text;
                return ok(comment.clone());
            }
        }
        status("404 Not Found")
    }

    fn handle(&mut self, line: &str, body: &str) -> Reply {
        let (method, target) = line
            .split_once(' ')
            .map(|(method, rest)| (method, rest.split(' ').next().unwrap_or_default()))
            .unwrap_or_default();
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let body: Value = serde_json::from_str(body).unwrap_or(Value::Null);
        let pulls = format!("{REPO}/pulls/7");
        let page_one =
            !query.contains("page=") || query.contains("page=1&") || query.ends_with("page=1");
        match (method, path) {
            ("GET", "/api/v1/user") => ok(json!({"id": 9, "login": BOT})),
            ("GET", p) if p == pulls => ok(self.pull_request()),
            ("GET", p) if p == format!("{pulls}/files") => ok(if page_one {
                json!([
                    {"filename": "src/lib.rs", "status": "changed", "additions": 2, "deletions": 0},
                    {"filename": "src/new.rs", "previous_filename": "src/old.rs", "status": "renamed", "additions": 0, "deletions": 0},
                ])
            } else {
                json!([])
            }),
            ("GET", p) if p == format!("{REPO}/pulls/7.diff") => Reply {
                status: "200 OK",
                content_type: "text/plain",
                body: "diff --git a/src/lib.rs b/src/lib.rs\nindex 1..2 100644\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,2 +1,3 @@\n fn a() {}\n+fn b() {}\n+fn c() {}\n".into(),
            },
            ("GET", p) if p == format!("{REPO}/issues/7/comments") => {
                ok(Value::Array(self.issue_comments.clone()))
            }
            ("POST", p) if p == format!("{REPO}/issues/7/comments") => {
                let comment = self.comment(BOT, body["body"].as_str().unwrap_or_default());
                self.issue_comments.push(comment.clone());
                created(comment)
            }
            ("PATCH", p) if p.starts_with(&format!("{REPO}/issues/comments/")) => {
                let id = p.rsplit('/').next().unwrap().parse().unwrap();
                self.edit_comment(id, &body)
            }
            ("GET", p) if p == format!("{pulls}/reviews") => ok(if page_one {
                Value::Array(self.reviews.clone())
            } else {
                json!([])
            }),
            ("POST", p) if p == format!("{pulls}/reviews") => {
                if self.state != "open" {
                    return status("422 Unprocessable Entity");
                }
                self.create_review(&body)
            }
            ("GET", p) if p.starts_with(&format!("{pulls}/reviews/")) && p.ends_with("/comments") => {
                let id: u64 = p.split('/').rev().nth(1).unwrap().parse().unwrap();
                ok(Value::Array(
                    self.review_comments
                        .iter()
                        .filter(|comment| comment["pull_request_review_id"] == id)
                        .cloned()
                        .collect(),
                ))
            }
            ("POST", p) if p.starts_with(&format!("{pulls}/reviews/")) && p.ends_with("/dismissals") => {
                if !self.may_dismiss {
                    return status("403 Forbidden");
                }
                let id: u64 = p.split('/').rev().nth(1).unwrap().parse().unwrap();
                let Some(review) = self.reviews.iter_mut().find(|review| review["id"] == id) else {
                    return status("404 Not Found");
                };
                review["dismissed"] = json!(true);
                ok(review.clone())
            }
            ("POST", p) if p.starts_with(&format!("{REPO}/statuses/")) => {
                self.statuses
                    .insert(body["context"].as_str().unwrap().to_owned(), body.clone());
                created(body)
            }
            _ => status("404 Not Found"),
        }
    }
}

/// A fake server on loopback; it stops and joins its thread when dropped.
struct FakeHost {
    address: SocketAddr,
    server: Arc<Mutex<Server>>,
    requests: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl FakeHost {
    fn start(server: Server) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = Arc::new(Mutex::new(server));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let worker = {
            let (server, requests, stop) = (server.clone(), requests.clone(), stop.clone());
            thread::spawn(move || {
                for stream in listener.incoming() {
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    let Ok(mut stream) = stream else { continue };
                    let request = read_request(&mut stream);
                    let line = request.lines().next().unwrap_or_default().to_owned();
                    let body = request.split_once("\r\n\r\n").map_or("", |(_, body)| body);
                    let reply = server.lock().unwrap().handle(&line, body);
                    requests.lock().unwrap().push(request.clone());
                    let response = format!(
                        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        reply.status,
                        reply.content_type,
                        reply.body.len(),
                        reply.body
                    );
                    let _ = stream.write_all(response.as_bytes());
                    let _ = stream.flush();
                }
            })
        };
        Self {
            address,
            server,
            requests,
            stop,
            worker: Some(worker),
        }
    }

    fn adapter(&self) -> GiteaAdapter {
        self.adapter_with_secret("")
    }

    fn adapter_with_secret(&self, secret: &str) -> GiteaAdapter {
        GiteaAdapter::new(
            GiteaConfig::new(&format!("http://{}/", self.address), "token".into())
                .unwrap()
                .with_webhook_secret(secret.into()),
        )
        .unwrap()
    }

    fn reference(&self) -> PullRequestRef {
        PullRequestRef {
            repository: RepositoryRef {
                host: "127.0.0.1".into(),
                full_name: "team/service".into(),
            },
            number: 7,
        }
    }

    fn lines(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .map(|request| request.lines().next().unwrap_or_default().to_owned())
            .collect()
    }

    fn writes(&self) -> Vec<String> {
        self.lines()
            .into_iter()
            .filter(|line| !line.starts_with("GET "))
            .map(|line| line.rsplit_once(' ').unwrap().0.to_owned())
            .collect()
    }

    fn clear(&self) {
        self.requests.lock().unwrap().clear();
    }
}

impl Drop for FakeHost {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.address);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn read_request(stream: &mut TcpStream) -> String {
    let mut request = Vec::new();
    let mut buffer = [0u8; 4096];
    while let Ok(read) = stream.read(&mut buffer) {
        request.extend_from_slice(&buffer[..read]);
        let Some(end) = request.windows(4).position(|window| window == b"\r\n\r\n") else {
            if read == 0 {
                break;
            }
            continue;
        };
        let headers = String::from_utf8_lossy(&request[..end]).to_ascii_lowercase();
        let length = headers
            .lines()
            .find_map(|line| line.strip_prefix("content-length:"))
            .and_then(|value| value.trim().parse::<usize>().ok())
            .unwrap_or(0);
        if request.len() >= end + 4 + length || read == 0 {
            break;
        }
    }
    String::from_utf8_lossy(&request).into_owned()
}

fn revision() -> String {
    format!("{BASE}:{HEAD}")
}

fn publication(
    reference: &PullRequestRef,
    review: &str,
    conclusion: CheckConclusion,
    threads: &[(&str, &str, ThreadResolution)],
) -> ReviewPublication {
    ReviewPublication {
        pull_request: reference.clone(),
        expected_revision: revision(),
        check: CheckRun {
            pull_request: reference.clone(),
            external_id: review.into(),
            name: "Vee".into(),
            status: CheckStatus::Completed,
            conclusion: Some(conclusion),
            title: "Vee blocked".into(),
            summary: "- One high severity finding".into(),
            snapshot_id: "snapshot-1".into(),
            idempotency_key: review.into(),
        },
        threads: threads
            .iter()
            .map(|(fingerprint, body, resolution)| ReviewThread {
                pull_request: reference.clone(),
                fingerprint: (*fingerprint).into(),
                path: "src/lib.rs".into(),
                line: 2,
                side: DiffSide::New,
                body: (*body).into(),
                resolution: *resolution,
                snapshot_id: "snapshot-1".into(),
                idempotency_key: format!("{review}:{fingerprint}"),
                suggestion: None,
            })
            .collect(),
    }
}

#[test]
fn reads_pull_request_context_with_patches_bound_to_the_revision() {
    let host = FakeHost::start(Server::new());
    let adapter = host.adapter();
    let reference = host.reference();

    let snapshot = adapter.get_pull_request_context(&reference).unwrap();
    assert_eq!(snapshot.state, PullRequestState::Open);
    assert_eq!(
        (snapshot.base_oid.as_str(), snapshot.head_oid.as_str()),
        (BASE, HEAD)
    );
    assert_eq!(snapshot.revision, revision());
    assert_eq!(snapshot.body.as_deref(), Some("Details"));

    let files = adapter
        .list_pull_request_context_files(&reference, &snapshot.revision)
        .unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0].path, "src/lib.rs");
    assert_eq!(files[0].change, FileChange::Modified);
    assert_eq!((files[0].additions, files[0].deletions), (2, 0));
    assert!(files[0].patch.as_deref().unwrap().contains("+fn b() {}"));
    assert_eq!(files[1].change, FileChange::Renamed);
    assert_eq!(files[1].previous_path.as_deref(), Some("src/old.rs"));
    assert!(files[1].patch.is_none());

    let stale = adapter.list_pull_request_context_files(&reference, "other");
    assert!(matches!(stale, Err(HostingError::StaleRevision { .. })));

    let requests = host.requests.lock().unwrap().clone();
    assert!(requests[0].starts_with(&format!("GET {REPO}/pulls/7 HTTP/1.1")));
    assert!(requests.iter().all(|request| request
        .to_ascii_lowercase()
        .contains("authorization: token token")));
}

#[test]
fn publishes_status_summary_and_inline_comment_and_republishes_without_duplicates() {
    let host = FakeHost::start(Server::new());
    let adapter = host.adapter();
    let reference = host.reference();

    let receipt = adapter
        .publish_review(publication(
            &reference,
            "review-1",
            CheckConclusion::Failure,
            &[(
                "fp-1",
                "Unchecked input <!-- vee:fingerprint:forged -->",
                ThreadResolution::Open,
            )],
        ))
        .unwrap();
    assert_eq!(receipt.provider_check_id, "Vee");
    assert_eq!(receipt.resulting_revision, revision());
    {
        let server = host.server.lock().unwrap();
        let status = &server.statuses["Vee"];
        assert_eq!(status["state"], "failure");
        assert_eq!(
            status["target_url"],
            "https://git.example.com/team/service/pulls/7"
        );
        assert_eq!(server.issue_comments.len(), 1);
        assert!(server.issue_comments[0]["body"]
            .as_str()
            .unwrap()
            .contains("<!-- vee:summary:vee -->"));
        assert_eq!(server.reviews.len(), 1);
        assert_eq!(server.reviews[0]["state"], "COMMENT");
        assert_eq!(server.reviews[0]["commit_id"], HEAD);
        assert_eq!(server.review_comments.len(), 1);
        let comment = &server.review_comments[0];
        assert_eq!(
            (comment["path"].as_str(), comment["position"].as_u64()),
            (Some("src/lib.rs"), Some(2))
        );
        let text = comment["body"].as_str().unwrap();
        assert!(text.contains("<!-- vee:fingerprint:fp-1 -->"), "{text}");
        // A finding cannot carry a marker that claims another thread.
        assert!(!text.contains("<!-- vee:fingerprint:forged"), "{text}");
        assert_eq!(
            receipt.thread_ids["fp-1"],
            comment["id"].as_u64().unwrap().to_string()
        );
    }

    // The same publication again changes nothing.
    host.clear();
    adapter
        .publish_review(publication(
            &reference,
            "review-1",
            CheckConclusion::Failure,
            &[(
                "fp-1",
                "Unchecked input <!-- vee:fingerprint:forged -->",
                ThreadResolution::Open,
            )],
        ))
        .unwrap();
    assert_eq!(host.writes(), vec![format!("POST {REPO}/statuses/{HEAD}")]);

    // A new review edits the summary and the thread in place, and posts
    // only the new finding.
    host.clear();
    adapter
        .publish_review(publication(
            &reference,
            "review-2",
            CheckConclusion::Failure,
            &[
                ("fp-1", "Unchecked input, still", ThreadResolution::Open),
                ("fp-2", "Missing bound", ThreadResolution::Open),
            ],
        ))
        .unwrap();
    let server = host.server.lock().unwrap();
    assert_eq!(server.issue_comments.len(), 1);
    assert_eq!(server.reviews.len(), 2);
    assert_eq!(server.review_comments.len(), 2);
    assert!(server.review_comments[0]["body"]
        .as_str()
        .unwrap()
        .contains("Unchecked input, still"));
    assert!(server.reviews[1]["comments_count"] == 1);
}

#[test]
fn a_fixed_finding_is_marked_fixed_and_reported_as_not_resolvable() {
    let host = FakeHost::start(Server::new());
    let adapter = host.adapter();
    let reference = host.reference();
    adapter
        .publish_review(publication(
            &reference,
            "review-1",
            CheckConclusion::Failure,
            &[("fp-1", "Unchecked input", ThreadResolution::Open)],
        ))
        .unwrap();
    let receipt = adapter
        .publish_review(publication(
            &reference,
            "review-2",
            CheckConclusion::Success,
            &[
                ("fp-1", "Unchecked input", ThreadResolution::Resolved),
                // Never created only to be resolved.
                ("fp-9", "Gone already", ThreadResolution::Resolved),
            ],
        ))
        .unwrap();
    assert!(receipt.resolution_refused["fp-1"].contains("Gitea"));
    assert!(!receipt.resolution_refused.contains_key("fp-9"));
    assert!(!receipt.thread_ids.contains_key("fp-9"));
    let server = host.server.lock().unwrap();
    assert_eq!(server.review_comments.len(), 1);
    assert!(server.review_comments[0]["body"]
        .as_str()
        .unwrap()
        .starts_with("**Fixed**"));
    assert_eq!(server.statuses["Vee"]["state"], "success");
}

#[test]
fn someone_elses_comment_with_a_marker_is_not_adopted() {
    let mut server = Server::new();
    let forged = server.comment("mallory", "x <!-- vee:summary:vee -->");
    server.issue_comments.push(forged);
    let host = FakeHost::start(server);
    host.adapter()
        .publish_review(publication(
            &host.reference(),
            "review-1",
            CheckConclusion::Neutral,
            &[],
        ))
        .unwrap();
    let server = host.server.lock().unwrap();
    assert_eq!(server.issue_comments.len(), 2);
    assert_eq!(
        server.issue_comments[0]["body"],
        "x <!-- vee:summary:vee -->"
    );
    // A neutral check never reads as a success.
    assert_eq!(server.statuses["Vee"]["state"], "warning");
}

#[test]
fn refuses_to_publish_a_stale_or_closed_pull_request() {
    let host = FakeHost::start(Server::new());
    let adapter = host.adapter();
    let reference = host.reference();
    let mut stale = publication(&reference, "review-1", CheckConclusion::Success, &[]);
    stale.expected_revision = "other".into();
    assert!(matches!(
        adapter.publish_review(stale),
        Err(HostingError::StaleRevision { .. })
    ));
    host.server.lock().unwrap().state = "closed".into();
    assert!(adapter
        .publish_review(publication(
            &reference,
            "review-1",
            CheckConclusion::Success,
            &[]
        ))
        .is_err());
    assert!(host.writes().is_empty());
}

#[test]
fn reads_review_issues_back_as_untrusted_context() {
    let mut server = Server::new();
    let general = server.comment("ana", "Please add a test.");
    server.issue_comments.push(general);
    server.create_review(&json!({
        "event": "COMMENT", "body": "", "commit_id": HEAD,
        "comments": [{"path": "src/lib.rs", "body": "Off by one", "new_position": 3, "old_position": 0}],
    }));
    server.review_comments[0]["user"] = json!({"login": "bo"});
    let host = FakeHost::start(server);
    let issues = host
        .adapter()
        .list_pull_request_review_issues(&host.reference())
        .unwrap();
    assert_eq!(issues.provider, "gitea");
    assert!(issues.complete && !issues.gate_eligible);
    assert_eq!(issues.revision, revision());
    assert_eq!(issues.issues.len(), 2);
    let inline = issues
        .issues
        .iter()
        .find(|issue| issue.path.is_some())
        .unwrap();
    assert_eq!(
        (
            inline.author.as_deref(),
            inline.line,
            inline.side,
            inline.body.as_str()
        ),
        (Some("bo"), Some(3), Some(DiffSide::New), "Off by one")
    );
    assert!(issues
        .issues
        .iter()
        .all(|issue| issue.classification == "untrusted_external_review"));
}

#[test]
fn approves_the_reviewed_head_reads_it_back_and_withdraws() {
    let host = FakeHost::start(Server::new());
    let adapter = host.adapter();
    let reference = host.reference();
    assert!(!adapter.own_approval_stands(&reference).unwrap());
    adapter
        .approve_head(&reference, HEAD, "Vee approves this head")
        .unwrap();
    assert!(adapter.own_approval_stands(&reference).unwrap());
    {
        let server = host.server.lock().unwrap();
        assert_eq!(server.reviews[0]["state"], "APPROVED");
        assert_eq!(server.reviews[0]["commit_id"], HEAD);
    }
    adapter
        .withdraw_approval(&reference, "no longer eligible")
        .unwrap();
    assert!(!adapter.own_approval_stands(&reference).unwrap());
    // Nothing left to withdraw: no request is written.
    host.clear();
    adapter.withdraw_approval(&reference, "again").unwrap();
    assert!(host.writes().is_empty());
}

#[test]
fn refuses_to_approve_a_moved_head_and_reports_a_refused_withdrawal() {
    let host = FakeHost::start(Server::new());
    let adapter = host.adapter();
    let reference = host.reference();
    let moved = "cccccccccccccccccccccccccccccccccccccccc";
    assert!(matches!(
        adapter.approve_head(&reference, moved, "m"),
        Err(HostingError::StaleRevision { .. })
    ));
    adapter.approve_head(&reference, HEAD, "m").unwrap();
    host.server.lock().unwrap().may_dismiss = false;
    assert!(matches!(
        adapter.withdraw_approval(&reference, "m"),
        Err(HostingError::Unauthorized)
    ));
}

fn sign(secret: &str, body: &[u8]) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(body);
    mac.finalize()
        .into_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn webhook_body(action: &str) -> Vec<u8> {
    json!({
        "action": action, "number": 7,
        "pull_request": {"number": 7, "base": {"sha": BASE}, "head": {"sha": HEAD}},
        "repository": {"full_name": "team/service"},
    })
    .to_string()
    .into_bytes()
}

fn headers(pairs: &[(&str, String)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(name, value)| ((*name).to_owned(), value.clone()))
        .collect()
}

#[test]
fn verifies_signed_webhooks_and_normalizes_pull_request_events() {
    let host = FakeHost::start(Server::new());
    let adapter = host.adapter_with_secret("s3cret");
    for (action, expected) in [
        ("opened", Some("opened")),
        ("reopened", Some("reopened")),
        ("synchronized", Some("synchronize")),
        ("closed", Some("closed")),
        ("edited", Some("edited")),
        ("label_updated", None),
    ] {
        let body = webhook_body(action);
        let envelope = adapter
            .verify_webhook(
                &headers(&[
                    ("X-Gitea-Event", "pull_request".into()),
                    ("X-Gitea-Delivery", "d-1".into()),
                    ("X-Gitea-Signature", sign("s3cret", &body)),
                ]),
                &body,
            )
            .unwrap();
        assert_eq!(envelope.provider, "gitea");
        assert_eq!(envelope.event_type, "pull_request");
        assert_eq!(envelope.action.as_deref(), expected, "{action}");
        assert_eq!(envelope.event_id, "d-1");
        assert_eq!(envelope.head_oid.as_deref(), Some(HEAD));
        let pull_request = envelope.pull_request.unwrap();
        assert_eq!(pull_request.repository.host, adapter.repository_host());
        assert_eq!(
            (
                pull_request.repository.full_name.as_str(),
                pull_request.number
            ),
            ("team/service", 7)
        );
    }
    // Forgejo names its headers after itself.
    let body = webhook_body("synchronized");
    let envelope = adapter
        .verify_webhook(
            &headers(&[
                ("X-Forgejo-Event", "pull_request".into()),
                ("X-Forgejo-Delivery", "d-2".into()),
                ("X-Forgejo-Signature", sign("s3cret", &body)),
            ]),
            &body,
        )
        .unwrap();
    assert_eq!(envelope.action.as_deref(), Some("synchronize"));
}

#[test]
fn rejects_unsigned_tampered_or_wrongly_signed_webhooks() {
    let host = FakeHost::start(Server::new());
    let body = webhook_body("opened");
    let event = ("X-Gitea-Event", "pull_request".to_owned());
    let unconfigured = host.adapter();
    assert!(unconfigured
        .verify_webhook(
            &headers(&[event.clone(), ("X-Gitea-Signature", sign("", &body))]),
            &body
        )
        .is_err());
    let adapter = host.adapter_with_secret("s3cret");
    assert!(adapter
        .verify_webhook(&headers(std::slice::from_ref(&event)), &body)
        .is_err());
    assert!(adapter
        .verify_webhook(
            &headers(&[event.clone(), ("X-Gitea-Signature", sign("other", &body))]),
            &body
        )
        .is_err());
    let mut tampered = body.clone();
    tampered[5] ^= 1;
    assert!(adapter
        .verify_webhook(
            &headers(&[event, ("X-Gitea-Signature", sign("s3cret", &body))]),
            &tampered
        )
        .is_err());
}

#[test]
fn a_repository_on_another_server_or_with_a_bad_name_is_refused() {
    let host = FakeHost::start(Server::new());
    let adapter = host.adapter();
    let mut elsewhere = host.reference();
    elsewhere.repository.host = "git.other.example".into();
    assert!(adapter.get_pull_request_context(&elsewhere).is_err());
    let mut nested = host.reference();
    nested.repository.full_name = "team/sub/service".into();
    assert!(adapter.get_pull_request_context(&nested).is_err());
    assert!(host.lines().is_empty());
    assert!(GiteaConfig::new("http://git.example.com/", "t".into()).is_err());
    assert!(GiteaConfig::new("https://git.example.com/", " ".into()).is_err());
}
