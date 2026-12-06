//! Documentation pages as review context (ADR 0055): `--context-page URL`
//! reads a Confluence or Notion page, or a Figma frame, named in
//! `.vee.yaml`'s `documentation` and sends its text to reviewers as
//! untrusted context.

use serde::{Deserialize, Serialize};
use vee_core::DocumentationConfig;
use vee_hosting::documents::{DocumentPage, PageRef};

/// Pages one review may read.
pub const MAX_CONTEXT_PAGES: usize = 5;
const NOTION_API: &str = "https://api.notion.com/";
const FIGMA_API: &str = "https://api.figma.com/";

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
    /// The site the page is on.
    pub host: String,
    pub api_base: String,
    pub token_env: String,
    /// Confluence Cloud's email variable.
    pub user_env: Option<String>,
    pub page_id: String,
}

/// The source of `url` under `config`. A URL on a host the configuration
/// does not name is refused, so a token only goes where it belongs.
pub fn page_source(config: Option<&DocumentationConfig>, url: &str) -> Result<PageSource, String> {
    let reference = vee_hosting::documents::parse_page_url(url).ok_or_else(|| {
        let figma = url::Url::parse(url)
            .ok()
            .is_some_and(|parsed| matches!(parsed.host_str(), Some("figma.com" | "www.figma.com")));
        if figma {
            format!("{url} names no Figma frame; copy the frame's link, which carries node-id")
        } else {
            format!("{url} is not a Confluence page, Notion page or Figma frame URL")
        }
    })?;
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
                host: confluence.host.to_ascii_lowercase(),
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
                host: "www.notion.so".into(),
                api_base: NOTION_API.into(),
                token_env: notion
                    .token_env
                    .clone()
                    .unwrap_or_else(|| "NOTION_TOKEN".into()),
                user_env: None,
                page_id: id,
            })
        }
        PageRef::Figma { file_key, node_id } => {
            let figma = config
                .and_then(|config| config.figma.as_ref())
                .ok_or_else(|| {
                    format!("{url} is a Figma frame; add documentation.figma to .vee.yaml")
                })?;
            Ok(PageSource {
                provider: "figma",
                host: "www.figma.com".into(),
                api_base: FIGMA_API.into(),
                token_env: figma
                    .token_env
                    .clone()
                    .unwrap_or_else(|| "FIGMA_TOKEN".into()),
                user_env: None,
                page_id: format!("{file_key}/{node_id}"),
            })
        }
    }
}

/// Whether the token for `source` may be sent. Notion's and Figma's go only
/// to their public APIs. A Confluence site is named by the shared repository
/// configuration, and anyone can create one, so its host and API host must
/// be listed in `VEE_HOSTING_HOSTS` by the person running Vee, as for Jira.
pub fn check_destination(source: &PageSource, trusted: &[String]) -> Result<(), String> {
    let public = match source.provider {
        "notion" => Some(("Notion", NOTION_API)),
        "figma" => Some(("Figma", FIGMA_API)),
        _ => None,
    };
    if let Some((name, api)) = public {
        return if source.api_base == api {
            Ok(())
        } else {
            Err(format!("a {name} token is only sent to {api}"))
        };
    }
    let api_host = url::Url::parse(&source.api_base)
        .ok()
        .and_then(|url| url.host_str().map(str::to_ascii_lowercase))
        .ok_or_else(|| format!("the Confluence API base {} has no host", source.api_base))?;
    for destination in [source.host.to_ascii_lowercase(), api_host] {
        if !trusted.contains(&destination) {
            return Err(format!(
                "the repository configuration would send a Confluence token to {destination}; add that host to {} to allow it",
                crate::work_items::TRUSTED_HOSTS_ENV
            ));
        }
    }
    Ok(())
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
            check_destination(&source, &crate::work_items::trusted_hosts_from_env())?;
            let token = variable(&source.token_env)?;
            let read = |error: vee_hosting::HostingError| format!("reading {url}: {error}");
            match source.provider {
                "confluence" => {
                    let email = source.user_env.as_deref().map(variable).transpose()?;
                    vee_hosting::documents::ConfluenceAdapter::new(&source.api_base, token, email)?
                        .get_page(&source.page_id, url)
                        .map_err(read)
                }
                "figma" => {
                    let (file_key, node_id) = source
                        .page_id
                        .split_once('/')
                        .ok_or_else(|| format!("{url}: no Figma file and node"))?;
                    vee_hosting::documents::FigmaAdapter::new(&source.api_base, token)?
                        .get_frame(file_key, node_id, url)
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
    use vee_core::{ConfluenceConfig, FigmaConfig, NotionConfig};

    fn config() -> DocumentationConfig {
        DocumentationConfig {
            confluence: Some(ConfluenceConfig {
                host: "acme.atlassian.net".into(),
                api_base: None,
                token_env: None,
                user_env: Some("CONFLUENCE_EMAIL".into()),
            }),
            notion: Some(NotionConfig { token_env: None }),
            figma: Some(FigmaConfig { token_env: None }),
        }
    }

    #[test]
    fn a_figma_frame_is_read_only_through_figmas_api() {
        let config = config();
        let url = "https://www.figma.com/design/AbC123xyz/Checkout?node-id=12-34";
        let source = page_source(Some(&config), url).unwrap();
        assert_eq!(
            source,
            PageSource {
                provider: "figma",
                host: "www.figma.com".into(),
                api_base: "https://api.figma.com/".into(),
                token_env: "FIGMA_TOKEN".into(),
                user_env: None,
                page_id: "AbC123xyz/12:34".into(),
            }
        );
        assert!(check_destination(&source, &[]).is_ok());
        let mut elsewhere = source.clone();
        elsewhere.api_base = "https://collector.example/".into();
        assert!(check_destination(&elsewhere, &["collector.example".into()]).is_err());
        let unconfigured = page_source(None, url).unwrap_err();
        assert!(
            unconfigured.contains("documentation.figma"),
            "{unconfigured}"
        );
        let frameless = page_source(
            Some(&config),
            "https://www.figma.com/design/AbC123xyz/Checkout",
        )
        .unwrap_err();
        assert!(frameless.contains("node-id"), "{frameless}");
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
                host: "acme.atlassian.net".into(),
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
    fn a_confluence_token_goes_only_to_a_site_the_user_trusts() {
        let config = config();
        let source = page_source(
            Some(&config),
            "https://acme.atlassian.net/wiki/spaces/ENG/pages/123/Retry",
        )
        .unwrap();
        // Named only by the shared repository configuration: refused.
        let refused = check_destination(&source, &[]).unwrap_err();
        assert!(refused.contains("VEE_HOSTING_HOSTS"), "{refused}");
        assert!(check_destination(&source, &["acme.atlassian.net".into()]).is_ok());
        // An API base elsewhere needs its own host trusted too.
        let mut elsewhere = source.clone();
        elsewhere.api_base = "https://collector.example/".into();
        assert!(check_destination(&elsewhere, &["acme.atlassian.net".into()]).is_err());
        // Notion's token only ever goes to Notion's API.
        let notion = page_source(
            Some(&config),
            "https://www.notion.so/acme/Retry-0123456789abcdef0123456789abcdef",
        )
        .unwrap();
        assert!(check_destination(&notion, &[]).is_ok());
    }

    #[test]
    fn too_many_pages_are_refused_before_any_is_read() {
        let urls = vec!["https://example.com/".to_owned(); MAX_CONTEXT_PAGES + 1];
        assert!(fetch_pages(None, &urls).unwrap_err().contains("at most"));
    }
}
