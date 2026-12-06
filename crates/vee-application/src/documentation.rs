//! Documentation pages as review context (ADR 0055): `--context-page URL`
//! reads a Confluence or Notion page named in `.vee.yaml`'s `documentation`
//! and sends its text to reviewers as untrusted context.

use serde::{Deserialize, Serialize};
use vee_core::DocumentationConfig;
use vee_hosting::documents::{DocumentPage, PageRef};

/// Pages one review may read.
pub const MAX_CONTEXT_PAGES: usize = 5;
const NOTION_API: &str = "https://api.notion.com/";

/// What a review records about a page it read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentationReference {
    pub provider: String,
    pub url: String,
    pub title: String,
    pub truncated: bool,
    pub content_digest: String,
}

impl From<&DocumentPage> for DocumentationReference {
    fn from(page: &DocumentPage) -> Self {
        Self {
            provider: page.provider.clone(),
            url: page.url.clone(),
            title: page.title.clone(),
            truncated: page.truncated,
            content_digest: page.content_digest.clone(),
        }
    }
}

/// Where and how to read one page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageSource {
    pub provider: &'static str,
    pub api_base: String,
    pub token_env: String,
    /// Confluence Cloud's email variable.
    pub user_env: Option<String>,
    pub page_id: String,
}

/// The source of `url` under `config`. A URL on a host the configuration
/// does not name is refused, so a token only goes where it belongs.
pub fn page_source(config: Option<&DocumentationConfig>, url: &str) -> Result<PageSource, String> {
    let reference = vee_hosting::documents::parse_page_url(url)
        .ok_or_else(|| format!("{url} is not a Confluence or Notion page URL"))?;
    match reference {
        PageRef::Confluence { host, id } => {
            let confluence = config
                .and_then(|config| config.confluence.as_ref())
                .ok_or_else(|| {
                    format!("{url} is a Confluence page; name the site under documentation.confluence in .vee.yaml")
                })?;
            if !confluence.host.eq_ignore_ascii_case(&host) {
                return Err(format!(
                    "{url} is not on the configured Confluence site {}",
                    confluence.host
                ));
            }
            Ok(PageSource {
                provider: "confluence",
                api_base: confluence
                    .api_base
                    .clone()
                    .unwrap_or_else(|| format!("https://{}/", confluence.host)),
                token_env: confluence
                    .token_env
                    .clone()
                    .unwrap_or_else(|| "CONFLUENCE_API_TOKEN".into()),
                user_env: confluence.user_env.clone(),
                page_id: id,
            })
        }
        PageRef::Notion { id } => {
            let notion = config
                .and_then(|config| config.notion.as_ref())
                .ok_or_else(|| {
                    format!("{url} is a Notion page; add documentation.notion to .vee.yaml")
                })?;
            Ok(PageSource {
                provider: "notion",
                api_base: NOTION_API.into(),
                token_env: notion
                    .token_env
                    .clone()
                    .unwrap_or_else(|| "NOTION_TOKEN".into()),
                user_env: None,
                page_id: id,
            })
        }
    }
}

fn variable(name: &str) -> Result<String, String> {
    std::env::var(name)
        .ok()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("required credential environment variable {name} is not set"))
}

/// Read `urls`, in order. Any page that cannot be read fails the review:
/// a page someone asked for is not silently left out.
pub fn fetch_pages(
    config: Option<&DocumentationConfig>,
    urls: &[String],
) -> Result<Vec<DocumentPage>, String> {
    if urls.len() > MAX_CONTEXT_PAGES {
        return Err(format!(
            "at most {MAX_CONTEXT_PAGES} --context-page values are read per review"
        ));
    }
    urls.iter()
        .map(|url| {
            let source = page_source(config, url)?;
            let token = variable(&source.token_env)?;
            let read = |error: vee_hosting::HostingError| format!("reading {url}: {error}");
            match source.provider {
                "confluence" => {
                    let email = source.user_env.as_deref().map(variable).transpose()?;
                    vee_hosting::documents::ConfluenceAdapter::new(&source.api_base, token, email)?
                        .get_page(&source.page_id, url)
                        .map_err(read)
                }
                _ => vee_hosting::documents::NotionAdapter::new(&source.api_base, token)?
                    .get_page(&source.page_id, url)
                    .map_err(read),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use vee_core::{ConfluenceConfig, NotionConfig};

    fn config() -> DocumentationConfig {
        DocumentationConfig {
            confluence: Some(ConfluenceConfig {
                host: "acme.atlassian.net".into(),
                api_base: None,
                token_env: None,
                user_env: Some("CONFLUENCE_EMAIL".into()),
            }),
            notion: Some(NotionConfig { token_env: None }),
        }
    }

    #[test]
    fn a_page_is_read_only_from_a_configured_source() {
        let config = config();
        let confluence = page_source(
            Some(&config),
            "https://acme.atlassian.net/wiki/spaces/ENG/pages/123/Retry",
        )
        .unwrap();
        assert_eq!(
            confluence,
            PageSource {
                provider: "confluence",
                api_base: "https://acme.atlassian.net/".into(),
                token_env: "CONFLUENCE_API_TOKEN".into(),
                user_env: Some("CONFLUENCE_EMAIL".into()),
                page_id: "123".into(),
            }
        );
        let notion = page_source(
            Some(&config),
            "https://www.notion.so/acme/Retry-0123456789abcdef0123456789abcdef",
        )
        .unwrap();
        assert_eq!(
            (
                notion.provider,
                notion.api_base.as_str(),
                notion.token_env.as_str()
            ),
            ("notion", "https://api.notion.com/", "NOTION_TOKEN")
        );

        let other_site = page_source(
            Some(&config),
            "https://evil.atlassian.net/wiki/spaces/ENG/pages/123/Retry",
        )
        .unwrap_err();
        assert!(
            other_site.contains("not on the configured Confluence site"),
            "{other_site}"
        );
        let unconfigured = page_source(
            None,
            "https://www.notion.so/acme/Retry-0123456789abcdef0123456789abcdef",
        )
        .unwrap_err();
        assert!(
            unconfigured.contains("documentation.notion"),
            "{unconfigured}"
        );
        assert!(page_source(Some(&config), "https://example.com/page").is_err());
    }

    #[test]
    fn too_many_pages_are_refused_before_any_is_read() {
        let urls = vec!["https://example.com/".to_owned(); MAX_CONTEXT_PAGES + 1];
        assert!(fetch_pages(None, &urls).unwrap_err().contains("at most"));
    }
}
