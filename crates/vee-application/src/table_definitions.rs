//! The table definitions behind a changed query (#174).
//!
//! A defect in SQL can depend on what the changed lines do not show: a
//! foreign key that takes a lock, a unique index, a column's type. When the
//! changed lines of a file name tables in SQL, the `CREATE TABLE` and
//! `ALTER TABLE` statements for them in the snapshot's `.sql` files (schema
//! or migrations) are sent as excerpts, bounded in bytes. A change that names
//! no table, or names none that is defined, adds nothing.

use std::collections::{BTreeMap, BTreeSet};

/// The most bytes of definitions one review sends, about 2,000 tokens.
pub(crate) const MAX_DEFINITION_BYTES: usize = 8_192;
/// The most `.sql` files read to look for definitions.
const MAX_SCHEMA_FILES: usize = 200;
/// The most lines one statement may span; a longer one is left out.
const MAX_STATEMENT_LINES: usize = 120;

/// Words a line must contain to be read as SQL.
const STATEMENT_MARKERS: [&str; 7] = [
    "select ",
    "insert into",
    "update ",
    "delete from",
    " join ",
    "create table",
    "alter table",
];
/// Words after which a table name follows.
const TABLE_KEYWORDS: [&str; 5] = ["from", "join", "into", "update", "table"];

/// One definition statement of a table, as sent.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct TableDefinition {
    pub path: String,
    pub table: String,
    pub start_line: usize,
    pub end_line: usize,
    pub text: String,
    pub references: Option<String>,
}

/// The tables named in SQL on the given 1-based inclusive `lines` of `text`,
/// lowercased and without schema or quotes.
pub(crate) fn named_tables(text: &str, lines: &[(u64, u64)]) -> BTreeSet<String> {
    let mut tables = BTreeSet::new();
    for (number, line) in (1u64..).zip(text.lines()) {
        if !lines
            .iter()
            .any(|(start, end)| (*start..=*end).contains(&number))
        {
            continue;
        }
        let lower = line.to_lowercase();
        if !STATEMENT_MARKERS
            .iter()
            .any(|marker| lower.contains(marker))
        {
            continue;
        }
        let words: Vec<&str> = lower
            .split(|c: char| c.is_whitespace() || c == '(' || c == ',' || c == ';')
            .filter(|word| !word.is_empty())
            .collect();
        for pair in words.windows(2) {
            if TABLE_KEYWORDS.contains(&pair[0]) {
                if let Some(table) = table_name(pair[1]) {
                    tables.insert(table);
                }
            }
        }
    }
    tables
}

/// A table name from one word: the last part of a qualified name, without
/// quotes; `None` for a word that cannot be one.
fn table_name(word: &str) -> Option<String> {
    let last = word.rsplit('.').next()?;
    let name = last.trim_matches(|c| matches!(c, '"' | '`' | '[' | ']'));
    let valid = name
        .chars()
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    (valid && !matches!(name, "if" | "only" | "exists" | "select" | "set")).then(|| name.to_owned())
}

/// The `CREATE TABLE` and `ALTER TABLE` statements for `tables` in the
/// `.sql` files `schema_files` (path and text), in path and line order. A
/// statement runs from its first line to the first line ending with `;`.
pub(crate) fn definitions(
    schema_files: &[(String, String)],
    tables: &BTreeSet<String>,
) -> Vec<TableDefinition> {
    let mut found = Vec::new();
    for (path, text) in schema_files {
        let lines: Vec<&str> = text.lines().collect();
        let mut index = 0;
        while index < lines.len() {
            let Some(table) = defined_table(lines[index]).filter(|table| tables.contains(table))
            else {
                index += 1;
                continue;
            };
            let end = (index..lines.len())
                .take(MAX_STATEMENT_LINES)
                .find(|at| lines[*at].trim_end().ends_with(';'));
            match end {
                Some(end) => {
                    found.push(TableDefinition {
                        path: path.clone(),
                        table,
                        start_line: index + 1,
                        end_line: end + 1,
                        text: lines[index..=end].join("\n"),
                        references: None,
                    });
                    index = end + 1;
                }
                None => index += 1,
            }
        }
    }
    found
}

/// Red first (#174 review): a) as it was, under the new name.
pub(crate) fn definitions_for(
    _changed: &str,
    schema_files: &[(String, String)],
    tables: &BTreeSet<String>,
) -> Vec<TableDefinition> {
    definitions(schema_files, tables)
}

/// The table a `CREATE TABLE` or `ALTER TABLE` line defines.
fn defined_table(line: &str) -> Option<String> {
    let lower = line.trim_start().to_lowercase();
    let rest = lower
        .strip_prefix("create table")
        .or_else(|| lower.strip_prefix("create unlogged table"))
        .or_else(|| lower.strip_prefix("alter table"))?;
    rest.split(|c: char| c.is_whitespace() || c == '(')
        .filter(|word| !word.is_empty())
        .find(|word| !matches!(*word, "if" | "not" | "exists" | "only"))
        .and_then(table_name)
}

/// Definitions to send for each changed path, within `MAX_DEFINITION_BYTES`
/// for the whole review, taken in changed-path order. Paths with none are
/// absent.
pub(crate) fn per_changed_path(
    named: &BTreeMap<String, BTreeSet<String>>,
    schema_files: &[(String, String)],
) -> BTreeMap<String, Vec<TableDefinition>> {
    let mut sent = 0usize;
    let mut chosen: BTreeSet<(String, usize)> = BTreeSet::new();
    let mut result = BTreeMap::new();
    for (path, tables) in named {
        let mut excerpts = Vec::new();
        for definition in definitions(schema_files, tables) {
            let key = (definition.path.clone(), definition.start_line);
            if chosen.contains(&key) {
                excerpts.push(definition);
                continue;
            }
            if sent + definition.text.len() > MAX_DEFINITION_BYTES {
                continue;
            }
            sent += definition.text.len();
            chosen.insert(key);
            excerpts.push(definition);
        }
        if !excerpts.is_empty() {
            result.insert(path.clone(), excerpts);
        }
    }
    result
}

/// Whether `path` is a `.sql` file to read for definitions.
pub(crate) fn is_schema_file(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".sql")
}

/// The most `.sql` files read.
pub(crate) fn schema_file_limit() -> usize {
    MAX_SCHEMA_FILES
}

#[cfg(test)]
#[path = "tests/table_definitions.rs"]
mod tests;
