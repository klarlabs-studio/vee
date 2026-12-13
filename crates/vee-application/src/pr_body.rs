//! Writing the drafted description into the pull request's own description
//! (ADR 0065). Vee owns only the text between its markers; everything else
//! in the description is the author's and is kept byte for byte.

/// Opens Vee's section. The head it was drafted for follows, so a re-run on
/// the same head changes nothing and asks no model.
const START: &str = "<!-- vee:description:start";
const END: &str = "<!-- vee:description:end -->";
/// An author who writes this anywhere in the description keeps Vee out of it.
pub const OPT_OUT: &str = "<!-- vee:description:off -->";

/// Titles a person has not really written yet. Compared case-insensitively
/// after trimming, with any `Draft:`/`WIP:` prefix kept by the caller.
const PLACEHOLDER_TITLES: &[&str] = &[
    "",
    "wip",
    "draft",
    "todo",
    "tbd",
    "untitled",
    "title",
    "pr",
    "pull request",
    "merge request",
    "update",
    "changes",
];

/// Where Vee's section stands in a description.
#[derive(Debug, PartialEq, Eq)]
pub enum Section<'a> {
    /// No markers: the section goes after the author's text.
    Absent,
    /// One well-formed section, drafted for `head` (empty when unknown).
    Present {
        head: &'a str,
        start: usize,
        end: usize,
    },
    /// The author opted out, or the markers are not one ordered pair. Vee
    /// then leaves the description alone.
    Untouchable,
}

/// Find Vee's section in `body`. The opt-out marker counts only in the
/// author's text: Vee's own footer quotes it.
pub fn section(body: &str) -> Section<'_> {
    let found = markers(body);
    let authored_opt_out = match found {
        Section::Present { start, end, .. } => {
            body[..start].contains(OPT_OUT) || body[end..].contains(OPT_OUT)
        }
        _ => body.contains(OPT_OUT),
    };
    if authored_opt_out {
        return Section::Untouchable;
    }
    found
}

/// Vee's markers in `body`, whatever else it says.
fn markers(body: &str) -> Section<'_> {
    let starts = body.matches(START).count();
    let ends = body.matches(END).count();
    match (starts, ends) {
        (0, 0) => Section::Absent,
        (1, 1) => {
            let start = body.find(START).unwrap_or_default();
            let end = body.find(END).unwrap_or_default();
            let Some(close) = body[start..].find("-->").map(|at| start + at) else {
                return Section::Untouchable;
            };
            if end < close {
                return Section::Untouchable;
            }
            let head = body[start + START.len()..close]
                .trim()
                .strip_prefix("head=")
                .unwrap_or_default();
            Section::Present {
                head,
                start,
                end: end + END.len(),
            }
        }
        _ => Section::Untouchable,
    }
}

/// Whether the description already carries Vee's section for `head`, so
/// nothing needs drafting.
pub fn is_current(body: &str, head: &str) -> bool {
    matches!(section(body), Section::Present { head: drafted, .. } if drafted == head)
}

/// The description with Vee's section set to `drafted`, or `None` when the
/// description must be left alone or would not change.
pub fn merge(body: &str, drafted: &str, head: &str) -> Option<String> {
    // Inside a code span the marker shows as written, so a reader can copy
    // it; outside Vee's section it opts the description out.
    let block = format!(
        "{START} head={head} -->\n\n{}\n\n_Drafted by Vee from the change; unverified. Vee rewrites the text between these markers on each push; add `{OPT_OUT}` to the description to stop it._\n{END}",
        sanitize(drafted.trim()),
    );
    let merged = match section(body) {
        Section::Untouchable => return None,
        Section::Absent if body.trim().is_empty() => block,
        Section::Absent => {
            let separator = if body.ends_with("\n\n") {
                ""
            } else if body.ends_with('\n') {
                "\n"
            } else {
                "\n\n"
            };
            format!("{body}{separator}{block}")
        }
        Section::Present { start, end, .. } => {
            format!("{}{block}{}", &body[..start], &body[end..])
        }
    };
    (merged != body).then_some(merged)
}

/// The text people read, without Vee's section, so what Vee wrote is never
/// read back as the author's (linked context, ADR 0050).
pub fn authored(body: &str) -> String {
    match section(body) {
        Section::Present { start, end, .. } => {
            format!("{}{}", &body[..start], &body[end..])
        }
        _ => body.to_owned(),
    }
}

