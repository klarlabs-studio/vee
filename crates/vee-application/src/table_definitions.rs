//! The table definitions behind a changed query (#174).
//!
//! A defect in SQL can depend on what the changed lines do not show: a
//! foreign key that takes a lock, a unique index, a column's type. When the
//! changed lines of a file name tables in SQL, the `CREATE TABLE` and
//! `ALTER TABLE` statements for them in the snapshot's `.sql` files (schema
//! or migrations) are sent as excerpts, bounded in bytes, together with the
//! `CREATE TABLE` of tables whose foreign keys reference them. A change that
//! names no table, or names none that is defined, adds nothing.

use std::collections::{BTreeMap, BTreeSet};

/// The most bytes of definitions one review sends, about 2,700 tokens.
pub(crate) const MAX_DEFINITION_BYTES: usize = 8_192;
/// The most `.sql` files read to look for definitions.
const MAX_SCHEMA_FILES: usize = 200;
/// The most lines one statement may span; a longer one is left out.
const MAX_STATEMENT_LINES: usize = 120;
/// How far above a line starting with a table keyword the start of its
/// statement may be, and how far below a name built at runtime may be given.
const STATEMENT_REACH: usize = 15;

/// Words after which a table name follows.
const TABLE_KEYWORDS: [&str; 5] = ["from", "join", "into", "update", "table"];
/// Placeholders a query uses for a table name built at runtime.
const PLACEHOLDERS: [&str; 6] = ["%s", "%v", "%q", "{}", "{0}", "{table}"];
/// Path words that name an SQL dialect.
const DIALECTS: [&str; 10] = [
    "postgres",
    "postgresql",
    "pg",
    "mysql",
    "mariadb",
    "sqlite",
    "sqlite3",
    "mssql",
    "sqlserver",
    "oracle",
];

/// One definition statement of a table, as sent.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct TableDefinition {
    pub path: String,
    pub table: String,
    pub start_line: usize,
    pub end_line: usize,
    pub text: String,
    /// For the definition of a table that is not named itself: the named
    /// table its foreign key references.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub references: Option<String>,
}

/// The lowercase words of a line, split at anything but letters, digits,
/// `_`, `.`, quotes and the placeholder characters.
fn words(line: &str) -> Vec<String> {
    line.to_lowercase()
        .split(|c: char| {
            !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '"' | '`' | '%' | '{' | '}'))
        })
        .map(|word| word.trim_matches(|c| c == '"' || c == '`'))
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Whether a line starts or holds an SQL statement.
fn is_statement_start(words: &[String]) -> bool {
    words
        .iter()
        .any(|word| word == "select" || word == "update")
        || words.windows(2).any(|pair| {
            matches!(
                (pair[0].as_str(), pair[1].as_str()),
                ("insert", "into") | ("delete", "from") | ("create", "table") | ("alter", "table")
            )
        })
}

/// Python's `from x import y`, which is no SQL.
fn is_python_import(line: &str) -> bool {
    let trimmed = line.trim_start().to_lowercase();
    trimmed.starts_with("from ") && trimmed.contains(" import ")
}

/// Whether line `index` of `lines`, which starts with a table keyword,
/// continues a statement begun at most `STATEMENT_REACH` lines above, with
/// no blank line and no `;` in between.
fn continues_statement(lines: &[&str], index: usize) -> bool {
    for above in (index.saturating_sub(STATEMENT_REACH)..index).rev() {
        let line = lines[above];
        if line.trim().is_empty() {
            return false;
        }
        if is_statement_start(&words(line)) && !line.trim_end().ends_with(';') {
            return true;
        }
        if line.contains(';') {
            return false;
        }
    }
    false
}

