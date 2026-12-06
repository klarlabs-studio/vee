//! Documentation pages as review context: Confluence, Notion and Figma
//! frames (ADR 0055).
//!
//! A page is read once per review, as bounded plain text with a digest. Its
//! text is untrusted, like every work item.

use crate::trackers::{bounded_json, checked_api_base, client};
use crate::HostingError;
use base64::{engine::general_purpose::STANDARD, Engine};
use reqwest::{blocking::Client, header, Url};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The most text kept from one page.
pub const MAX_PAGE_TEXT_BYTES: usize = 65_536;
/// The Notion API version Vee speaks.
pub const NOTION_VERSION: &str = "2022-06-28";

/// A page named by its URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PageRef {
    Confluence {
        host: String,
        id: String,
    },
    /// A Notion page ID, in its dashed form.
    Notion {
        id: String,
    },
    /// A Figma frame or other node; `node_id` in the API's `12:34` form.
    Figma {
        file_key: String,
        node_id: String,
    },
}

/// A documentation page, read as plain text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentPage {
    /// `confluence`, `notion` or `figma`.
    pub provider: String,
    pub page_id: String,
    pub url: String,
    pub title: String,
    pub text: String,
    /// Whether text was left out: past the size bound, or more blocks than
    /// one request returns.
    pub truncated: bool,
    /// `sha256:` over the title and text.
    pub content_digest: String,
}

/// The page a Confluence, Notion or Figma URL names, or `None` for any other URL.
pub fn parse_page_url(url: &str) -> Option<PageRef> {
    let url = Url::parse(url).ok()?;
    if url.scheme() != "https" {
        return None;
    }
    let host = url.host_str()?.to_ascii_lowercase();
    if host == "figma.com" || host == "www.figma.com" {
        return figma_ref(&url);
    }
    if host == "notion.so" || host == "www.notion.so" || host.ends_with(".notion.site") {
        let last = url.path_segments()?.next_back()?;
        let hex: String = last
            .chars()
            .rev()
            .take(32)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        if hex.len() != 32 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let hex = hex.to_ascii_lowercase();
        let id = format!(
            "{}-{}-{}-{}-{}",
            &hex[..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..]
        );
        return Some(PageRef::Notion { id });
    }
    let numeric =
        |value: &str| !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit());
    if let Some((_, id)) = url.query_pairs().find(|(key, _)| key == "pageId") {
        return numeric(&id).then(|| PageRef::Confluence {
            host: host.clone(),
            id: id.into_owned(),
        });
    }
    let segments: Vec<&str> = url.path_segments()?.collect();
    let id = segments
        .windows(2)
        .find(|pair| pair[0] == "pages" && numeric(pair[1]))
        .map(|pair| pair[1].to_owned())?;
    Some(PageRef::Confluence { host, id })
}

/// A Figma design link names a file and, in `node-id`, the frame. A link
/// without a frame names a whole file, which is too large to send as
/// context, so it is not a page.
fn figma_ref(url: &Url) -> Option<PageRef> {
    let segments: Vec<&str> = url.path_segments()?.collect();
    let file_key = match segments.as_slice() {
        [kind, key, ..] if matches!(*kind, "design" | "file" | "proto" | "board") => *key,
        _ => return None,
    };
    let node_id = url
        .query_pairs()
        .find(|(key, _)| key == "node-id")?
        .1
        .replace('-', ":");
    (figma_key_is_safe(file_key) && figma_node_is_safe(&node_id)).then(|| PageRef::Figma {
        file_key: file_key.to_owned(),
        node_id,
    })
}

fn figma_key_is_safe(key: &str) -> bool {
    !key.is_empty() && key.len() <= 64 && key.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

/// A node ID such as `12:34`, or `I12:34;56:78` inside an instance.
fn figma_node_is_safe(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || b":;I".contains(&byte))
}

fn digest(title: &str, text: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update((title.len() as u64).to_be_bytes());
    hash.update(title.as_bytes());
    hash.update(text.as_bytes());
    format!("sha256:{:x}", hash.finalize())
}

fn page(
    provider: &str,
    page_id: &str,
    url: &str,
    title: String,
    text: String,
    mut truncated: bool,
) -> DocumentPage {
    let mut text = text.trim().to_owned();
    if text.len() > MAX_PAGE_TEXT_BYTES {
        let mut end = MAX_PAGE_TEXT_BYTES;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        truncated = true;
    }
    DocumentPage {
        provider: provider.into(),
        page_id: page_id.into(),
        url: url.into(),
        content_digest: digest(&title, &text),
        title,
        text,
        truncated,
    }
}

