//! Snapshot source access: reading files at a snapshot, code anchors, and changed-line diffs.

use super::*;

/// Read a bounded regular file confined to the repository root.
pub fn read_repository_file(root: &Path, relative: &Path) -> Result<Vec<u8>, String> {
    if relative.is_absolute()
        || relative.components().any(|component| {
            matches!(
                component,
                std::path::Component::ParentDir
                    | std::path::Component::RootDir
                    | std::path::Component::Prefix(_)
            )
        })
    {
        return Err(format!(
            "path escapes repository root: {}",
            relative.display()
        ));
    }
    let canonical_root = vee_core::paths::canonicalize(root).map_err(|error| error.to_string())?;
    let path = root.join(relative);
    let canonical_path = vee_core::paths::canonicalize(&path).map_err(|error| error.to_string())?;
    if !canonical_path.starts_with(canonical_root) {
        return Err(format!(
            "path escapes repository root through a symlink: {}",
            relative.display()
        ));
    }
    std::fs::read(canonical_path).map_err(|error| error.to_string())
}

pub(crate) fn snapshot_code_anchor(
    root: &Path,
    change_set: &ChangeSet,
    finding: &vee_core::Finding,
) -> Result<Option<String>, String> {
    let (Some(path), Some(line)) = (finding.path.as_deref(), finding.line) else {
        return Ok(None);
    };
    let Some(bytes) = vee_git::read_snapshot_file(root, change_set, Path::new(path))? else {
        return Ok(None);
    };
    let Ok(source) = std::str::from_utf8(&bytes) else {
        return Ok(None);
    };
    let Some(source_line) = source.lines().nth(line.saturating_sub(1) as usize) else {
        return Ok(None);
    };
    let normalized = source_line.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.is_empty() {
        Ok(None)
    } else {
        Ok(Some(normalized))
    }
}

/// Build a bounded unified diff for a text file whose complete baseline and current
/// contents would exceed a reviewer's context budget.
pub fn bounded_text_diff(
    baseline: Option<&[u8]>,
    current: Option<&[u8]>,
    max_output_bytes: usize,
) -> Result<Option<String>, String> {
    text_diff(baseline, current, max_output_bytes, 40)
}

/// A unified diff with `context` lines around each change, starting at the
/// first hunk header; `None` when the output exceeds `max_output_bytes` or the
/// files are not textual.
pub fn text_diff(
    baseline: Option<&[u8]>,
    current: Option<&[u8]>,
    max_output_bytes: usize,
    context: usize,
) -> Result<Option<String>, String> {
    use std::io::{Read, Write};
    use std::process::{Command, Stdio};

    let mut old_file = tempfile::NamedTempFile::new()
        .map_err(|error| format!("creating temporary diff baseline: {error}"))?;
    let mut new_file = tempfile::NamedTempFile::new()
        .map_err(|error| format!("creating temporary diff source: {error}"))?;
    if let Some(bytes) = baseline {
        old_file
            .write_all(bytes)
            .map_err(|error| format!("writing temporary diff baseline: {error}"))?;
    }
    if let Some(bytes) = current {
        new_file
            .write_all(bytes)
            .map_err(|error| format!("writing temporary diff source: {error}"))?;
    }

    let mut child = Command::new("git")
        .args([
            "diff",
            "--no-index",
            "--no-ext-diff",
            "--no-color",
            &format!("--unified={context}"),
            "--",
        ])
        .arg(old_file.path())
        .arg(new_file.path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("starting bounded text diff: {error}"))?;
    let mut output = Vec::new();
    child
        .stdout
        .take()
        .ok_or_else(|| "bounded text diff stdout was unavailable".to_string())?
        .take(max_output_bytes.saturating_add(1) as u64)
        .read_to_end(&mut output)
        .map_err(|error| format!("reading bounded text diff: {error}"))?;
    if output.len() > max_output_bytes {
        let _ = child.kill();
        let _ = child.wait();
        return Ok(None);
    }
    let status = child
        .wait()
        .map_err(|error| format!("waiting for bounded text diff: {error}"))?;
    if !status.success() && status.code() != Some(1) {
        return Err(format!(
            "bounded text diff exited with {}",
            status
                .code()
                .map_or("signal".into(), |code| code.to_string())
        ));
    }
    let diff = String::from_utf8(output)
        .map_err(|error| format!("bounded text diff was not UTF-8: {error}"))?;
    if diff.is_empty() {
        return Ok(Some("No textual line changes were present.".into()));
    }
    if !diff.lines().any(|line| line.starts_with("@@ ")) {
        return Ok(None);
    }
    let hunks = diff
        .lines()
        .skip_while(|line| !line.starts_with("@@ "))
        .collect::<Vec<_>>()
        .join("\n");
    Ok(Some(hunks))
}

