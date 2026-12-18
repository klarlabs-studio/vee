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
///
/// Hosts decode character references before they look for any of these, so
/// `&#99;loses #12` or `&commat;user` would get past checks on the raw text.
/// The checks therefore run on the text as decoded (see
/// [`decode_references`]), and whatever could still decode is made inert.
pub(crate) fn sanitize(text: &str) -> String {
    let text = decode_references(text)
        .replace("<!-- vee:", "&lt;!-- vee:")
        .replace('@', "@\u{200b}");
    let text = vee_hosting::inert_quick_actions(&split_closing_keywords(&text));
    inert_references(&text)
}

/// How many times a reference written inside a reference is decoded before
/// what is left is made inert instead (see [`inert_references`]).
const MAX_REFERENCE_DEPTH: usize = 8;

/// Named character references whose value is significant (see
/// [`significant`]): the only names that can spell a closing keyword, a
/// mention, a marker or a quick action once a host decodes them. These are
/// the names with an ASCII value, and the dotless and dotted I, which some
/// matchers fold to `i`. Every other HTML name decodes to a character that
/// is not significant.
const SIGNIFICANT_NAMED_REFERENCES: &[(&str, &str)] = &[
    ("Tab", "\t"),
    ("NewLine", "\n"),
    ("excl", "!"),
    ("quot", "\""),
    ("QUOT", "\""),
    ("num", "#"),
    ("dollar", "$"),
    ("percnt", "%"),
    ("amp", "&"),
    ("AMP", "&"),
    ("apos", "'"),
    ("lpar", "("),
    ("rpar", ")"),
    ("ast", "*"),
    ("midast", "*"),
    ("plus", "+"),
    ("comma", ","),
    ("period", "."),
    ("sol", "/"),
    ("colon", ":"),
    ("semi", ";"),
    ("lt", "<"),
    ("LT", "<"),
    ("equals", "="),
    ("gt", ">"),
    ("GT", ">"),
    ("quest", "?"),
    ("commat", "@"),
    ("lsqb", "["),
    ("lbrack", "["),
    ("bsol", "\\"),
    ("rsqb", "]"),
    ("rbrack", "]"),
    ("Hat", "^"),
    ("lowbar", "_"),
    ("UnderBar", "_"),
    ("grave", "`"),
    ("DiacriticalGrave", "`"),
    ("lcub", "{"),
    ("lbrace", "{"),
    ("verbar", "|"),
    ("vert", "|"),
    ("VerticalLine", "|"),
    ("rcub", "}"),
    ("rbrace", "}"),
    ("fjlig", "fj"),
    ("imath", "\u{131}"),
    ("inodot", "\u{131}"),
    ("Idot", "\u{130}"),
];

/// Names HTML also decodes without the closing semicolon (its legacy
/// references) that have an ASCII value.
const LEGACY_ASCII_NAMES: &[&str] = &["amp", "AMP", "lt", "LT", "gt", "GT", "quot", "QUOT"];

/// Letters outside ASCII that a case-insensitive match folds to an ASCII one:
/// LATIN SMALL LETTER LONG S and KELVIN SIGN fold to `s` and `k`; the dotted
/// and dotless I fold to `i` in some matchers.
fn fold_char(c: char) -> char {
    match c {
        '\u{17f}' => 's',
        '\u{212a}' => 'k',
        '\u{130}' | '\u{131}' => 'i',
        c => c.to_ascii_lowercase(),
    }
}

/// A word as a case-insensitive closing-keyword match sees it.
fn fold(word: &str) -> String {
    word.chars().map(fold_char).collect()
}

/// Whether a decoded character could take part in what [`sanitize`]
/// neutralizes: ASCII, or a letter a case-insensitive match folds to ASCII.
fn significant(c: char) -> bool {
    c.is_ascii() || fold_char(c).is_ascii()
}