/// Plain text from Confluence storage format (XHTML): tags dropped, block
/// elements as line breaks, the common entities decoded, blank lines removed.
pub fn storage_text(html: &str) -> String {
    const BLOCKS: [&str; 14] = [
        "p",
        "div",
        "br",
        "li",
        "tr",
        "h1",
        "h2",
        "h3",
        "h4",
        "h5",
        "h6",
        "pre",
        "blockquote",
        "table",
    ];
    let mut text = String::new();
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        text.push_str(&rest[..start]);
        let Some(end) = rest[start..].find('>') else {
            rest = "";
            break;
        };
        let tag = rest[start + 1..start + end]
            .trim_start_matches('/')
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if BLOCKS.contains(&tag.as_str()) {
            text.push('\n');
        }
        rest = &rest[start + end + 1..];
    }
    text.push_str(rest);
    let text = text
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    text.lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn page_id_is_safe(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

/// Confluence Cloud (an account email and API token) or Data Center (a
/// personal access token).
pub struct ConfluenceAdapter {
    api_base: Url,
    authorization: String,
    cloud: bool,
    client: Client,
}

impl ConfluenceAdapter {
    pub fn new(api_base: &str, token: String, email: Option<String>) -> Result<Self, String> {
        let api_base = checked_api_base(api_base, "Confluence")?;
        let (authorization, cloud) = match email {
            Some(email) => (
                format!("Basic {}", STANDARD.encode(format!("{email}:{token}"))),
                true,
            ),
            None => (format!("Bearer {token}"), false),
        };
        Ok(Self {
            api_base,
            authorization,
            cloud,
            client: client()?,
        })
    }

    /// Read page `id`; `url` is the address the reviewer was given.
    pub fn get_page(&self, id: &str, url: &str) -> Result<DocumentPage, HostingError> {
        if !id.bytes().all(|byte| byte.is_ascii_digit()) || id.is_empty() {
            return Err(HostingError::InvalidResponse(format!(
                "not a Confluence page ID: {id}"
            )));
        }
        let path = if self.cloud {
            format!("wiki/api/v2/pages/{id}?body-format=storage")
        } else {
            format!("rest/api/content/{id}?expand=body.storage")
        };
        let endpoint = self
            .api_base
            .join(&path)
            .map_err(|error| HostingError::Transport(error.to_string()))?;
        let response = self
            .client
            .get(endpoint)
            .header(header::AUTHORIZATION, &self.authorization)
            .header(header::ACCEPT, "application/json")
            .send()
            .map_err(|error| HostingError::Transport(format!("Confluence: {error}")))?;
        let value = bounded_json(response, "Confluence")?;
        let title = value["title"].as_str().unwrap_or_default().to_owned();
        let storage = value
            .pointer("/body/storage/value")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                HostingError::InvalidResponse("Confluence page has no storage body".into())
            })?;
        Ok(page(
            "confluence",
            id,
            url,
            title,
            storage_text(storage),
            false,
        ))
    }
}

/// Notion, with an integration token the page is shared with.
pub struct NotionAdapter {
    api_base: Url,
    token: String,
    client: Client,
}

/// The plain text of a Notion rich text array.
fn rich_text(value: Option<&Value>) -> String {
    value
        .and_then(Value::as_array)
        .map(|parts| {
            parts
                .iter()
                .filter_map(|part| part["plain_text"].as_str())
                .collect::<String>()
        })
        .unwrap_or_default()
}

impl NotionAdapter {
    pub fn new(api_base: &str, token: String) -> Result<Self, String> {
        Ok(Self {
            api_base: checked_api_base(api_base, "Notion")?,
            token,
            client: client()?,
        })
    }

    fn get(&self, path: &str) -> Result<Value, HostingError> {
        let endpoint = self
            .api_base
            .join(path)
            .map_err(|error| HostingError::Transport(error.to_string()))?;
        let response = self
            .client
            .get(endpoint)
            .bearer_auth(&self.token)
            .header("Notion-Version", NOTION_VERSION)
            .send()
            .map_err(|error| HostingError::Transport(format!("Notion: {error}")))?;
        bounded_json(response, "Notion")
    }