/// The tables named in SQL on the given 1-based inclusive `ranges` of
/// `text`, lowercased and without schema or quotes. A line counts when it
/// starts or holds a statement, or starts with a table keyword and continues
/// a statement begun just above it. Where a statement gives a table as a
/// placeholder (`FROM %s`), the quoted identifiers on its line and up to
/// `STATEMENT_REACH` lines below are taken as candidates; only defined
/// tables are ever sent.
pub(crate) fn named_tables(text: &str, ranges: &[(u64, u64)]) -> BTreeSet<String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut tables = BTreeSet::new();
    for (index, line) in lines.iter().enumerate() {
        let number = index as u64 + 1;
        if !ranges
            .iter()
            .any(|(start, end)| (*start..=*end).contains(&number))
            || is_python_import(line)
        {
            continue;
        }
        let words = words(line);
        let starts_with_keyword = words.first().is_some_and(|first| {
            TABLE_KEYWORDS.contains(&first.as_str()) || first == "inner" || first == "left"
        });
        if !is_statement_start(&words)
            && !(starts_with_keyword && continues_statement(&lines, index))
        {
            continue;
        }
        let mut placeholder = false;
        for pair in words.windows(2) {
            if !TABLE_KEYWORDS.contains(&pair[0].as_str()) {
                continue;
            }
            if PLACEHOLDERS
                .iter()
                .any(|mark| pair[1].trim_matches('`') == *mark)
            {
                placeholder = true;
            } else if let Some(table) = table_name(&pair[1]) {
                tables.insert(table);
            }
        }
        if placeholder {
            for below in &lines[index..lines.len().min(index + STATEMENT_REACH + 1)] {
                tables.extend(quoted_identifiers(below));
            }
        }
    }
    tables
}

