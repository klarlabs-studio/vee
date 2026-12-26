//! Checks the code a finding rests on (#212).
//!
//! A reviewer may cite lines outside its finding's own: a caller, a test, a
//! definition. Vee looks each one up in the version of the file it is said to
//! be in, and in what the reviewer was shown. A finding that rests on a line
//! that is not there, or that its reviewer never saw, stays visible but does
//! not block.

use std::collections::BTreeSet;
use std::path::Path;
use vee_core::{ChangeSet, CitationProblem, CitedLine, CitedVersion, Finding};

/// How a reviewer cites the code its finding rests on.
pub(crate) const CITED_LINES_INSTRUCTIONS: &str = "When a finding rests on code outside its own `path` and `line`, such as a caller, a test or a definition that no longer fits, list each such line in `cited_lines`: its `path` and, as `quote`, the line copied exactly. Vee looks the line up in the file as it is with the change, and a finding with a citation that does not hold cannot block. So check first that the change does not remove the line, and cite only code you were shown. Set `version` to `before` only for a line of the version before the change, such as one the change wrongly removes.";

/// What one reviewer had in front of it.
pub(crate) struct Shown<'a> {
    /// The request as it was sent.
    pub request: &'a serde_json::Value,
    /// Files it read through the snapshot tools.
    pub read_files: BTreeSet<String>,
    /// It may have seen code Vee has no record of: through other tools, or in
    /// the run a cached answer comes from. Then only whether a line exists
    /// can be checked.
    pub maybe_more: bool,
}

/// Look up every line the findings cite and record what is wrong with it.
pub(crate) fn check(
    root: &Path,
    change_set: &ChangeSet,
    shown: &Shown<'_>,
    findings: &mut [Finding],
) -> Result<(), String> {
    for finding in findings {
        for cited in &mut finding.cited_lines {
            let Some(path) = crate::exploration::normalize_path(&cited.path) else {
                cited.problem = Some(CitationProblem::NotInVersion);
                continue;
            };
            cited.path = path;
            cited.problem = problem(root, change_set, shown, cited)?;
        }
        // The finding's own file counts too: a reviewer that only knew its
        // name cannot know what is on a line of it.
        let (Some(path), Some(line)) = (&finding.path, finding.line) else {
            continue;
        };
        if !shown.has_file(path) {
            let source = read(root, change_set, path, CitedVersion::After)?.unwrap_or_default();
            finding.cited_lines.push(CitedLine {
                path: path.clone(),
                quote: source
                    .lines()
                    .nth(line.saturating_sub(1) as usize)
                    .unwrap_or_default()
                    .chars()
                    .take(vee_core::MAX_CITED_LINE_CHARS)
                    .collect(),
                version: CitedVersion::After,
                problem: Some(CitationProblem::NotShown),
            });
        }
    }
    Ok(())
}

fn problem(
    root: &Path,
    change_set: &ChangeSet,
    shown: &Shown<'_>,
    cited: &CitedLine,
) -> Result<Option<CitationProblem>, String> {
    if shown.has_line(cited) {
        return Ok(None);
    }
    let exists = read(root, change_set, &cited.path, cited.version)?
        .is_some_and(|text| holds(&text, &cited.quote));
    Ok(if !exists {
        Some(CitationProblem::NotInVersion)
    } else if shown.maybe_more || shown.read_files.contains(&cited.path) {
        None
    } else {
        Some(CitationProblem::NotShown)
    })
}

fn read(
    root: &Path,
    change_set: &ChangeSet,
    path: &str,
    version: CitedVersion,
) -> Result<Option<String>, String> {
    let path = Path::new(path);
    let bytes = match version {
        CitedVersion::After => vee_git::read_snapshot_file(root, change_set, path)?,
        CitedVersion::Before => vee_git::read_snapshot_base_file(root, change_set, path)?,
    };
    Ok(bytes.and_then(|bytes| String::from_utf8(bytes).ok()))
}

impl Shown<'_> {
    fn files<'b>(&'b self, path: &'b str) -> impl Iterator<Item = &'b serde_json::Value> {
        self.request
            .get("context_files")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter(move |file| file.get("path").and_then(serde_json::Value::as_str) == Some(path))
    }

    /// Whether any text of the file reached the reviewer.
    fn has_file(&self, path: &str) -> bool {
        self.maybe_more
            || self.read_files.contains(path)
            || self.files(path).any(|file| {
                ["content", "base_content", "diff", "excerpts"]
                    .iter()
                    .any(|key| file.get(key).is_some_and(|text| !text.is_null()))
            })
    }

    /// Whether the request itself shows the cited line in the cited version.
    fn has_line(&self, cited: &CitedLine) -> bool {
        self.files(&cited.path).any(|file| {
            let mut text = String::new();
            let (whole, removed) = match cited.version {
                CitedVersion::After => ("content", '+'),
                CitedVersion::Before => ("base_content", '-'),
            };
            if let Some(content) = file.get(whole).and_then(serde_json::Value::as_str) {
                text.push_str(content);
                text.push('\n');
            }
            if let Some(diff) = file.get("diff").and_then(serde_json::Value::as_str) {
                for line in diff.lines() {
                    if let Some(line) = line.strip_prefix([' ', removed]) {
                        text.push_str(line);
                        text.push('\n');
                    }
                }
            }
            if cited.version == CitedVersion::After {
                if let Some(excerpts) = file.get("excerpts") {
                    collect_text(excerpts, &mut text);
                }
            }
            holds(&text, &cited.quote)
        })
    }
}

