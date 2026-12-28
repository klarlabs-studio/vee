//! Checks the code a finding rests on (#212).
//!
//! A reviewer may cite lines outside its finding's own: a caller, a test, a
//! definition. Vee looks each one up in the version of the file it is said to
//! be in, and in what the reviewer was shown. A finding that rests on a line
//! that is not there, or that its reviewer never saw, stays visible but does
//! not block, unless another line it cites holds. Every such finding is counted
//! and named in the review, its summary and the gate's reasons.

use std::collections::BTreeSet;
use std::path::Path;
use vee_core::{ChangeSet, CitationProblem, CitedLine, CitedVersion, Finding, GateDecision};

/// How a reviewer cites the code its finding rests on.
pub(crate) const CITED_LINES_INSTRUCTIONS: &str = "When a finding rests on code outside its own `path` and `line`, such as a caller, a test or a definition that no longer fits, list each such line in `cited_lines`: its `path` and, as `quote`, the line copied exactly. Vee looks the line up in the file as it is with the change, and a finding none of whose citations holds cannot block. So check first that the change does not remove the line, and cite only code you were shown. Set `version` to `before` only for a line of the version before the change, such as one the change wrongly removes.";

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
        let own_line = match (&finding.path, finding.line) {
            (Some(path), Some(line)) => read(root, change_set, path, CitedVersion::After)?
                .and_then(|text| Some(text.lines().nth(line.checked_sub(1)? as usize)?.to_owned())),
            _ => None,
        };
        // Citing the finding's own line again supports nothing.
        let own_path = finding.path.clone();
        finding.cited_lines.retain(|cited| {
            cited.version != CitedVersion::After
                || crate::exploration::normalize_path(&cited.path) != own_path
                || !own_line
                    .as_deref()
                    .is_some_and(|line| holds(line, &cited.quote))
        });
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
        if let (Some(path), Some(_)) = (&finding.path, finding.line) {
            if !shown.has_file(path) {
                finding.cited_lines.push(CitedLine {
                    path: path.clone(),
                    quote: own_line
                        .unwrap_or_default()
                        .chars()
                        .take(vee_core::MAX_CITED_LINE_CHARS)
                        .collect(),
                    version: CitedVersion::After,
                    problem: Some(CitationProblem::FileNotShown),
                });
            }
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
        // `carried_elsewhere` shows the code around earlier findings (#230).
        ["context_files", "carried_elsewhere"]
            .into_iter()
            .filter_map(|part| self.request.get(part)?.as_array())
            .flatten()
            .filter(move |file| file.get("path").and_then(serde_json::Value::as_str) == Some(path))
    }

    /// Whether any text of the file reached the reviewer.
    fn has_file(&self, path: &str) -> bool {
        self.maybe_more
            || self.read_files.contains(path)
            || self.files(path).any(|file| {
                ["content", "base_content", "diff", "excerpts", "source"]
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
                for part in ["excerpts", "source"] {
                    if let Some(shown) = file.get(part) {
                        collect_text(shown, &mut text);
                    }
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

/// A finding that would block, had the code it rests on held.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct HeldFinding {
    pub finding_id: String,
    pub path: Option<String>,
    pub line: Option<u32>,
    pub cited: CitedLine,
}

/// The findings of a review that do not block only because of what they cite,
/// judged by the policy its gate used.
pub(crate) fn held_findings(gate: &GateDecision, findings: &[Finding]) -> Vec<HeldFinding> {
    let Some(inputs) = gate.replay_inputs.as_ref() else {
        return Vec::new();
    };
    let mut held: Vec<HeldFinding> = inputs
        .policy
        .held_by_citations(&inputs.reviewer_policies, findings)
        .filter_map(|finding| {
            Some(HeldFinding {
                finding_id: finding.id.clone(),
                path: finding.path.clone(),
                line: finding.line,
                cited: finding.unsupported_citation()?.clone(),
            })
        })
        .collect();
    held.sort_by(|a, b| a.finding_id.cmp(&b.finding_id));
    held
}

/// The summary's section naming those findings. It is open, not collapsed: a
/// right finding that lost its weight must be easy to notice.
pub(crate) fn held_section(held: &[HeldFinding]) -> Option<String> {
    if held.is_empty() {
        return None;
    }
    let mut text = format!("**{}:**", vee_core::held_by_citations_reason(held.len()));
    for finding in held {
        text.push_str(&format!(
            "\n- `{}:{}` ({}). {}",
            finding.path.as_deref().unwrap_or("").replace('`', "'"),
            finding.line.unwrap_or(0),
            finding.finding_id,
            crate::posted_text::neutralize(&why_not_blocking(&finding.cited)),
        ));
    }
    Some(text)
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
        (Some(CitationProblem::NotShown | CitationProblem::FileNotShown), _) => format!(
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
    fn a_reader_learns_which_line_failed_and_why() {
        use CitationProblem::{FileNotShown, NotInVersion, NotShown};
        use CitedVersion::{After, Before};
        for (quote, version, problem, expected) in [
            (
                "run()",
                After,
                NotInVersion,
                "`run()` in `a.go`, and that file has no such line with this change.",
            ),
            (
                "run()",
                Before,
                NotInVersion,
                "`run()` in `a.go`, and that file had no such line before this change.",
            ),
            (
                "run()",
                Before,
                NotShown,
                "`run()` in `a.go`, which Vee did not show the reviewer.",
            ),
            (
                "",
                After,
                FileNotShown,
                "code in `a.go`, which Vee did not show the reviewer.",
            ),
            // Neither can end the code span and add text of its own.
            (
                "a ` b",
                After,
                NotShown,
                "`a ' b` in `a.go`, which Vee did not show the reviewer.",
            ),
        ] {
            let text = why_not_blocking(&CitedLine {
                path: "a.go".into(),
                quote: quote.into(),
                version,
                problem: Some(problem),
            });
            assert_eq!(text, format!("Not blocking: this rests on {expected}"));
        }
    }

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
        ], "carried_elsewhere": [{"path": "earlier.go", "line": 5, "source": "limit()\n"}]});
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
            ("earlier.go", "limit()", After, true),
            ("earlier.go", "limit()", Before, false),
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
            ("earlier.go", true),
            ("read.go", true),
            ("left_out.go", false),
            ("other.go", false),
        ] {
            assert_eq!(shown.has_file(path), expected, "{path}");
        }
    }
}
