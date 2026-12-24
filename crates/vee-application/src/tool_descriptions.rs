//! The descriptions of tools, commands and endpoints a change touches (#174).
//!
//! Agents and people read a tool's description, not its code. When a change
//! alters what a tool returns or does, its description, often far from the
//! changed lines or in another file, can stop saying what happens. When the
//! change touches a declaration (the function or type around a changed
//! line), description blocks that name it, such as a tool registration whose
//! handler or output type it is, or a tool of the same name, are sent as
//! excerpts with a note asking whether each still says what happens. A
//! change that touches nothing a description names adds nothing.

use std::collections::{BTreeMap, BTreeSet};

/// The most bytes of description excerpts one review sends, about 2,000
/// tokens.
pub(crate) const MAX_DESCRIPTION_BYTES: usize = 6_144;
/// Lines taken above and below a description line.
const ABOVE: usize = 3;
const BELOW: usize = 6;
/// The fewest characters a touched symbol needs to be looked for.
const MIN_SYMBOL_CHARS: usize = 4;
/// The most touched symbols looked for in other files.
pub(crate) const MAX_SYMBOLS: usize = 48;
/// The most other files read for descriptions.
pub(crate) const MAX_OTHER_FILES: usize = 60;

/// What starts a tool's, command's or endpoint's description.
const MARKERS: [&str; 10] = [
    "Description(",
    "WithDescription(",
    "\"description\"",
    "description:",
    "description=",
    "Short:",
    "Long:",
    "summary:",
    "help=",
    "about =",
];

/// One description block, as sent.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct DescriptionExcerpt {
    pub path: String,
    pub start_line: usize,
    pub end_line: usize,
    pub text: String,
    /// The touched symbols the block names.
    pub names: Vec<String>,
}

/// The symbols of the declarations around and on the given 1-based
/// inclusive `ranges` of a changed file.
pub(crate) fn touched_symbols(path: &str, text: &str, ranges: &[(u64, u64)]) -> BTreeSet<String> {
    let declarations = crate::impact::declaration_lines(path, text);
    let mut symbols = BTreeSet::new();
    for (start, end) in ranges {
        for line in *start..=*end {
            let index = (line as usize).saturating_sub(1);
            if let Some((_, symbol)) = declarations.iter().rev().find(|(at, _)| *at <= index) {
                symbols.insert(symbol.clone());
            }
        }
    }
    symbols.retain(|symbol| is_identifier_like(symbol));
    symbols
}

/// Whether a symbol reads as an identifier rather than a word of prose: it
/// has an `_`, a digit, or a capital after its first letter, and at least
/// `MIN_SYMBOL_CHARS` characters. `Answer` or `Search` would match the text
/// of descriptions themselves.
fn is_identifier_like(symbol: &str) -> bool {
    symbol.chars().count() >= MIN_SYMBOL_CHARS
        && (symbol.contains('_')
            || symbol.chars().any(|c| c.is_ascii_digit())
            || symbol.chars().skip(1).any(|c| c.is_ascii_uppercase()))
}

/// Whether `text` names `symbol` as a whole word.
fn names(text: &str, symbol: &str) -> bool {
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    text.match_indices(symbol).any(|(at, _)| {
        !text[..at].chars().next_back().is_some_and(is_word)
            && !text[at + symbol.len()..]
                .chars()
                .next()
                .is_some_and(is_word)
    })
}

/// The description blocks of `text` that name one of `symbols`, leaving out
/// blocks whose description line is inside `skip` (1-based inclusive
/// ranges, the changed lines the reviewer sees anyway). Overlapping blocks
/// are merged.
pub(crate) fn description_blocks(
    path: &str,
    text: &str,
    symbols: &BTreeSet<String>,
    skip: &[(u64, u64)],
) -> Vec<DescriptionExcerpt> {
    let lines: Vec<&str> = text.lines().collect();
    let mut blocks: Vec<DescriptionExcerpt> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let number = index as u64 + 1;
        if !MARKERS.iter().any(|marker| line.contains(marker))
            || skip
                .iter()
                .any(|(start, end)| (*start..=*end).contains(&number))
        {
            continue;
        }
        let (start, end) = (
            index.saturating_sub(ABOVE),
            (index + BELOW).min(lines.len() - 1),
        );
        let window = lines[start..=end].join("\n");
        let named: Vec<String> = symbols
            .iter()
            .filter(|symbol| names(&window, symbol))
            .cloned()
            .collect();
        if named.is_empty() {
            continue;
        }
        match blocks.last_mut() {
            Some(last) if last.end_line >= start => {
                last.end_line = end + 1;
                last.text = lines[last.start_line - 1..=end].join("\n");
                for name in named {
                    if !last.names.contains(&name) {
                        last.names.push(name);
                    }
                }
            }
            _ => blocks.push(DescriptionExcerpt {
                path: path.to_owned(),
                start_line: start + 1,
                end_line: end + 1,
                text: window,
                names: named,
            }),
        }
    }
    blocks
}

/// The blocks to send, in the given order (the changed files' first), within
/// `MAX_DESCRIPTION_BYTES`; a block that does not fit is left out.
pub(crate) fn bounded(blocks: Vec<DescriptionExcerpt>) -> Vec<DescriptionExcerpt> {
    let mut sent = 0usize;
    blocks
        .into_iter()
        .filter(|block| {
            let fits = sent + block.text.len() <= MAX_DESCRIPTION_BYTES;
            if fits {
                sent += block.text.len();
            }
            fits
        })
        .collect()
}

/// The touched symbols each changed path contributed, for telling which
/// reviewer a block belongs to.
pub(crate) type SymbolOrigins = BTreeMap<String, BTreeSet<String>>;

#[cfg(test)]
#[path = "tests/tool_descriptions.rs"]
mod tests;