fn collect_text(value: &serde_json::Value, text: &mut String) {
    match value {
        serde_json::Value::String(part) => {
            text.push_str(part);
            text.push('\n');
        }
        serde_json::Value::Array(parts) => parts.iter().for_each(|part| collect_text(part, text)),
        serde_json::Value::Object(parts) => {
            parts.values().for_each(|part| collect_text(part, text));
        }
        _ => {}
    }
}

/// Whether `text` has the quoted line, or every quoted line. White space does
/// not count, a quote may be part of a line, and marks that models copy along
/// (`+`, line numbers) or put in (`...`) are read as what they are, so that a
/// real finding does not lose its weight over how it was quoted.
fn holds(text: &str, quote: &str) -> bool {
    let lines: Vec<String> = text.lines().map(collapsed).collect();
    let mut quoted = quote
        .lines()
        .filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with("```"))
        .peekable();
    quoted.peek().is_some()
        && quoted.all(|quote| {
            let bare = crate::focused_review::strip_rendered_prefix(quote);
            let unmarked = quote.trim_start().trim_start_matches(['+', '-']);
            [quote, bare, unmarked].into_iter().any(|quote| {
                let quote = collapsed(quote);
                !quote.is_empty()
                    && lines
                        .iter()
                        .any(|line| line.contains(&quote) || holds_around_gaps(line, &quote))
            })
        })
}

/// A quote with `...` or `…` for left-out code: its parts, in order.
fn holds_around_gaps(line: &str, quote: &str) -> bool {
    let quote = quote.replace('…', "...");
    let parts: Vec<&str> = quote
        .split("...")
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect();
    if !quote.contains("...") || parts.is_empty() {
        return false;
    }
    let mut rest = line;
    parts.iter().all(|part| match rest.split_once(part) {
        Some((_, after)) => {
            rest = after;
            true
        }
        None => false,
    })
}

fn collapsed(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Why a finding of blocking severity does not block, for people to read.
pub(crate) fn why_not_blocking(cited: &CitedLine) -> String {
    let quote = collapsed(&cited.quote).replace('`', "'");
    let line = if quote.is_empty() {
        "code".to_owned()
    } else {
        format!("`{quote}`")
    };
    let path = cited.path.replace('`', "'");
    match (cited.problem, cited.version) {
        (Some(CitationProblem::NotShown), _) => format!(
            "Not blocking: this rests on {line} in `{path}`, which Vee did not show the reviewer."
        ),
        (_, CitedVersion::After) => format!(
            "Not blocking: this rests on {line} in `{path}`, and that file has no such line with this change."
        ),
        (_, CitedVersion::Before) => format!(
            "Not blocking: this rests on {line} in `{path}`, and that file had no such line before this change."
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quote_holds_however_a_model_copied_it() {
        let text = "func a(args ...string) {\n\tif visible( path ) != want {\n\t}\n}\n";
        for quote in [
            "if visible( path ) != want {",
            "  if   visible( path ) != want {",
            "visible( path )",
            "+\tif visible( path ) != want {",
            "+ 2 | if visible( path ) != want {",
            "func a(args ...string) {",
            "func a(...) {",
            "if visible(… {",
            "func a(args ...string) {\n\tif visible( path ) != want {",
            "```go\nfunc a(args ...string) {\n```",
        ] {
            assert!(holds(text, quote), "{quote:?}");
        }
        for quote in ["visible(name)", "", "  ", "want ... visible", "```"] {
            assert!(!holds(text, quote), "{quote:?}");
        }
    }

    fn cited(path: &str, quote: &str, version: CitedVersion) -> CitedLine {
        CitedLine {
            path: path.into(),
            quote: quote.into(),
            version,
            problem: None,
        }
    }

    #[test]
    fn a_line_counts_as_shown_in_every_form_the_request_has() {
        let request = serde_json::json!({"context_files": [
            {"path": "whole.go", "base_content": "old()\n", "content": "new()\n"},
            {"path": "diff.go", "content": null, "diff": "@@ -1,2 +1,2 @@\n same()\n-old()\n+new()"},
            {"path": "part.go", "content": null, "excerpts": [{"start_line": 4, "text": "call()\n"}]},
            {"path": "left_out.go", "content": null, "base_content": null, "note": "omitted new()"},
        ]});
        let shown = Shown {
            request: &request,
            read_files: BTreeSet::from(["read.go".to_owned()]),
            maybe_more: false,
        };
        use CitedVersion::{After, Before};
        for (path, quote, version, expected) in [
            ("whole.go", "new()", After, true),
            ("whole.go", "old()", After, false),
            ("whole.go", "old()", Before, true),
            ("diff.go", "new()", After, true),
            ("diff.go", "same()", After, true),
            ("diff.go", "old()", After, false),
            ("diff.go", "old()", Before, true),
            ("diff.go", "new()", Before, false),
            ("part.go", "call()", After, true),
            ("left_out.go", "new()", After, false),
        ] {
            assert_eq!(
                shown.has_line(&cited(path, quote, version)),
                expected,
                "{quote} in {path}, {version:?}"
            );
        }
        for (path, expected) in [
            ("whole.go", true),
            ("part.go", true),
            ("read.go", true),
            ("left_out.go", false),
            ("other.go", false),
        ] {
            assert_eq!(shown.has_file(path), expected, "{path}");
        }
    }
}