/// The character reference `text` starts with (`text` begins with `&`), when
/// a host would decode it to something significant: its length and value.
/// Numeric references are read as HTML reads them, with or without the
/// semicolon; named ones need it, except HTML's legacy names.
fn reference(text: &str) -> Option<(usize, &str, String)> {
    let body = text.strip_prefix('&')?;
    if let Some(number) = body.strip_prefix('#') {
        let (radix, digits, prefix) = match number.strip_prefix(['x', 'X']) {
            Some(hex) => (16, hex, 3),
            None => (10, number, 2),
        };
        let length = digits
            .find(|c: char| !c.is_digit(radix))
            .unwrap_or(digits.len());
        if length == 0 {
            return None;
        }
        // Leading zeros do not change the value; too many digits overflow
        // to a value HTML replaces with U+FFFD, which is not significant.
        let value = digits[..length]
            .chars()
            .filter_map(|digit| digit.to_digit(radix))
            .try_fold(0u32, |value, digit| {
                value.checked_mul(radix)?.checked_add(digit)
            })
            .and_then(char::from_u32)
            .filter(|c| *c != '\0' && significant(*c))?;
        let semicolon = usize::from(digits[length..].starts_with(';'));
        let end = prefix + length + semicolon;
        return Some((end, &text[..end], value.to_string()));
    }
    let name_length = body
        .find(|c: char| !c.is_ascii_alphanumeric())
        .unwrap_or(body.len());
    let name = &body[..name_length];
    if body[name_length..].starts_with(';') {
        if let Some((_, value)) = SIGNIFICANT_NAMED_REFERENCES
            .iter()
            .find(|(known, _)| *known == name)
        {
            let end = name_length + 2;
            return Some((end, &text[..end], (*value).to_owned()));
        }
    }
    // HTML decodes the longest legacy name that prefixes the text.
    LEGACY_ASCII_NAMES
        .iter()
        .filter(|legacy| name.starts_with(*legacy))
        .max_by_key(|legacy| legacy.len())
        .and_then(|legacy| {
            SIGNIFICANT_NAMED_REFERENCES
                .iter()
                .find(|(known, _)| known == legacy)
                .map(|(_, value)| {
                    let end = legacy.len() + 1;
                    (end, &text[..end], (*value).to_owned())
                })
        })
}

/// What Vee writes for a decoded value: the value itself, except that `<`
/// and `>` stay escaped, so markup the text escaped is still shown as text.
fn replacement(value: &str) -> &str {
    match value {
        "<" => "&lt;",
        ">" => "&gt;",
        value => value,
    }
}

