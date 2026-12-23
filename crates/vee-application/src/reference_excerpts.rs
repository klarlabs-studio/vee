//! Excerpts of an impact reference (#164): instead of the whole file, its
//! header, the top-level declaration around each line that uses a changed
//! symbol, and a one-line outline of its other declarations. Line numbers
//! are the file's own, so anything said about a reference still points at
//! the right place.

use serde::Serialize;

/// Lines of a file's header (package, imports, module docs) sent at most.
const HEADER_LINES: usize = 40;
/// A declaration longer than this is cut around the line that uses the
/// change.
const MAX_DECLARATION_LINES: usize = 120;
/// Lines kept on each side of that line when a declaration is cut, or when
/// no declaration encloses it.
const WINDOW_LINES: usize = 40;
/// Characters of a declaring line kept in the outline.
const OUTLINE_LINE_CHARS: usize = 200;

/// One continuous part of a reference, with 1-based inclusive line numbers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Excerpt {
    pub start_line: usize,
    pub end_line: usize,
    /// The declaration it shows, or `None` for the header or a window.
    pub symbol: Option<String>,
    /// Whether the declaration was cut around the line that uses the change.
    pub truncated: bool,
    pub text: String,
}

/// A declaring line not shown in any excerpt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct OutlineEntry {
    pub line: usize,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReferenceExcerpts {
    pub excerpts: Vec<Excerpt>,
    pub outline: Vec<OutlineEntry>,
}

impl ReferenceExcerpts {
    /// Bytes of reference text this sends: what the budget is charged.
    pub fn sent_bytes(&self) -> usize {
        self.excerpts
            .iter()
            .map(|excerpt| excerpt.text.len())
            .sum::<usize>()
            + self
                .outline
                .iter()
                .map(|entry| entry.text.len())
                .sum::<usize>()
    }
}

struct Range {
    start: usize,
    end: usize,
    symbol: Option<String>,
    truncated: bool,
}

/// Excerpts of `text` (the file at `path`) around `evidence_lines`, the
/// 1-based lines where it uses a changed symbol. Lines of 0, as a co-change
/// edge has, or past the end are ignored: such a reference gets its header
/// and outline only.
pub(crate) fn excerpt_reference(
    path: &str,
    text: &str,
    evidence_lines: &[u32],
) -> ReferenceExcerpts {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let count = lines.len();
    let declarations = declarations(path, text, &lines);
    let mut ranges = Vec::new();
    let first_declaration = declarations
        .first()
        .map_or(count + 1, |declaration| declaration.start);
    let header_end = (first_declaration - 1).min(HEADER_LINES).min(count);
    if header_end >= 1 {
        ranges.push(Range {
            start: 1,
            end: header_end,
            symbol: None,
            truncated: false,
        });
    }
    let mut evidence: Vec<usize> = evidence_lines
        .iter()
        .map(|line| *line as usize)
        .filter(|line| (1..=count).contains(line))
        .collect();
    evidence.sort_unstable();
    evidence.dedup();
    for line in evidence {
        let window = |symbol: Option<String>, low: usize, high: usize| Range {
            start: line.saturating_sub(WINDOW_LINES).max(low),
            end: (line + WINDOW_LINES).min(high),
            // A window before any declaration cuts none.
            truncated: symbol.is_some(),
            symbol,
        };
        let enclosing = declarations
            .iter()
            .enumerate()
            .rev()
            .find(|(_, declaration)| declaration.start <= line);
        ranges.push(match enclosing {
            Some((index, declaration)) => {
                let end = declarations
                    .get(index + 1)
                    .map_or(count, |next| next.start - 1);
                let symbol = Some(declaration.symbol.clone());
                if end + 1 - declaration.start > MAX_DECLARATION_LINES {
                    window(symbol, declaration.start, end)
                } else {
                    Range {
                        start: declaration.start,
                        end,
                        symbol,
                        truncated: false,
                    }
                }
            }
            None => window(None, 1, first_declaration - 1),
        });
    }
    let ranges = merge(ranges);
    let shown = |line: usize| {
        ranges
            .iter()
            .any(|range| (range.start..=range.end).contains(&line))
    };
    let outline = declarations
        .iter()
        .filter(|declaration| !shown(declaration.line))
        .map(|declaration| OutlineEntry {
            line: declaration.line,
            text: lines[declaration.line - 1]
                .trim()
                .chars()
                .take(OUTLINE_LINE_CHARS)
                .collect(),
        })
        .collect();
    let excerpts = ranges
        .into_iter()
        .map(|range| Excerpt {
            text: lines[range.start - 1..range.end].concat(),
            start_line: range.start,
            end_line: range.end,
            symbol: range.symbol,
            truncated: range.truncated,
        })
        .collect();
    ReferenceExcerpts { excerpts, outline }
}