/// The identifiers in double quotes on a line.
fn quoted_identifiers(line: &str) -> Vec<String> {
    line.split('"')
        .skip(1)
        .step_by(2)
        .filter_map(|quoted| table_name(&quoted.to_lowercase()))
        .collect()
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

/// Every `CREATE TABLE` and `ALTER TABLE` statement of a schema file, with
/// the table it defines. A statement runs from its first line to the first
/// line ending with `;`; one longer than `MAX_STATEMENT_LINES` is left out.
fn statements(path: &str, text: &str) -> Vec<TableDefinition> {
    let lines: Vec<&str> = text.lines().collect();
    let mut found = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let Some(table) = defined_table(lines[index]) else {
            index += 1;
            continue;
        };
        let end = (index..lines.len())
            .take(MAX_STATEMENT_LINES)
            .find(|at| lines[*at].trim_end().ends_with(';'));
        match end {
            Some(end) => {
                found.push(TableDefinition {
                    path: path.to_owned(),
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
    found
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

fn is_create(definition: &TableDefinition) -> bool {
    definition
        .text
        .trim_start()
        .to_lowercase()
        .starts_with("create")
}

/// The named table a `CREATE TABLE` statement's foreign key references, if
/// any of `tables`.
fn referenced(definition: &TableDefinition, tables: &BTreeSet<String>) -> Option<String> {
    let lower = definition.text.to_lowercase();
    lower.split("references").skip(1).find_map(|rest| {
        rest.split(|c: char| c.is_whitespace() || c == '(')
            .find(|word| !word.is_empty())
            .and_then(table_name)
            .filter(|table| tables.contains(table) && *table != definition.table)
    })
}

/// The dialect words of a path.
fn dialects(path: &str) -> BTreeSet<&'static str> {
    let lower = path.to_lowercase();
    lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter_map(|part| DIALECTS.iter().find(|dialect| **dialect == part).copied())
        .collect()
}

fn directory(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(directory, _)| directory)
}

/// How near a schema file is to a changed file: 0 in the same directory,
/// 1 for the same SQL dialect in its path, 2 for none, 3 for another one.
fn nearness(changed: &str, schema: &str) -> u8 {
    if directory(changed) == directory(schema) {
        return 0;
    }
    let (wanted, found) = (dialects(changed), dialects(schema));
    if found.is_empty() {
        2
    } else if !wanted.is_disjoint(&found) {
        1
    } else if wanted.is_empty() {
        2
    } else {
        3
    }
}

/// The definitions for `tables` as seen from `changed`, in the order they
/// are sent: each named table's `CREATE TABLE`, then the `CREATE TABLE` of
/// tables whose foreign keys reference one, then the named tables'
/// `ALTER TABLE`. Each table is taken only from the nearest schema files
/// that define it.
pub(crate) fn definitions_for(
    changed: &str,
    schema_files: &[(String, String)],
    tables: &BTreeSet<String>,
) -> Vec<TableDefinition> {
    let mut all: Vec<(u8, TableDefinition)> = schema_files
        .iter()
        .flat_map(|(path, text)| {
            let near = nearness(changed, path);
            statements(path, text)
                .into_iter()
                .map(move |statement| (near, statement))
        })
        .collect();
    all.sort_by(|(a, x), (b, y)| (a, &x.path, x.start_line).cmp(&(b, &y.path, y.start_line)));
    let mut nearest: BTreeMap<String, u8> = BTreeMap::new();
    for (near, statement) in &all {
        nearest.entry(statement.table.clone()).or_insert(*near);
    }
    let from_nearest =
        |near: &u8, statement: &TableDefinition| nearest.get(&statement.table) == Some(near);
    let named_creates = all
        .iter()
        .filter(|(near, statement)| {
            tables.contains(&statement.table)
                && is_create(statement)
                && from_nearest(near, statement)
        })
        .map(|(_, statement)| statement.clone());
    let referencing = all.iter().filter_map(|(near, statement)| {
        (!tables.contains(&statement.table)
            && is_create(statement)
            && from_nearest(near, statement))
        .then(|| referenced(statement, tables))
        .flatten()
        .map(|table| TableDefinition {
            references: Some(table),
            ..statement.clone()
        })
    });
    let named_alters = all
        .iter()
        .filter(|(near, statement)| {
            tables.contains(&statement.table)
                && !is_create(statement)
                && from_nearest(near, statement)
        })
        .map(|(_, statement)| statement.clone());
    named_creates
        .chain(referencing)
        .chain(named_alters)
        .collect()
}

/// Definitions to send for each changed path, within `MAX_DEFINITION_BYTES`
/// for the whole review. Each changed path first gets an equal share, filled
/// in sending order, so one file's long definitions cannot crowd out
/// another's; what is left then goes to the rest in path order. A
/// statement two changed paths share is counted once. Paths with none are
/// absent.
pub(crate) fn per_changed_path(
    named: &BTreeMap<String, BTreeSet<String>>,
    schema_files: &[(String, String)],
) -> BTreeMap<String, Vec<TableDefinition>> {
    let candidates: Vec<(&String, Vec<TableDefinition>)> = named
        .iter()
        .map(|(path, tables)| (path, definitions_for(path, schema_files, tables)))
        .filter(|(_, definitions)| !definitions.is_empty())
        .collect();
    if candidates.is_empty() {
        return BTreeMap::new();
    }
    let share = MAX_DEFINITION_BYTES / candidates.len();
    let mut sent = 0usize;
    let mut counted: BTreeSet<(String, usize)> = BTreeSet::new();
    let mut taken: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); candidates.len()];
    let mut take = |index: usize,
                    position: usize,
                    definition: &TableDefinition,
                    limit: usize,
                    own: &mut usize| {
        let key = (definition.path.clone(), definition.start_line);
        if counted.contains(&key) {
            taken[index].insert(position);
            return;
        }
        if *own + definition.text.len() > limit
            || sent + definition.text.len() > MAX_DEFINITION_BYTES
        {
            return;
        }
        *own += definition.text.len();
        sent += definition.text.len();
        counted.insert(key);
        taken[index].insert(position);
    };
    for (index, (_, definitions)) in candidates.iter().enumerate() {
        let mut own = 0usize;
        for (position, definition) in definitions.iter().enumerate() {
            take(index, position, definition, share, &mut own);
        }
    }
    for (index, (_, definitions)) in candidates.iter().enumerate() {
        let mut own = 0usize;
        for (position, definition) in definitions.iter().enumerate() {
            take(index, position, definition, usize::MAX, &mut own);
        }
    }
    candidates
        .into_iter()
        .zip(taken)
        .filter(|(_, positions)| !positions.is_empty())
        .map(|((path, definitions), positions)| {
            let chosen = definitions
                .into_iter()
                .enumerate()
                .filter(|(position, _)| positions.contains(position))
                .map(|(_, definition)| definition)
                .collect();
            (path.clone(), chosen)
        })
        .collect()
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
