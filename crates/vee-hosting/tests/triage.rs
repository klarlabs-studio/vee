//! Open pull request listings for triage (ADR 0051), against fake hosts that
//! answer by request line.

use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
    thread,
};
use vee_hosting::{
    github::{GitHubAdapter, GitHubConfig},
    gitlab::{GitLabAdapter, GitLabConfig},
    PullRequestConversationProvider, RepositoryRef,
};

type Route = (&'static str, String);

/// A host that answers each request with the body of the first route whose
/// prefix starts the request line ("METHOD /path"), and 404 otherwise.
fn fake_host(routes: Vec<Route>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&requests);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let request = read_request(&mut stream);
            let line = request.lines().next().unwrap_or_default().to_owned();
            recorded.lock().unwrap().push(request);
            let (status, body) = routes
                .iter()
                .find(|(prefix, _)| line.starts_with(prefix))
                .map(|(_, body)| ("200 OK", body.as_str()))
                .unwrap_or(("404 Not Found", "{}"));
            write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    (address.to_string(), requests)
}

fn read_request(stream: &mut std::net::TcpStream) -> String {
    let mut request = Vec::new();
    let mut buffer = [0u8; 4096];
    loop {
        let read = stream.read(&mut buffer).unwrap();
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

#[test]
fn github_lists_open_pull_requests_with_reviewers_and_labels() {
    let listing = serde_json::json!([
        {"number": 7, "title": "Add cache", "draft": false, "user": {"login": "dev", "type": "User"},
         "created_at": "2026-12-01T10:00:00Z", "updated_at": "2026-12-02T10:00:00Z",
         "head": {"sha": "abc"}, "requested_reviewers": [{"login": "alice"}],
         "requested_teams": [{"slug": "core"}], "labels": [{"name": "vee:gate:block"}]},
        {"number": 8, "title": "Bump", "draft": true, "user": {"login": "renovate[bot]", "type": "Bot"},
         "created_at": "2026-12-03T10:00:00Z", "updated_at": "2026-12-03T10:00:00Z",
         "head": {"sha": "def"}, "requested_reviewers": [], "labels": []}
    ]);
    let (address, requests) = fake_host(vec![("GET /repos/acme/app/pulls?", listing.to_string())]);
    let adapter = GitHubAdapter::new(
        GitHubConfig::new(&format!("http://{address}"), "token".into(), String::new()).unwrap(),
    )
    .unwrap();
    let repository = RepositoryRef {
        host: "127.0.0.1".into(),
        full_name: "acme/app".into(),
    };
    let open = adapter.open_pull_requests(&repository, 10).unwrap();
    assert_eq!(open.len(), 2);
    assert_eq!(open[0].number, 7);
    assert_eq!(open[0].author, "dev");
    assert!(!open[0].author_is_bot && !open[0].draft);
    assert_eq!(open[0].requested_reviewers, ["alice", "core"]);
    assert_eq!(open[0].labels, ["vee:gate:block"]);
    assert_eq!(open[0].head_oid, "abc");
    assert!(open[1].author_is_bot && open[1].draft);
    let line = requests.lock().unwrap()[0]
        .lines()
        .next()
        .unwrap()
        .to_owned();
    assert!(line.contains("state=open"), "{line}");
}

#[test]
fn gitlab_lists_open_merge_requests_with_reviewers_and_labels() {
    let listing = serde_json::json!([
        {"iid": 3, "title": "Draft: refactor", "draft": true, "author": {"username": "dev", "bot": false},
         "created_at": "2026-12-01T10:00:00Z", "updated_at": "2026-12-02T10:00:00Z",
         "sha": "abc", "reviewers": [{"username": "alice"}], "labels": ["vee:risk:high"]}
    ]);
    let (address, requests) = fake_host(vec![(
        "GET /api/v4/projects/group%2Fapp/merge_requests?",
        listing.to_string(),
    )]);
    let adapter = GitLabAdapter::new(
        GitLabConfig::new(&format!("http://{address}/api/v4"), "token".into()).unwrap(),
    )
    .unwrap();
    let repository = RepositoryRef {
        host: "127.0.0.1".into(),
        full_name: "group/app".into(),
    };
    let open = adapter.open_pull_requests(&repository, 10).unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].number, 3);
    assert_eq!(open[0].author, "dev");
    assert!(open[0].draft);
    assert_eq!(open[0].requested_reviewers, ["alice"]);
    assert_eq!(open[0].labels, ["vee:risk:high"]);
    let line = requests.lock().unwrap()[0]
        .lines()
        .next()
        .unwrap()
        .to_owned();
    assert!(line.contains("state=opened"), "{line}");
}
