//! Documentation pages as review context (ADR 0055): Confluence, Notion and Figma,
//! against fake hosts that answer by request line.

use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
    thread,
};
use vee_hosting::documents::{
    parse_page_url, ConfluenceAdapter, FigmaAdapter, NotionAdapter, PageRef,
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
fn page_urls_name_their_provider_and_page() {
    assert_eq!(
        parse_page_url("https://acme.atlassian.net/wiki/spaces/ENG/pages/123456/Retry+policy"),
        Some(PageRef::Confluence {
            host: "acme.atlassian.net".into(),
            id: "123456".into()
        })
    );
    assert_eq!(
        parse_page_url("https://confluence.example.com/pages/viewpage.action?pageId=987"),
        Some(PageRef::Confluence {
            host: "confluence.example.com".into(),
            id: "987".into()
        })
    );
    assert_eq!(
        parse_page_url("https://www.notion.so/acme/Retry-policy-0123456789abcdef0123456789abcdef"),
        Some(PageRef::Notion {
            id: "01234567-89ab-cdef-0123-456789abcdef".into()
        })
    );
    assert_eq!(
        parse_page_url("https://www.figma.com/design/AbC123xyz/Checkout?node-id=12-34&t=x"),
        Some(PageRef::Figma {
            file_key: "AbC123xyz".into(),
            node_id: "12:34".into()
        })
    );
    assert_eq!(
        parse_page_url("https://figma.com/file/AbC123xyz/Checkout?node-id=5%3A6"),
        Some(PageRef::Figma {
            file_key: "AbC123xyz".into(),
            node_id: "5:6".into()
        })
    );
    for other in [
        "https://www.figma.com/design/AbC123xyz/Checkout",
        "https://www.figma.com/design/AbC123xyz/Checkout?node-id=../x",
        "https://www.figma.com/community/file/123/x?node-id=1-2",
        "http://acme.atlassian.net/wiki/spaces/ENG/pages/1/x",
        "https://example.com/page",
        "https://www.notion.so/acme/no-id-here",
        "not a url",
    ] {
        assert_eq!(parse_page_url(other), None, "{other}");
    }
}

#[test]
fn a_confluence_cloud_page_is_read_as_text_with_basic_auth() {
    let body = r#"{"id":"123","title":"Retry policy","body":{"storage":{"value":"<h1>Retries</h1><p>Use <b>exponential</b> backoff &amp; at most 5 tries.</p><ul><li>Jitter</li></ul>"}}}"#;
    let (address, requests) = fake_host(vec![(
        "GET /wiki/api/v2/pages/123?body-format=storage",
        body.into(),
    )]);
    let adapter = ConfluenceAdapter::new(
        &format!("http://{address}/"),
        "secret".into(),
        Some("ana@example.com".into()),
    )
    .unwrap();
    let page = adapter
        .get_page(
            "123",
            "https://acme.atlassian.net/wiki/spaces/ENG/pages/123/Retry",
        )
        .unwrap();
    assert_eq!(page.provider, "confluence");
    assert_eq!(page.title, "Retry policy");
    assert_eq!(
        page.text,
        "Retries\nUse exponential backoff & at most 5 tries.\nJitter"
    );
    assert!(!page.truncated);
    assert_eq!(page.content_digest.len(), 71, "{}", page.content_digest);
    let request = requests.lock().unwrap()[0].to_ascii_lowercase();
    // base64("ana@example.com:secret")
    assert!(
        request.contains(
            &"authorization: Basic YW5hQGV4YW1wbGUuY29tOnNlY3JldA==".to_ascii_lowercase()
        ),
        "{request}"
    );
}

#[test]
fn a_confluence_data_center_page_uses_a_bearer_token() {
    let body = r#"{"id":"987","title":"Runbook","body":{"storage":{"value":"<p>Restart the worker.</p>"}}}"#;
    let (address, requests) = fake_host(vec![(
        "GET /rest/api/content/987?expand=body.storage",
        body.into(),
    )]);
    let adapter =
        ConfluenceAdapter::new(&format!("http://{address}/"), "pat".into(), None).unwrap();
    let page = adapter
        .get_page(
            "987",
            "https://confluence.example.com/pages/viewpage.action?pageId=987",
        )
        .unwrap();
    assert_eq!(
        (page.title.as_str(), page.text.as_str()),
        ("Runbook", "Restart the worker.")
    );
    assert!(requests.lock().unwrap()[0]
        .to_ascii_lowercase()
        .contains("authorization: bearer pat"));
}

#[test]
fn a_notion_page_is_read_from_its_title_and_blocks() {
    let id = "01234567-89ab-cdef-0123-456789abcdef";
    let page_body = r#"{"object":"page","properties":{"Name":{"type":"title","title":[{"plain_text":"Retry "},{"plain_text":"policy"}]}}}"#;
    let blocks = r#"{"results":[
        {"type":"heading_2","heading_2":{"rich_text":[{"plain_text":"Retries"}]}},
        {"type":"paragraph","paragraph":{"rich_text":[{"plain_text":"Use exponential backoff."}]}},
        {"type":"image","image":{}},
        {"type":"bulleted_list_item","bulleted_list_item":{"rich_text":[{"plain_text":"Jitter"}]}}
    ],"has_more":true}"#;
    let (address, requests) = fake_host(vec![
        (
            "GET /v1/pages/01234567-89ab-cdef-0123-456789abcdef",
            page_body.into(),
        ),
        (
            "GET /v1/blocks/01234567-89ab-cdef-0123-456789abcdef/children?page_size=100",
            blocks.into(),
        ),
    ]);
    let adapter = NotionAdapter::new(&format!("http://{address}/"), "ntn_secret".into()).unwrap();
    let page = adapter
        .get_page(
            id,
            "https://www.notion.so/acme/Retry-policy-0123456789abcdef0123456789abcdef",
        )
        .unwrap();
    assert_eq!(page.provider, "notion");
    assert_eq!(page.title, "Retry policy");
    assert_eq!(page.text, "Retries\nUse exponential backoff.\nJitter");
    assert!(page.truncated, "more blocks than one page were not read");
    let requests = requests.lock().unwrap();
    for request in requests.iter() {
        let request = request.to_ascii_lowercase();
        assert!(
            request.contains("authorization: bearer ntn_secret"),
            "{request}"
        );
        assert!(request.contains("notion-version: 2022-06-28"), "{request}");
    }
}