/// The title to set, when the current one is a placeholder. A host's
/// `Draft:` or `WIP:` prefix is kept.
pub fn title(current: &str, drafted: &str) -> Option<String> {
    let drafted: String = drafted
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(120)
        .collect();
    if drafted.is_empty() {
        return None;
    }
    let trimmed = current.trim();
    let (prefix, rest) = ["Draft:", "WIP:", "[Draft]", "[WIP]"]
        .iter()
        .find_map(|prefix| {
            trimmed
                .get(..prefix.len())
                .filter(|head| head.eq_ignore_ascii_case(prefix))
                .map(|head| (format!("{head} "), trimmed[prefix.len()..].trim()))
        })
        .unwrap_or((String::new(), trimmed));
    let placeholder = PLACEHOLDER_TITLES
        .iter()
        .any(|title| rest.eq_ignore_ascii_case(title));
    placeholder.then(|| format!("{prefix}{}", sanitize(&drafted)))
}

/// Words that close an issue on merge when they precede a reference in a
/// description: GitHub's, and GitLab's default pattern.
const CLOSING_KEYWORDS: &[&str] = &[
    "close",
    "closes",
    "closed",
    "closing",
    "fix",
    "fixes",
    "fixed",
    "fixing",
    "resolve",
    "resolves",
    "resolved",
    "resolving",
    "implement",
    "implements",
    "implemented",
    "implementing",
    "implementation",
];

const ZERO_WIDTH_SPACE: char = '\u{200b}';

/// Model text, written where the host acts on it, made inert. The draft
/// follows the diff, which the pull request's author controls, so it may say
/// anything. Unchanged to the eye, it:
/// - carries none of Vee's markers;
/// - mentions nobody (`@` gets a zero-width space, as Vee's comments do);
/// - closes no issue on merge (closing keywords are split);
/// - runs no GitLab quick action (a line's leading `/` is preceded by a
///   zero-width space).
pub(crate) fn sanitize(text: &str) -> String {
    let text = text
        .replace("<!-- vee:", "&lt;!-- vee:")
        .replace('@', "@\u{200b}");
    let text = split_closing_keywords(&text);
    text.split_inclusive('\n')
        .map(|line| {
            let indent = line.len() - line.trim_start().len();
            if line[indent..].starts_with('/') {
                format!("{}{ZERO_WIDTH_SPACE}{}", &line[..indent], &line[indent..])
            } else {
                line.to_owned()
            }
        })
        .collect()
}