    /// Read page `id` (dashed) and its first 100 blocks; `url` is the
    /// address the reviewer was given.
    pub fn get_page(&self, id: &str, url: &str) -> Result<DocumentPage, HostingError> {
        if !page_id_is_safe(id) {
            return Err(HostingError::InvalidResponse(format!(
                "not a Notion page ID: {id}"
            )));
        }
        let meta = self.get(&format!("v1/pages/{id}"))?;
        let title = meta["properties"]
            .as_object()
            .and_then(|properties| {
                properties
                    .values()
                    .find(|property| property["type"] == "title")
            })
            .map(|property| rich_text(property.get("title")))
            .unwrap_or_default();
        let blocks = self.get(&format!("v1/blocks/{id}/children?page_size=100"))?;
        let text = blocks["results"]
            .as_array()
            .map(|blocks| {
                blocks
                    .iter()
                    .filter_map(|block| {
                        let kind = block["type"].as_str()?;
                        let line = rich_text(block[kind].get("rich_text"));
                        (!line.trim().is_empty()).then_some(line)
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        let more = blocks["has_more"].as_bool().unwrap_or(false);
        Ok(page("notion", id, url, title, text, more))
    }
}

/// Figma, with a personal access token that can read the file.
pub struct FigmaAdapter {
    api_base: Url,
    token: String,
    client: Client,
}

/// The most nodes read from one frame.
const MAX_FIGMA_NODES: usize = 5_000;

/// One line per node, depth first: its type and name, and a text layer's
/// characters. Shapes and vectors carry no words and are left out.
fn figma_lines(node: &Value, lines: &mut Vec<String>, truncated: &mut bool) {
    if lines.len() >= MAX_FIGMA_NODES {
        *truncated = true;
        return;
    }
    let kind = node["type"].as_str().unwrap_or_default();
    let name = node["name"].as_str().unwrap_or_default().trim();
    match kind {
        "TEXT" => {
            let characters = node["characters"].as_str().unwrap_or_default();
            let characters = characters.split_whitespace().collect::<Vec<_>>().join(" ");
            lines.push(format!("TEXT {name}: {characters}"));
        }
        "CANVAS" | "SECTION" | "FRAME" | "GROUP" | "COMPONENT" | "COMPONENT_SET" | "INSTANCE" => {
            lines.push(format!("{kind} {name}"))
        }
        _ => {}
    }
    if let Some(children) = node["children"].as_array() {
        for child in children {
            figma_lines(child, lines, truncated);
        }
    }
}

impl FigmaAdapter {
    pub fn new(api_base: &str, token: String) -> Result<Self, String> {
        Ok(Self {
            api_base: checked_api_base(api_base, "Figma")?,
            token,
            client: client()?,
        })
    }

    /// Read node `node_id` of file `file_key` with its layers; `url` is the
    /// address the reviewer was given.
    pub fn get_frame(
        &self,
        file_key: &str,
        node_id: &str,
        url: &str,
    ) -> Result<DocumentPage, HostingError> {
        if !figma_key_is_safe(file_key) || !figma_node_is_safe(node_id) {
            return Err(HostingError::InvalidResponse(format!(
                "not a Figma file and node: {file_key} {node_id}"
            )));
        }
        let endpoint = self
            .api_base
            .join(&format!("v1/files/{file_key}/nodes?ids={node_id}"))
            .map_err(|error| HostingError::Transport(error.to_string()))?;
        let response = self
            .client
            .get(endpoint)
            .header("X-Figma-Token", &self.token)
            .header(header::ACCEPT, "application/json")
            .send()
            .map_err(|error| HostingError::Transport(format!("Figma: {error}")))?;
        let value = bounded_json(response, "Figma")?;
        let document = value
            .pointer(&format!(
                "/nodes/{}/document",
                node_id.replace('~', "~0").replace('/', "~1")
            ))
            .filter(|document| document.is_object())
            .ok_or_else(|| {
                HostingError::InvalidResponse(format!(
                    "Figma file {file_key} has no node {node_id}"
                ))
            })?;
        let mut lines = Vec::new();
        let mut truncated = false;
        figma_lines(document, &mut lines, &mut truncated);
        let title = format!(
            "{}: {}",
            value["name"].as_str().unwrap_or_default(),
            document["name"].as_str().unwrap_or_default()
        );
        Ok(page(
            "figma",
            &format!("{file_key}/{node_id}"),
            url,
            title,
            lines.join("\n"),
            truncated,
        ))
    }
}