/// The one-based lines a change touches in a text file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChangedLines {
    /// Lines the change adds or rewrites, numbered in the new version.
    pub added: std::collections::BTreeSet<u64>,
    /// Lines the change removes or rewrites, numbered in the old version.
    pub removed: std::collections::BTreeSet<u64>,
}

/// Return one-based line numbers added by a bounded unified diff. `None` means
/// the diff was not textual or exceeded the caller's output bound.
pub fn changed_line_numbers(
    baseline: Option<&[u8]>,
    current: Option<&[u8]>,
    max_output_bytes: usize,
) -> Result<Option<std::collections::BTreeSet<u64>>, String> {
    Ok(changed_lines(baseline, current, max_output_bytes)?.map(|lines| lines.added))
}

/// Return the lines a bounded unified diff adds and removes. `None` means the
/// diff was not textual or exceeded the caller's output bound.
pub fn changed_lines(
    baseline: Option<&[u8]>,
    current: Option<&[u8]>,
    max_output_bytes: usize,
) -> Result<Option<ChangedLines>, String> {
    fn start_of(header: &str, side: char) -> Result<u64, String> {
        let range = header
            .split_whitespace()
            .find_map(|range| range.strip_prefix(side))
            .ok_or("unified diff hunk is missing a range")?;
        range
            .split_once(',')
            .map_or(range, |(start, _)| start)
            .parse::<u64>()
            .map_err(|_| "invalid unified diff line number".into())
    }

    let Some(diff) = bounded_text_diff(baseline, current, max_output_bytes)? else {
        return Ok(None);
    };
    let mut lines = ChangedLines::default();
    if diff == "No textual line changes were present." {
        return Ok(Some(lines));
    }
    // The next line of the old and of the new version, once inside a hunk.
    let mut position = None;
    for row in diff.lines() {
        if row.starts_with("@@ ") {
            let header = row
                .strip_prefix("@@ ")
                .and_then(|value| value.split_once(" @@"))
                .map(|(ranges, _)| ranges)
                .ok_or("malformed unified diff hunk header")?;
            position = Some((start_of(header, '-')?, start_of(header, '+')?));
            continue;
        }
        let Some((old_line, new_line)) = position.as_mut() else {
            continue;
        };
        match row.as_bytes().first().copied() {
            Some(b'+') => {
                lines.added.insert(*new_line);
                *new_line += 1;
            }
            Some(b'-') => {
                lines.removed.insert(*old_line);
                *old_line += 1;
            }
            Some(b' ') => {
                *old_line += 1;
                *new_line += 1;
            }
            Some(b'\\') => {}
            _ => return Err("malformed unified diff hunk row".into()),
        }
    }
    Ok(Some(lines))
}

/// Return compact inclusive changed-line ranges for the captured current file.
/// `None` means the bounded text diff was unavailable or exceeded its limit.
pub fn changed_line_ranges(
    baseline: Option<&[u8]>,
    current: Option<&[u8]>,
    max_output_bytes: usize,
) -> Result<Option<Vec<(u64, u64)>>, String> {
    Ok(changed_line_numbers(baseline, current, max_output_bytes)?.map(|lines| line_ranges(&lines)))
}