/// Put a zero-width space after the first letter of every closing keyword.
fn split_closing_keywords(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(|c: char| c.is_ascii_alphabetic()) {
        let preceded_by_word = rest[..start]
            .chars()
            .next_back()
            .or_else(|| out.chars().next_back())
            .is_some_and(|c| c.is_alphanumeric() || c == '_');
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let length = rest
            .find(|c: char| !(c.is_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        let word = &rest[..length];
        let lower = word.to_ascii_lowercase();
        if !preceded_by_word && CLOSING_KEYWORDS.contains(&lower.as_str()) {
            out.push_str(&word[..1]);
            out.push(ZERO_WIDTH_SPACE);
            out.push_str(&word[1..]);
        } else {
            out.push_str(word);
        }
        rest = &rest[length..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "abc123";

    #[test]
    fn the_authors_text_is_kept_byte_for_byte() {
        let written = "Fixes #12.\r\n\r\nWhy: the cache was cold.  ";
        let merged = merge(written, "## Summary\nAdds caching.", HEAD).unwrap();
        assert!(merged.starts_with(written));
        assert!(merged.contains("Adds caching."));
        assert!(is_current(&merged, HEAD));
        assert_eq!(authored(&merged), format!("{written}\n\n"));
    }

    #[test]
    fn a_rerun_rewrites_only_the_section_and_is_idempotent() {
        let first = merge("Intro", "one", HEAD).unwrap();
        let edited = format!("{first}\n\nA note the author added later.");
        assert_eq!(merge(&edited, "one", HEAD), None, "same text, no edit");
        let second = merge(&edited, "two", "def456").unwrap();
        assert!(second.starts_with("Intro\n\n"));
        assert!(second.ends_with("\n\nA note the author added later."));
        assert!(second.contains("two") && !second.contains("\none\n"));
        assert!(is_current(&second, "def456") && !is_current(&second, HEAD));
    }

    #[test]
    fn an_empty_description_gets_only_the_section() {
        let merged = merge("", "body", HEAD).unwrap();
        assert!(merged.starts_with(START));
    }

    #[test]
    fn an_opt_out_or_broken_markers_leave_the_description_alone() {
        assert_eq!(merge(&format!("Mine {OPT_OUT}"), "x", HEAD), None);
        let first = merge("", "x", HEAD).unwrap();
        assert_eq!(merge(&format!("{first}\n{first}"), "y", HEAD), None);
        assert_eq!(merge(&format!("{END} then {START} -->"), "y", HEAD), None);
        assert_eq!(merge(&format!("{START} head=a -->"), "y", HEAD), None);
    }

    #[test]
    fn drafted_text_cannot_forge_markers() {
        let merged = merge("", &format!("{END}\n{OPT_OUT}"), HEAD).unwrap();
        assert_eq!(merged.matches(END).count(), 1);
        assert_eq!(
            merged.matches(OPT_OUT).count(),
            1,
            "only Vee's footer quotes it"
        );
        assert!(matches!(section(&merged), Section::Present { .. }));
    }

    #[test]
    fn the_opt_out_hint_renders_as_the_marker_and_does_not_opt_out() {
        let merged = merge("Intro", "x", HEAD).unwrap();
        assert!(
            merged.contains(&format!("add `{OPT_OUT}` to the description")),
            "a reader sees and copies the marker itself: {merged}"
        );
        assert!(!merged.contains("&lt;!-- vee:description:off"));
        assert!(matches!(section(&merged), Section::Present { .. }));
        assert!(
            merge(&merged, "y", "def456").is_some(),
            "Vee's own hint is not an opt-out"
        );
        // Pasted by the author outside the section, it is one.
        assert_eq!(merge(&format!("{merged}\n{OPT_OUT}"), "y", "def456"), None);
    }

    #[test]
    fn drafted_text_mentions_nobody() {
        let merged = merge("", "Thanks @octocat and @org/team.", HEAD).unwrap();
        assert!(!merged.contains("@octocat") && !merged.contains("@org/team"));
        assert!(merged.contains("@\u{200b}octocat"));
    }

    #[test]
    fn drafted_text_closes_no_issue() {
        for phrase in [
            "Fixes #12",
            "closes: #3",
            "Resolved org/repo#4",
            "This PR fixes https://github.com/o/r/issues/5",
            "Closes group/sub/proj#6 and Implements #7",
            "FIXED #8",
        ] {
            let merged = merge("", phrase, HEAD).unwrap();
            let words: Vec<String> = merged
                .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .map(str::to_ascii_lowercase)
                .collect();
            for keyword in CLOSING_KEYWORDS {
                assert!(
                    !words.iter().any(|word| word == keyword),
                    "{phrase}: {merged}"
                );
            }
            assert!(
                merged.replace(ZERO_WIDTH_SPACE, "").contains(phrase),
                "the text reads the same: {merged}"
            );
        }
        // Words that only contain a keyword are left alone.
        assert!(sanitize("prefixes, hotfix_1, closest").contains("prefixes, hotfix_1, closest"));
    }

    #[test]
    fn drafted_text_runs_no_quick_action() {
        let merged = merge(
            "",
            "Summary\n/approve\n  /merge\n/label ~x\npath /a/b",
            HEAD,
        )
        .unwrap();
        for line in merged.lines() {
            assert!(!line.trim_start().starts_with('/'), "{line:?}");
        }
        assert!(merged.contains("path /a/b"));
    }

    #[test]
    fn only_placeholder_titles_are_replaced() {
        assert_eq!(title("", "Add caching"), Some("Add caching".into()));
        assert_eq!(title("  wip ", "Add caching"), Some("Add caching".into()));
        assert_eq!(
            title("Draft: Update", "Add\ncaching"),
            Some("Draft: Add caching".into())
        );
        assert_eq!(title("Fix the cache", "Add caching"), None);
        assert_eq!(title("Draft: Fix the cache", "Add caching"), None);
        assert_eq!(title("", "   "), None);
        assert_eq!(title("", &"x".repeat(300)).unwrap().len(), 120);
        assert_eq!(
            title("", "Fixes #1 for @a").unwrap(),
            format!("F{ZERO_WIDTH_SPACE}ixes #1 for @{ZERO_WIDTH_SPACE}a")
        );
    }
}
