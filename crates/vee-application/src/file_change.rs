//! What a change does to each file a reviewer sees (#212).
//!
//! `changed_line_ranges` names lines of a file's new version. A file that only
//! loses lines has none, so its empty list looked like that of a file the
//! change does not touch. Every file in a request therefore says in words what
//! happens to it, and names the lines it loses.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use vee_core::ChangeSet;

/// How a reviewer reads `change` and `removed_line_ranges`.
pub(crate) const FILE_CHANGE_INSTRUCTIONS: &str = "Every file in `context_files` has `change`, what the change does to it: `added`, `changed`, `only_deletions` (the change removes lines and adds none), `deleted`, `renamed` (from `renamed_from`, with the same content), `content_unchanged` (only the file's mode changes) or `not_changed` (the change does not touch the file; it is there as context). `removed_line_ranges` names the lines the change removes, numbered in the version before the change; they are gone afterwards. An empty `changed_line_ranges` alone does not mean that a file is unchanged.";

/// What the change does to one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileChange {
    kind: &'static str,
    renamed_from: Option<String>,
    removed_line_ranges: Option<Vec<(u64, u64)>>,
}

impl FileChange {
    /// Judge a changed file by its bytes before and after the change.
    /// `deleted_files` maps the content of files the change deletes to their
    /// paths, for telling a renamed file from a new one.
    pub(crate) fn of(
        base: Option<&[u8]>,
        head: Option<&[u8]>,
        deleted_files: &BTreeMap<String, Vec<String>>,
        max_diff_bytes: usize,
    ) -> Result<Self, String> {
        let plain = |kind| Self {
            kind,
            renamed_from: None,
            removed_line_ranges: None,
        };
        Ok(match (base, head) {
            (None, None) => plain("changed"),
            (Some(_), None) => plain("deleted"),
            (None, Some(head)) => {
                let source = deleted_files
                    .get(&vee_core::digest(head))
                    .filter(|_| !head.is_empty());
                match source.map(Vec::as_slice) {
                    // Only one deleted file with this content: no guessing.
                    Some([path]) => Self {
                        renamed_from: Some(path.clone()),
                        ..plain("renamed")
                    },
                    _ => plain("added"),
                }
            }
            (Some(base), Some(head)) if base == head => plain("content_unchanged"),
            (base, head) => match crate::source::changed_lines(base, head, max_diff_bytes)? {
                None => plain("changed"),
                Some(lines) => Self {
                    removed_line_ranges: Some(crate::source::line_ranges(&lines.removed)),
                    ..plain(if lines.added.is_empty() && !lines.removed.is_empty() {
                        "only_deletions"
                    } else {
                        "changed"
                    })
                },
            },
        })
    }
}

/// The content of every file the change deletes, by digest.
pub(crate) fn deleted_files(
    root: &Path,
    change_set: &ChangeSet,
) -> Result<BTreeMap<String, Vec<String>>, String> {
    let mut by_content = BTreeMap::<String, Vec<String>>::new();
    for file in change_set
        .files
        .iter()
        .filter(|file| file.status == "deleted")
    {
        if let Some(bytes) =
            vee_git::read_snapshot_base_file(root, change_set, Path::new(&file.path))?
        {
            by_content
                .entry(vee_core::digest(&bytes))
                .or_default()
                .push(file.path.clone());
        }
    }
    Ok(by_content)
}

/// For every file the change moves with its content: the strictest folder mode
/// of the places it may have come from.
pub(crate) fn moved_modes(
    root: &Path,
    change_set: &ChangeSet,
    modes: &[vee_core::PathMode],
) -> Result<BTreeMap<String, vee_core::Mode>, String> {
    if modes.is_empty() {
        return Ok(BTreeMap::new());
    }
    // One mode for each content, however many files had it.
    let came_from: BTreeMap<String, vee_core::Mode> = deleted_files(root, change_set)?
        .into_iter()
        .filter_map(|(content, paths)| {
            let strictest = paths
                .iter()
                .filter_map(|path| vee_core::strictest_folder(modes, path))
                .max()?;
            Some((content, strictest))
        })
        .collect();
    let mut moved = BTreeMap::new();
    for file in &change_set.files {
        if file.status == "deleted" {
            continue;
        }
        let Some(mode) = came_from.get(&file.content_digest) else {
            continue;
        };
        // Only a new path can be where a file went.
        if vee_git::read_snapshot_base_file(root, change_set, Path::new(&file.path))?.is_none() {
            moved.insert(file.path.clone(), *mode);
        }
    }
    Ok(moved)
}

/// Write into every file of a request what the change does to it. A file that
/// is there as context, not as part of the change, says so too.
pub(crate) fn describe(
    context_files: &mut [serde_json::Value],
    changes: &BTreeMap<String, FileChange>,
    change_set: &ChangeSet,
) {
    let changed_paths: BTreeSet<&str> = change_set
        .files
        .iter()
        .map(|file| file.path.as_str())
        .collect();
    for file in context_files {
        let Some(path) = file.get("path").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let change = changes.get(path).cloned();
        let kind = match &change {
            Some(change) => change.kind,
            None if changed_paths.contains(path) => "changed",
            None => "not_changed",
        };
        file["change"] = kind.into();
        let Some(change) = change else { continue };
        if let Some(from) = change.renamed_from {
            file["renamed_from"] = from.into();
        }
        if let Some(ranges) = change.removed_line_ranges {
            file["removed_line_ranges"] = serde_json::json!(ranges);
        }
    }
}
