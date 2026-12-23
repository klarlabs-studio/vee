//! Text Vee posts on a pull request but did not write itself: model output,
//! reasons people gave, error text. A host must show it as text and never
//! act on it as Vee (ADR 0077).

use crate::pr_body::{decode_references, inert_references};

/// `text` made safe to post as Vee. Vee decodes its character references,
/// so the rest works on what a reader sees. It defuses Vee's own markers,
/// breaks `@` mentions, and puts a zero-width space before a `/` that
/// starts a line, so the text cannot run a GitLab quick action. References
/// nested too deep to decode are made inert.
pub(crate) fn neutralize(text: &str) -> String {
    inert_references(&vee_hosting::inert_quick_actions(
        &decode_references(text)
            .replace("<!-- vee:", "&lt;!-- vee:")
            .replace('@', "@\u{200b}"),
    ))
}

/// `text` from a pull request, such as a path, as one inline code span:
/// [`neutralize`]d, on one line, and fenced with more backticks than it
/// holds, so it can neither leave the span nor break the comment's layout
/// (#169).
pub(crate) fn code_span(text: &str) -> String {
    let flat: String = neutralize(text)
        .chars()
        .map(|character| {
            if character.is_control() || matches!(character, '\u{2028}' | '\u{2029}') {
                ' '
            } else {
                character
            }
        })
        .collect();
    let longest_run = flat
        .split(|character| character != '`')
        .map(str::len)
        .max()
        .unwrap_or(0);
    let fence = "`".repeat(longest_run + 1);
    let padding = if flat.starts_with('`') || flat.ends_with('`') {
        " "
    } else {
        ""
    };
    format!("{fence}{padding}{flat}{padding}{fence}")
}

/// The ways model text can try to start a GitLab quick action, for the
/// tests of every place Vee posts such text.
#[cfg(test)]
pub(crate) const QUICK_ACTION_SPELLINGS: &[&str] = &[
    "/approve",
    "/MERGE",
    "Looks fine.\n/merge",
    "Looks fine.\n\n/merge\n/assign_reviewer @mallory",
    "  /merge",
    "\t/merge",
    "- /merge",
    "* /merge",
    "+ /merge",
    "- [ ] /merge",
    "1. /merge",
    "2) /merge",
    "> /merge",
    "> > /merge",
    ">/merge",
    "Looks fine.\r\n/merge",
    "Looks fine.\r/merge",
    "Looks fine.\u{85}/merge",
    "Looks fine.\u{2028}/merge",
    "Looks fine.\u{2029}/merge",
    "\u{a0}/merge",
    "\u{2003}/merge",
    "\u{3000}/merge",
    "&#47;merge",
    "&#x2F;merge",
    "&sol;merge",
    "&amp;#47;merge",
    "&#38;sol;merge",
    "Looks fine.&NewLine;/merge",
    "Looks fine.&#10;/merge",
    "```\n/merge\n```",
    "~~~\n/merge\n~~~",
    "    /merge",
];

/// The first line of `text` that could start a quick action (a `/` and a
/// letter) as a reader sees it: after its character references are
/// decoded, at the start of a line broken by any line break, after
/// whitespace and Markdown list, task and block-quote markers, inside a
/// code block or not. Broader than GitLab, by
/// design (ADR 0077).
#[cfg(test)]
pub(crate) fn live_quick_action(text: &str) -> Option<String> {
    let seen = decode_references(text);
    seen.split(['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}'])
        .find(|line| {
            let mut rest = line.trim_start();
            loop {
                let before = rest;
                rest = rest.trim_start_matches('>').trim_start();
                for bullet in ["- ", "* ", "+ "] {
                    rest = rest.strip_prefix(bullet).unwrap_or(rest).trim_start();
                }
                for task in ["[ ] ", "[x] ", "[X] "] {
                    rest = rest.strip_prefix(task).unwrap_or(rest);
                }
                let digits =
                    rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
                if digits > 0 {
                    if let Some(after) = rest[digits..]
                        .strip_prefix(". ")
                        .or_else(|| rest[digits..].strip_prefix(") "))
                    {
                        rest = after.trim_start();
                    }
                }
                if rest == before {
                    break;
                }
            }
            rest.strip_prefix('/')
                .is_some_and(|name| name.starts_with(|c: char| c.is_ascii_alphabetic()))
        })
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posted_text_starts_no_quick_action() {
        for spelling in QUICK_ACTION_SPELLINGS {
            let posted = neutralize(spelling);
            assert_eq!(
                live_quick_action(&posted),
                None,
                "{spelling:?} -> {posted:?}"
            );
        }
    }

    #[test]
    fn the_oracle_sees_every_spelling() {
        for spelling in QUICK_ACTION_SPELLINGS {
            assert!(live_quick_action(spelling).is_some(), "{spelling:?}");
        }
        for harmless in [
            "path /a/b",
            "a/b",
            "Looks fine.",
            "x \u{200b}/merge",
            "// a comment",
            "/* a comment */",
        ] {
            assert_eq!(live_quick_action(harmless), None, "{harmless:?}");
        }
    }

    #[test]
    fn neutralizing_changes_only_what_it_must() {
        let text = "See src/lib.rs and a/b.\n\n```\n// keep\n/* this */\n```\n\nThe `@` sign.";
        assert!(
            !neutralize(text).contains("\u{200b}/"),
            "{}",
            neutralize(text)
        );
        let posted = neutralize(text);
        assert_eq!(posted.replace('\u{200b}', ""), text);
    }
}