#[test]
fn a_figma_frame_is_read_as_its_layer_names_and_text() {
    let body = r#"{"name":"Checkout","nodes":{"12:34":{"document":{
        "id":"12:34","name":"Payment step","type":"FRAME","children":[
            {"id":"1","name":"Title","type":"TEXT","characters":"Pay now"},
            {"id":"2","name":"Card form","type":"GROUP","children":[
                {"id":"3","name":"Error","type":"TEXT","characters":"Card declined. Try another card."},
                {"id":"4","name":"Shape","type":"RECTANGLE"}
            ]},
            {"id":"5","name":"Confirm","type":"INSTANCE","children":[
                {"id":"6","name":"Label","type":"TEXT","characters":"Confirm"}
            ]}
        ]}}}}"#;
    let (address, requests) = fake_host(vec![(
        "GET /v1/files/AbC123xyz/nodes?ids=12:34",
        body.into(),
    )]);
    let adapter = FigmaAdapter::new(&format!("http://{address}/"), "figd_secret".into()).unwrap();
    let page = adapter
        .get_frame(
            "AbC123xyz",
            "12:34",
            "https://www.figma.com/design/AbC123xyz/Checkout?node-id=12-34",
        )
        .unwrap();
    assert_eq!(page.provider, "figma");
    assert_eq!(page.page_id, "AbC123xyz/12:34");
    assert_eq!(page.title, "Checkout: Payment step");
    assert_eq!(
        page.text,
        "FRAME Payment step\nTEXT Title: Pay now\nGROUP Card form\nTEXT Error: Card declined. Try another card.\nINSTANCE Confirm\nTEXT Label: Confirm"
    );
    assert!(!page.truncated);
    let request = requests.lock().unwrap()[0].to_ascii_lowercase();
    assert!(request.contains("x-figma-token: figd_secret"), "{request}");
    assert!(!request.contains("authorization:"), "{request}");
}

#[test]
fn a_figma_node_the_file_does_not_hold_is_an_error() {
    let (address, _) = fake_host(vec![(
        "GET /v1/files/AbC123xyz/nodes?ids=9:9",
        r#"{"name":"Checkout","nodes":{"9:9":null}}"#.into(),
    )]);
    let adapter = FigmaAdapter::new(&format!("http://{address}/"), "t".into()).unwrap();
    let error = adapter
        .get_frame("AbC123xyz", "9:9", "u")
        .unwrap_err()
        .to_string();
    assert!(error.contains("9:9"), "{error}");
    assert!(adapter.get_frame("../x", "1:2", "u").is_err());
    assert!(adapter.get_frame("AbC123xyz", "1:2&ids=3", "u").is_err());
}

#[test]
fn an_unreadable_page_is_an_error_not_empty_context() {
    let (address, _) = fake_host(vec![]);
    let adapter = NotionAdapter::new(&format!("http://{address}/"), "t".into()).unwrap();
    assert!(adapter
        .get_page("01234567-89ab-cdef-0123-456789abcdef", "u")
        .is_err());
    assert!(
        ConfluenceAdapter::new("http://example.com/", "t".into(), None).is_err(),
        "plain HTTP only on loopback"
    );
}