/// A declaration: where it starts (its comments and attributes directly
/// above included), its declaring line, and its name; all 1-based.
struct Declaration {
    start: usize,
    line: usize,
    symbol: String,
}

/// The declarations of `text`, in order. The comment and attribute lines
/// directly above a declaring line (no blank line between) belong to that
/// declaration, not to the one before it.
fn declarations(path: &str, text: &str, lines: &[&str]) -> Vec<Declaration> {
    let mut previous = 0usize;
    crate::impact::declaration_lines(path, text)
        .into_iter()
        .map(|(index, symbol)| {
            let line = index + 1;
            let mut start = line;
            while start - 1 > previous && is_leading_line(lines[start - 2]) {
                start -= 1;
            }
            previous = line;
            Declaration {
                start,
                line,
                symbol,
            }
        })
        .collect()
}

/// A comment, doc comment, attribute or decorator line.
fn is_leading_line(line: &str) -> bool {
    let line = line.trim_start();
    ["//", "#", "/*", "*", "@", "--"]
        .iter()
        .any(|marker| line.starts_with(marker))
}

/// Overlapping or adjacent ranges of the same declaration (or both of none)
/// become one. Ranges of different declarations stay apart, each with its
/// own symbol and `truncated` mark; they never overlap, since each lies
/// within its own declaration.
fn merge(mut ranges: Vec<Range>) -> Vec<Range> {
    ranges.sort_by_key(|range| (range.start, range.end));
    let mut merged: Vec<Range> = Vec::new();
    for range in ranges {
        match merged.last_mut() {
            Some(last) if range.start <= last.end + 1 && range.symbol == last.symbol => {
                last.end = last.end.max(range.end);
                last.truncated |= range.truncated;
            }
            _ => merged.push(range),
        }
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Go file: package and imports, then `count` functions of
    /// `body` lines each, named f1, f2, ….
    fn go_file(count: usize, body: usize) -> String {
        let mut text = String::from("package demo\n\nimport \"fmt\"\n\n");
        for function in 1..=count {
            text.push_str(&format!("func f{function}() {{\n"));
            for line in 0..body {
                text.push_str(&format!("\tfmt.Println(\"f{function} line {line}\")\n"));
            }
            text.push_str("}\n\n");
        }
        text
    }

    fn line_of(text: &str, needle: &str) -> u32 {
        text.lines().position(|line| line.contains(needle)).unwrap() as u32 + 1
    }

    #[test]
    fn a_reference_sends_its_header_the_enclosing_function_and_an_outline() {
        let text = go_file(30, 8);
        let call = line_of(&text, "f20 line 3");
        let excerpted = excerpt_reference("demo.go", &text, &[call]);

        assert_eq!(excerpted.excerpts.len(), 2, "{excerpted:?}");
        let header = &excerpted.excerpts[0];
        assert_eq!((header.start_line, header.end_line), (1, 4));
        assert!(header.text.starts_with("package demo\n"));
        let function = &excerpted.excerpts[1];
        assert_eq!(function.symbol.as_deref(), Some("f20"));
        assert!(!function.truncated);
        assert_eq!(function.start_line as u32, line_of(&text, "func f20()"));
        assert!(function.text.starts_with("func f20() {\n"));
        assert!(function.text.contains("f20 line 3"));
        assert!(!function.text.contains("f19") && !function.text.contains("f21"));
        // Real line numbers: the excerpt's first line is that line of the file.
        let file_lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            function.text.lines().next(),
            Some(file_lines[function.start_line - 1])
        );

        let outlined: Vec<&str> = excerpted
            .outline
            .iter()
            .map(|entry| entry.text.as_str())
            .collect();
        assert_eq!(outlined.len(), 29);
        assert!(outlined.contains(&"func f1() {") && !outlined.contains(&"func f20() {"));
        assert!(excerpted.sent_bytes() < text.len() / 4);
    }

    #[test]
    fn two_uses_in_one_function_give_one_excerpt_and_a_long_function_is_cut() {
        let text = go_file(3, 8);
        let first = line_of(&text, "f2 line 1");
        let second = line_of(&text, "f2 line 6");
        let excerpted = excerpt_reference("demo.go", &text, &[second, first, first]);
        let functions: Vec<_> = excerpted
            .excerpts
            .iter()
            .filter(|excerpt| excerpt.symbol.is_some())
            .collect();
        assert_eq!(functions.len(), 1);

        let long = go_file(2, 300);
        let call = line_of(&long, "f2 line 150");
        let excerpted = excerpt_reference("demo.go", &long, &[call]);
        let cut = excerpted
            .excerpts
            .iter()
            .find(|excerpt| excerpt.symbol.is_some())
            .unwrap();
        assert!(cut.truncated);
        assert_eq!(
            (cut.start_line as u32, cut.end_line as u32),
            (call - 40, call + 40)
        );
        assert_eq!(cut.symbol.as_deref(), Some("f2"));
    }

    /// A co-change edge has no line: the reference sends its header and
    /// outline only.
    #[test]
    fn a_reference_without_a_line_sends_its_header_and_outline_only() {
        let text = go_file(4, 5);
        let excerpted = excerpt_reference("demo.go", &text, &[0]);
        assert_eq!(excerpted.excerpts.len(), 1);
        assert!(excerpted.excerpts[0].symbol.is_none());
        assert_eq!(excerpted.outline.len(), 4);
        assert_eq!(excerpted.outline[0].text, "func f1() {");
    }

    /// A cut declaration next to a complete one: two excerpts, each with
    /// its own symbol and its own `truncated` mark (review of #178).
    #[test]
    fn neighbouring_declarations_keep_their_own_symbol_and_truncated_mark() {
        let mut text = String::from("package demo\n\n");
        text.push_str("func long() {\n");
        for line in 0..200 {
            text.push_str(&format!("\tlong{line}()\n"));
        }
        text.push_str("}\nfunc short() {\n\tshortcall()\n}\n");
        let near_end = line_of(&text, "long199()");
        let short = line_of(&text, "shortcall()");
        let excerpted = excerpt_reference("demo.go", &text, &[near_end, short]);
        let declarations: Vec<(Option<&str>, bool)> = excerpted
            .excerpts
            .iter()
            .filter(|excerpt| excerpt.symbol.is_some())
            .map(|excerpt| (excerpt.symbol.as_deref(), excerpt.truncated))
            .collect();
        assert_eq!(
            declarations,
            [(Some("long"), true), (Some("short"), false)],
            "{excerpted:?}"
        );
    }

    /// The comment directly above a declaration belongs to it: its excerpt
    /// starts there, and the declaration before does not carry it.
    #[test]
    fn a_declaration_brings_the_comment_directly_above_it() {
        let text = "package demo\n\n// first does one thing.\nfunc first() {\n\tone()\n}\n\n// second does another.\n// It has two comment lines.\nfunc second() {\n\ttwo()\n}\n";
        let excerpted = excerpt_reference("demo.go", text, &[5, 11]);
        let first = excerpted
            .excerpts
            .iter()
            .find(|excerpt| excerpt.symbol.as_deref() == Some("first"))
            .unwrap();
        let second = excerpted
            .excerpts
            .iter()
            .find(|excerpt| excerpt.symbol.as_deref() == Some("second"))
            .unwrap();
        assert!(
            first.text.starts_with("// first does one thing.\n"),
            "{first:?}"
        );
        assert!(!first.text.contains("second does another"), "{first:?}");
        assert_eq!(second.start_line, 8);
        assert!(
            second
                .text
                .starts_with("// second does another.\n// It has two"),
            "{second:?}"
        );
        // The header stops before the first declaration's comment.
        assert!(
            !excerpted.excerpts[0].text.contains("first does"),
            "{:?}",
            excerpted.excerpts[0]
        );
    }

    #[test]
    fn rust_methods_and_python_functions_are_declarations_too() {
        let rust = "use std::fmt;\n\nstruct Store;\n\nimpl Store {\n    fn alpha(&self) -> u8 {\n        1\n    }\n\n    fn beta(&self) -> u8 {\n        2\n    }\n}\n";
        let excerpted = excerpt_reference("lib.rs", rust, &[11]);
        let method = excerpted
            .excerpts
            .iter()
            .find(|excerpt| excerpt.symbol.is_some())
            .unwrap();
        assert_eq!(method.symbol.as_deref(), Some("beta"));
        assert_eq!(method.start_line, 10);
        assert!(!method.text.contains("fn alpha"));

        let python =
            "import os\n\n\ndef first():\n    return 1\n\n\ndef second():\n    return os.sep\n";
        let excerpted = excerpt_reference("m.py", python, &[9]);
        let function = excerpted
            .excerpts
            .iter()
            .find(|excerpt| excerpt.symbol.is_some())
            .unwrap();
        assert_eq!(
            (function.symbol.as_deref(), function.start_line),
            (Some("second"), 8)
        );
        assert_eq!(
            excerpted
                .outline
                .iter()
                .map(|entry| entry.line)
                .collect::<Vec<_>>(),
            vec![4]
        );
    }
}