/// `text` with every significant reference decoded once.
fn decode_once(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        match reference(rest) {
            Some((length, _, value)) => {
                out.push_str(replacement(&value));
                rest = &rest[length..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// `text` as a reader sees it once a host decodes its character references,
/// however deeply they are written inside each other (`&amp;#99;`,
/// `&#38;commat;`), so neutralizing works on what is shown and not on how it
/// was spelled. Escaped `<` and `>` stay escaped.
pub(crate) fn decode_references(text: &str) -> String {
    let mut current = text.to_owned();
    for _ in 0..MAX_REFERENCE_DEPTH {
        let next = decode_once(&current);
        if next == current {
            break;
        }
        current = next;
    }
    current
}

/// `text` with a zero-width space after the `&` of every reference a host
/// could still decode into something significant: references nested deeper
/// than [`MAX_REFERENCE_DEPTH`]. Such a reference then shows as written and
/// never decodes, however many times a host decodes the text.
pub(crate) fn inert_references(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        out.push('&');
        if reference(rest).is_some_and(|(_, written, value)| replacement(&value) != written) {
            out.push(ZERO_WIDTH_SPACE);
        }
        rest = &rest[1..];
    }
    out.push_str(rest);
    out
}

/// Put a zero-width space after the first letter of every closing keyword,
/// matched case-insensitively (see [`fold`]).
fn split_closing_keywords(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(char::is_alphanumeric) {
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
        if !preceded_by_word && CLOSING_KEYWORDS.contains(&fold(word).as_str()) {
            let first = word.chars().next().map_or(0, char::len_utf8);
            out.push_str(&word[..first]);
            out.push(ZERO_WIDTH_SPACE);
            out.push_str(&word[first..]);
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

    /// What a reader can end up seeing: the text with character references
    /// decoded again and again, as a host that decodes once, twice or more
    /// would show it. Written apart from Vee's decoder, as the test's oracle.
    fn rendered(text: &str) -> String {
        const NAMED: &[(&str, &str)] = &[
            ("amp", "&"),
            ("AMP", "&"),
            ("commat", "@"),
            ("sol", "/"),
            ("num", "#"),
            ("colon", ":"),
            ("lt", "<"),
            ("gt", ">"),
            ("excl", "!"),
            ("imath", "\u{131}"),
            ("inodot", "\u{131}"),
            ("Idot", "\u{130}"),
        ];
        let mut current = text.to_owned();
        for _ in 0..64 {
            let mut out = String::new();
            let mut rest = current.as_str();
            while let Some(at) = rest.find('&') {
                out.push_str(&rest[..at]);
                rest = &rest[at..];
                let body = &rest[1..];
                let numeric = body.strip_prefix('#').and_then(|digits| {
                    let (radix, digits, skip) = match digits.strip_prefix(['x', 'X']) {
                        Some(hex) => (16, hex, 3),
                        None => (10, digits, 2),
                    };
                    let length = digits
                        .find(|c: char| !c.is_digit(radix))
                        .unwrap_or(digits.len());
                    let value = u32::from_str_radix(&digits[..length], radix).ok()?;
                    let semicolon = usize::from(digits[length..].starts_with(';'));
                    Some((
                        skip + length + semicolon,
                        char::from_u32(value)?.to_string(),
                    ))
                });
                let named = || {
                    NAMED.iter().find_map(|(name, value)| {
                        body.strip_prefix(name)
                            .filter(|after| after.starts_with(';'))
                            .map(|_| (name.len() + 2, (*value).to_owned()))
                    })
                };
                match numeric.or_else(named) {
                    Some((length, value)) => {
                        out.push_str(&value);
                        rest = &rest[length..];
                    }
                    None => {
                        out.push('&');
                        rest = &rest[1..];
                    }
                }
            }
            out.push_str(rest);
            if out == current {
                break;
            }
            current = out;
        }
        current
    }

    /// Ways to write `c` that a host decodes back to it: decimal, padded,
    /// hex in either case, with and without the semicolon, by name.
    fn encodings(c: char) -> Vec<String> {
        let code = u32::from(c);
        let mut all = vec![
            format!("&#{code};"),
            format!("&#{code:07};"),
            format!("&#x{code:x};"),
            format!("&#X{code:04X};"),
            format!("&#{code}"),
            format!("&#x{code:x}"),
        ];
        let named = match c {
            '@' => Some("commat"),
            '/' => Some("sol"),
            '#' => Some("num"),
            ':' => Some("colon"),
            _ => None,
        };
        all.extend(named.map(|name| format!("&{name};")));
        all
    }

    /// `encoded` with its leading `&` itself encoded, `depth` times over.
    fn nested(encoded: &str, depth: usize) -> String {
        let mut text = encoded.to_owned();
        for level in 0..depth {
            let ampersand = ["&amp;", "&#38;", "&#x26;", "&AMP;"][level % 4];
            text = text.replacen('&', ampersand, 1);
        }
        text
    }

    /// Every word a host may read as a closing keyword, folded the way a
    /// case-insensitive match folds it.
    fn closing_words(text: &str) -> Vec<String> {
        text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .map(fold)
            .filter(|word| CLOSING_KEYWORDS.contains(&word.as_str()))
            .collect()
    }

    fn assert_inert(input: &str) {
        let merged = merge("", input, HEAD).unwrap();
        let seen = rendered(&merged);
        assert_eq!(
            closing_words(&seen),
            Vec::<String>::new(),
            "{input:?} -> {seen:?}"
        );
        assert!(
            !seen
                .split('@')
                .skip(1)
                .any(|after| after.starts_with(|c: char| c.is_alphanumeric())),
            "{input:?} mentions someone: {seen:?}"
        );
        for line in seen.lines() {
            assert!(!line.trim_start().starts_with('/'), "{input:?}: {line:?}");
        }
        assert!(
            matches!(section(&merged), Section::Present { .. }),
            "{input:?}"
        );
        assert_eq!(merged.matches(END).count(), 1, "{input:?}");
    }

    #[test]
    fn entity_encoded_closing_keywords_close_no_issue() {
        for keyword in CLOSING_KEYWORDS {
            let capitalized = format!("{}{}", keyword[..1].to_ascii_uppercase(), &keyword[1..]);
            for written in [
                keyword.to_string(),
                capitalized,
                keyword.to_ascii_uppercase(),
            ] {
                for (at, letter) in written.char_indices() {
                    for encoded in encodings(letter) {
                        for depth in 0..3 {
                            let word = format!(
                                "{}{}{}",
                                &written[..at],
                                nested(&encoded, depth),
                                &written[at + 1..]
                            );
                            for phrase in [
                                format!("{word} #12"),
                                format!("This {word}: org/repo#4."),
                                format!("({word} https://github.com/o/r/issues/5)"),
                            ] {
                                assert_inert(&phrase);
                            }
                        }
                    }
                }
                // Every letter encoded at once.
                let whole: String = written
                    .chars()
                    .map(|c| format!("&#{};", u32::from(c)))
                    .collect();
                assert_inert(&format!("{whole} #12"));
                assert_inert(&format!("{} #12", nested(&whole.replace('&', "&amp;"), 1)));
            }
        }
    }

    #[test]
    fn entity_encoded_mentions_and_quick_actions_stay_inert() {
        for encoded in encodings('@') {
            for depth in 0..4 {
                let at = nested(&encoded, depth);
                assert_inert(&format!("Thanks {at}octocat and {at}org/team."));
                assert_inert(&format!("{at}octocat"));
            }
        }
        for encoded in encodings('/') {
            for depth in 0..4 {
                let slash = nested(&encoded, depth);
                assert_inert(&format!("Summary\n{slash}approve\n  {slash}merge"));
                assert_inert(&format!("{slash}label ~x"));
            }
        }
        for encoded in encodings('#') {
            assert_inert(&format!("Fixes {encoded}12"));
        }
    }

    #[test]
    fn deeply_nested_references_are_never_rebuilt() {
        for depth in 0..24 {
            assert_inert(&format!("{}loses #12", nested("&#99;", depth)));
            assert_inert(&format!("{}octocat", nested("&commat;", depth)));
        }
    }

    #[test]
    fn letters_a_case_insensitive_match_folds_to_ascii_are_split() {
        for phrase in [
            "Clo\u{17f}es #1",
            "clo&#383;es #1",
            "clo&#x17F;es #1",
            "\u{130}mplements #2",
            "\u{131}mplements #2",
            "&#304;mplements #2",
            "&imath;mplements #2",
            "&inodot;mplements #2",
            "&Idot;mplements #2",
            "f&amp;imath;xes #3",
        ] {
            assert_inert(phrase);
        }
    }

    /// Issue #127: every spelling of a quick action the comment path guards
    /// against is inert in the description too.
    #[test]
    fn drafted_text_starts_no_quick_action_however_it_is_spelled() {
        use crate::posted_text::{live_quick_action, QUICK_ACTION_SPELLINGS};
        for spelling in QUICK_ACTION_SPELLINGS {
            let merged = merge("", spelling, HEAD).unwrap();
            assert_eq!(
                live_quick_action(&merged),
                None,
                "{spelling:?} -> {merged:?}"
            );
        }
    }

    #[test]
    fn entity_encoded_markers_are_not_forged() {
        for marker in [END, START, OPT_OUT] {
            let encoded = marker.replace('<', "&lt;").replace('>', "&gt;");
            let numeric = marker.replace('<', "&#60;").replace('>', "&#x3e;");
            let double = marker.replace('<', "&amp;lt;").replace('>', "&amp;#62;");
            for text in [encoded, numeric, double] {
                let merged = merge("", &text, HEAD).unwrap();
                assert_eq!(merged.matches(END).count(), 1, "{text}");
                assert_eq!(merged.matches(OPT_OUT).count(), 1, "{text}");
                assert!(matches!(section(&merged), Section::Present { .. }));
            }
        }
    }

    #[test]
    fn references_read_the_same_after_neutralizing() {
        for text in [
            "R&D &amp; QA: `a && b`, &eacute;t&eacute; &copy; 2026",
            "Generic &lt;T&gt; and Vec&#60;u8&#x3E;",
            "&#99;loses #12 by &commat;octocat",
            "&amp;#99;loses #12",
            "&#38;#x63;loses #12 &sol;approve",
            "line one&#10;/merge",
        ] {
            let merged = merge("", text, HEAD).unwrap();
            assert!(
                rendered(&merged)
                    .replace(ZERO_WIDTH_SPACE, "")
                    .contains(&rendered(text)),
                "{text:?} -> {merged:?}"
            );
            assert_inert(text);
        }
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
