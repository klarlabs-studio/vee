//! Pull requests and issues a pull request's description links to, read as
//! context for its reviewers.
//!
//! The description is untrusted text. It only names what to fetch: the
//! references are parsed here, fetched from the same host with the same
//! credential, kept as digest-bound snapshots in the review, and sent to
//! reviewers marked untrusted. They never reach the gate.

use serde::{Deserialize, Serialize};

/// The most linked items read for one review.
pub const MAX_LINKED_ITEMS: usize = 5;

/// A linked item, as the review records it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LinkedItem {
    /// `OWNER/REPO#NUMBER`.
    pub reference: String,
    pub title: String,
    pub url: String,
    pub state: String,
    pub content_digest: String,
}

/// The `OWNER/REPO#NUMBER` references in `text`, in order of first mention,
/// without the pull request itself and at most [`MAX_LINKED_ITEMS`]:
/// `#12`, `owner/repo#12`, and `https://<host>/owner/repo/pull/12`,
/// `.../issues/12` or GitLab's `.../-/merge_requests/12` on `host`.
pub fn references(text: &str, host: &str, repository: &str, number: u64) -> Vec<String> {
    let own = format!("{repository}#{number}");
    let mut found: Vec<String> = Vec::new();
    for token in text.split(|c: char| c.is_whitespace() || "()[]<>,;\"'".contains(c)) {
        let token = token.trim_end_matches(['.', ':', '!', '?']);
        let reference = url_reference(token, host).or_else(|| short_reference(token, repository));
        if let Some(reference) = reference {
            if reference != own && !found.contains(&reference) {
                found.push(reference);
            }
        }
        if found.len() == MAX_LINKED_ITEMS {
            break;
        }
    }
    found
}

fn valid_repository(name: &str) -> bool {
    let mut parts = name.split('/');
    let owner = parts.next().unwrap_or_default();
    let rest: Vec<&str> = parts.collect();
    !owner.is_empty()
        && !rest.is_empty()
        && rest.iter().all(|part| !part.is_empty())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./".contains(c))
        && !name.contains("..")
}

fn positive(number: &str) -> Option<u64> {
    (!number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
        .then(|| number.parse::<u64>().ok())
        .flatten()
        .filter(|number| *number > 0)
}

/// `#12` in this repository, or `owner/repo#12`.
fn short_reference(token: &str, repository: &str) -> Option<String> {
    let (name, number) = token.rsplit_once('#')?;
    let number = positive(number)?;
    let name = if name.is_empty() { repository } else { name };
    valid_repository(name).then(|| format!("{name}#{number}"))
}

/// A pull request, merge request or issue URL on `host`.
fn url_reference(token: &str, host: &str) -> Option<String> {
    let rest = token.strip_prefix("https://")?;
    let path = rest.strip_prefix(host)?.strip_prefix('/')?;
    let path = path.split(['?', '#']).next()?.trim_end_matches('/');
    let segments: Vec<&str> = path.split('/').collect();
    let kind_at = segments
        .iter()
        .position(|segment| matches!(*segment, "pull" | "pulls" | "issues" | "merge_requests"))?;
    let number = positive(segments.get(kind_at + 1)?)?;
    if segments.len() != kind_at + 2 {
        return None;
    }
    let mut name_segments = &segments[..kind_at];
    if name_segments.last() == Some(&"-") {
        name_segments = &name_segments[..name_segments.len() - 1];
    }
    let name = name_segments.join("/");
    valid_repository(&name).then(|| format!("{name}#{number}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_are_read_from_short_forms_and_urls_on_the_same_host() {
        let text = "Depends on #12 and acme/api#7 (see https://github.com/acme/web/pull/3).\n\
            Follows https://github.com/acme/app/issues/40, not https://evil.example/acme/app/pull/1.\n\
            Mentions #12 again, #0, #x, ../#5, and this pull request #9.";
        assert_eq!(
            references(text, "github.com", "acme/app", 9),
            ["acme/app#12", "acme/api#7", "acme/web#3", "acme/app#40"]
        );
    }

    #[test]
    fn gitlab_merge_request_urls_and_nested_groups_are_read() {
        let text = "Needs https://gitlab.com/group/sub/project/-/merge_requests/14";
        assert_eq!(
            references(text, "gitlab.com", "group/sub/other", 1),
            ["group/sub/project#14"]
        );
    }

    #[test]
    fn at_most_five_items_are_read() {
        let text = "#1 #2 #3 #4 #5 #6 #7";
        assert_eq!(
            references(text, "github.com", "acme/app", 99).len(),
            MAX_LINKED_ITEMS
        );
    }
}