/// Compact inclusive ranges of line numbers.
pub(crate) fn line_ranges(lines: &std::collections::BTreeSet<u64>) -> Vec<(u64, u64)> {
    let mut ranges = Vec::<(u64, u64)>::new();
    for &line in lines {
        match ranges.last_mut() {
            Some((_, end)) if end.saturating_add(1) == line => *end = line,
            _ => ranges.push((line, line)),
        }
    }
    ranges
}

#[cfg(test)]
mod changed_line_range_tests {
    use super::changed_line_ranges;

    #[test]
    fn changed_line_ranges_compress_contiguous_added_and_replaced_lines() {
        let baseline = b"one\ntwo\nthree\nfour\n";
        let current = b"one\nTWO\nTHREE\nfour\nfive\n";
        let ranges = changed_line_ranges(Some(baseline), Some(current), 4096).unwrap();
        assert_eq!(ranges, Some(vec![(2, 3), (5, 5)]));
    }

    #[test]
    fn changed_line_ranges_marks_new_files_and_empty_changes() {
        assert_eq!(
            changed_line_ranges(None, Some(b"one\ntwo\n"), 4096).unwrap(),
            Some(vec![(1, 2)])
        );
        assert_eq!(
            changed_line_ranges(Some(b"same\n"), Some(b"same\n"), 4096).unwrap(),
            Some(vec![])
        );
    }
}

#[cfg(test)]
#[path = "tests/source.rs"]
mod tests;

/// One hunk of a unified diff, as the reviewer saw the change.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiffHunk {
    pub path: String,
    /// The `@@ -a,b +c,d @@` header.
    pub header: String,
    pub lines: Vec<DiffLine>,
    /// True when the hunk had more lines than are returned.
    pub truncated: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiffLine {
    /// `context`, `added`, or `removed`.
    pub kind: String,
    /// Line in the reviewed snapshot; absent for a removed line.
    pub line: Option<u32>,
    /// Line in the base; absent for an added line.
    pub base_line: Option<u32>,
    pub text: String,
}

/// Lines a hunk returns at most.
const MAX_HUNK_LINES: usize = 80;

/// The hunk of `diff` whose snapshot side covers `line`, from a unified diff
/// such as [`text_diff`] returns. `None` when no hunk covers the line, which
/// means the flagged line is unchanged context outside every hunk.
pub fn hunk_at_line(path: &str, diff: &str, line: u32) -> Option<DiffHunk> {
    fn range(spec: &str) -> Option<(u32, u32)> {
        let (start, count) = spec.split_once(',').unwrap_or((spec, "1"));
        Some((start.parse().ok()?, count.parse().ok()?))
    }
    let mut lines = diff.lines().peekable();
    while let Some(header) = lines.next() {
        let Some(rest) = header.strip_prefix("@@ -") else {
            continue;
        };
        let mut parts = rest.split(' ');
        let (base_start, _) = range(parts.next()?)?;
        let (start, count) = range(parts.next()?.strip_prefix('+')?)?;
        let covers = line >= start && line < start + count.max(1);
        let mut hunk = DiffHunk {
            path: path.to_owned(),
            header: header.to_owned(),
            lines: Vec::new(),
            truncated: false,
        };
        let (mut current, mut base) = (start, base_start);
        while let Some(body) = lines.next_if(|next| !next.starts_with("@@ ")) {
            if !covers {
                continue;
            }
            let (kind, text, line, base_line) = match body.chars().next() {
                Some('+') => ("added", &body[1..], Some(current), None),
                Some('-') => ("removed", &body[1..], None, Some(base)),
                Some(' ') => ("context", &body[1..], Some(current), Some(base)),
                // "\ No newline at end of file" and similar markers.
                _ => continue,
            };
            if kind != "removed" {
                current += 1;
            }
            if kind != "added" {
                base += 1;
            }
            if hunk.lines.len() == MAX_HUNK_LINES {
                hunk.truncated = true;
                continue;
            }
            hunk.lines.push(DiffLine {
                kind: kind.into(),
                line,
                base_line,
                text: text.to_owned(),
            });
        }
        if covers {
            return Some(hunk);
        }
    }
    None
}
