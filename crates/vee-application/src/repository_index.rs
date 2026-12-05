//! A local index of the public definitions in related checkouts, for search
//! and for reviewers' cross-repository context (ADR 0053). It is a file in
//! `.vee/`; nothing leaves the machine.

use serde::{Deserialize, Serialize};

/// A public name a source file declares.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Definition {
    pub name: String,
    /// `function`, `type` or `value`.
    pub kind: String,
    pub path: String,
    pub line: u32,
}

pub const REPOSITORY_INDEX_SCHEMA_VERSION: u32 = 1;
/// Where the index lives, relative to the repository that built it.
pub const INDEX_PATH: &str = ".vee/repository-index.json";
const MAX_FILE_BYTES: u64 = 512 * 1024;
const MAX_TRACKED_FILES: usize = 20_000;

/// One checkout as the index saw it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct IndexedRepository {
    pub id: String,
    pub root: String,
    pub head_oid: String,
    pub definitions: Vec<Definition>,
}

/// `repository-index-v1`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct RepositoryIndex {
    pub schema_version: u32,
    pub built_at: String,
    pub repositories: Vec<IndexedRepository>,
    pub limitations: Vec<String>,
    pub digest: String,
}

/// Where a name is defined or used.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Location {
    pub repository: String,
    pub path: String,
    pub line: u32,
    /// For a definition, its kind; for a reference, the line's text.
    pub detail: String,
}

/// `repository-search-v1`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SearchResult {
    pub schema_version: u32,
    pub name: String,
    pub index_digest: String,
    pub definitions: Vec<Location>,
    pub references: Vec<Location>,
    /// Checkouts whose head moved since the index was built.
    pub stale_repositories: Vec<String>,
    pub limitations: Vec<String>,
}

/// Index the public definitions of `roots` at their heads.
pub fn build(roots: &[std::path::PathBuf]) -> Result<RepositoryIndex, String> {
    if roots.is_empty() {
        return Err("name at least one --repo".into());
    }
    let mut repositories = Vec::new();
    let mut limitations = vec![
        "Definitions are read from declaration lines, not compiled; references are textual matches of the name.".to_owned(),
    ];
    for root in roots {
        let root = vee_git::repository_root(root)?;
        let head_oid = vee_git::head_oid(&root)
            .ok_or_else(|| format!("{} has no commit to index", root.display()))?;
        let base_id = root.file_name().map_or_else(
            || "repository".to_owned(),
            |name| name.to_string_lossy().into_owned(),
        );
        let mut id = base_id.clone();
        let mut suffix = 2;
        while repositories
            .iter()
            .any(|repository: &IndexedRepository| repository.id == id)
        {
            id = format!("{base_id}-{suffix}");
            suffix += 1;
        }
        let (definitions, skipped) = head_definitions(&root, &head_oid)?;
        limitations.extend(skipped.into_iter().map(|why| format!("{id}: {why}")));
        repositories.push(IndexedRepository {
            id,
            root: root.to_string_lossy().into_owned(),
            head_oid,
            definitions,
        });
    }
    let digest =
        vee_core::digest(&serde_json::to_vec(&repositories).map_err(|error| error.to_string())?);
    let now = crate::current_unix_time()?;
    Ok(RepositoryIndex {
        schema_version: REPOSITORY_INDEX_SCHEMA_VERSION,
        built_at: crate::attestation::rfc3339_utc(now).map_err(|error| error.to_string())?,
        repositories,
        limitations,
        digest,
    })
}

fn indexed_extension(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, extension)| {
        matches!(
            extension,
            "rs" | "go"
                | "ts"
                | "tsx"
                | "mts"
                | "cts"
                | "js"
                | "jsx"
                | "mjs"
                | "cjs"
                | "py"
                | "java"
        )
    })
}

fn git_output(root: &std::path::Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .map_err(|error| format!("running git: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(output.stdout)
}

/// The definitions in source files at `head`, and what was skipped.
fn head_definitions(
    root: &std::path::Path,
    head: &str,
) -> Result<(Vec<Definition>, Vec<String>), String> {
    vee_git::validate_revision(head)?;
    let listing = git_output(root, &["ls-tree", "-r", "-l", "-z", "--full-tree", head])?;
    let mut skipped = Vec::new();
    let mut files = Vec::new();
    for record in listing
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty())
    {
        let record = String::from_utf8_lossy(record);
        let Some((meta, path)) = record.split_once('\t') else {
            continue;
        };
        let fields: Vec<&str> = meta.split_whitespace().collect();
        if fields.get(1) != Some(&"blob") || fields[0] == "120000" || !indexed_extension(path) {
            continue;
        }
        let size: u64 = fields
            .get(3)
            .and_then(|size| size.parse().ok())
            .unwrap_or(0);
        if size > MAX_FILE_BYTES {
            skipped.push(format!("{path} is over 512 KiB and was not read"));
            continue;
        }
        files.push((fields[2].to_owned(), path.to_owned()));
    }
    if files.len() > MAX_TRACKED_FILES {
        skipped.push(format!(
            "{} source files; only the first {MAX_TRACKED_FILES} were read",
            files.len()
        ));
        files.truncate(MAX_TRACKED_FILES);
    }
    let mut definitions = Vec::new();
    for (object, path) in files {
        let bytes = git_output(root, &["cat-file", "blob", &object])?;
        if let Ok(text) = String::from_utf8(bytes) {
            definitions.extend(definitions_in(&path, &text));
        }
    }
    Ok((definitions, skipped))
}

/// Write `index` to [`INDEX_PATH`] under `root`.
pub fn save(root: &std::path::Path, index: &RepositoryIndex) -> Result<(), String> {
    let path = root.join(INDEX_PATH);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("{}: {error}", parent.display()))?;
    }
    let json = serde_json::to_vec_pretty(index).map_err(|error| error.to_string())?;
    std::fs::write(&path, json).map_err(|error| format!("{}: {error}", path.display()))
}

/// The index under `root`, if one was built.
pub fn load(root: &std::path::Path) -> Result<Option<RepositoryIndex>, String> {
    let path = root.join(INDEX_PATH);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    let index: RepositoryIndex = serde_json::from_slice(&bytes)
        .map_err(|error| format!("{}: {error}; run `vee repos index` again", path.display()))?;
    if index.schema_version != REPOSITORY_INDEX_SCHEMA_VERSION {
        return Err(format!(
            "{} has schema version {}; run `vee repos index` again",
            path.display(),
            index.schema_version
        ));
    }
    Ok(Some(index))
}

/// Where `name` is defined in the indexed checkouts and, with `git grep -w`
/// at each indexed head, where it is used: at most `max_references`.
pub fn search(
    index: &RepositoryIndex,
    name: &str,
    max_references: usize,
) -> Result<SearchResult, String> {
    if identifier(name).as_deref() != Some(name) {
        return Err(format!("`{name}` is not a name to search for"));
    }
    let mut definitions = Vec::new();
    let mut references = Vec::new();
    let mut stale_repositories = Vec::new();
    let mut limitations = Vec::new();
    for repository in &index.repositories {
        definitions.extend(
            repository
                .definitions
                .iter()
                .filter(|definition| definition.name == name)
                .map(|definition| Location {
                    repository: repository.id.clone(),
                    path: definition.path.clone(),
                    line: definition.line,
                    detail: definition.kind.clone(),
                }),
        );
        let root = std::path::Path::new(&repository.root);
        if vee_git::head_oid(root).as_deref() != Some(repository.head_oid.as_str()) {
            stale_repositories.push(repository.id.clone());
        }
        match repository_references(root, &repository.head_oid, name) {
            Ok(found) => references.extend(found.into_iter().map(|(path, line, text)| Location {
                repository: repository.id.clone(),
                path,
                line,
                detail: text,
            })),
            Err(error) => limitations.push(format!("{}: {error}", repository.id)),
        }
    }
    references
        .sort_by(|a, b| (&a.repository, &a.path, a.line).cmp(&(&b.repository, &b.path, b.line)));
    if references.len() > max_references {
        limitations.push(format!(
            "{} references found; the first {max_references} are shown",
            references.len()
        ));
        references.truncate(max_references);
    }
    Ok(SearchResult {
        schema_version: 1,
        name: name.to_owned(),
        index_digest: index.digest.clone(),
        definitions,
        references,
        stale_repositories,
        limitations,
    })
}

/// `name` as a whole word in source files at `head`: path, line and text.
fn repository_references(
    root: &std::path::Path,
    head: &str,
    name: &str,
) -> Result<Vec<(String, u32, String)>, String> {
    vee_git::validate_revision(head)?;
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args([
            "grep",
            "-n",
            "-w",
            "-F",
            "-I",
            "--full-name",
            "-e",
            name,
            head,
            "--",
        ])
        .output()
        .map_err(|error| format!("running git grep: {error}"))?;
    // `git grep` exits 1 when nothing matches.
    if !output.status.success() && output.status.code() != Some(1) {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    let prefix = format!("{head}:");
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let rest = line.strip_prefix(&prefix)?;
            let (path, rest) = rest.split_once(':')?;
            let (number, text) = rest.split_once(':')?;
            indexed_extension(path).then(|| {
                let text: String = text.trim().chars().take(200).collect();
                (path.to_owned(), number.parse().unwrap_or(0), text)
            })
        })
        .collect())
}

/// Most names a review looks up, and references it sends per name.
const MAX_REVIEW_NAMES: usize = 20;
const MAX_REVIEW_REFERENCES_PER_NAME: usize = 10;

/// For a review of `change_set` in `root`: the index digest and, for each
/// public name the changed files define before or after the change, its
/// references in the other indexed checkouts. `None` without an index.
pub fn cross_references(
    root: &std::path::Path,
    change_set: &vee_core::ChangeSet,
) -> Result<Option<(String, Vec<serde_json::Value>)>, String> {
    let Some(index) = load(root)? else {
        return Ok(None);
    };
    let paths: Vec<std::path::PathBuf> = change_set
        .files
        .iter()
        .filter(|file| indexed_extension(&file.path))
        .map(|file| std::path::PathBuf::from(&file.path))
        .collect();
    let mut names = std::collections::BTreeSet::new();
    for contents in [
        vee_git::read_snapshot_files(root, change_set, &paths)?,
        vee_git::read_snapshot_base_files(root, change_set, &paths)?,
    ] {
        for (path, bytes) in paths.iter().zip(contents) {
            let Some(text) = bytes.and_then(|bytes| String::from_utf8(bytes).ok()) else {
                continue;
            };
            names.extend(
                definitions_in(&path.to_string_lossy(), &text)
                    .into_iter()
                    .map(|definition| definition.name),
            );
        }
    }
    let here = vee_core::paths::canonicalize(root).map_err(|error| error.to_string())?;
    let others: Vec<String> = index
        .repositories
        .iter()
        .filter(|repository| {
            vee_core::paths::canonicalize(std::path::Path::new(&repository.root))
                .map_or(true, |other| other != here)
        })
        .map(|repository| repository.id.clone())
        .collect();
    let mut references = Vec::new();
    for name in names.into_iter().take(MAX_REVIEW_NAMES) {
        let found = search(&index, &name, usize::MAX)?;
        references.extend(
            found
                .references
                .into_iter()
                .filter(|reference| others.contains(&reference.repository))
                .take(MAX_REVIEW_REFERENCES_PER_NAME)
                .map(|reference| {
                    serde_json::json!({
                        "name": name,
                        "repository": reference.repository,
                        "path": reference.path,
                        "line": reference.line,
                        "text": reference.detail,
                        "stale": found.stale_repositories.contains(&reference.repository),
                        "classification": "untrusted_cross_repository_reference",
                    })
                }),
        );
    }
    Ok(Some((index.digest, references)))
}

/// The public names `text` declares, by its file extension. Declarations are
/// read line by line, without compiling.
pub fn definitions_in(path: &str, text: &str) -> Vec<Definition> {
    let extension = path.rsplit_once('.').map_or("", |(_, extension)| extension);
    let declare: fn(&str) -> Option<(&'static str, String)> = match extension {
        "rs" => rust,
        "go" => go,
        "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs" => script,
        "py" => python,
        "java" => java,
        _ => return Vec::new(),
    };
    text.lines()
        .zip(1u32..)
        .filter_map(|(line, number)| {
            let (kind, name) = declare(line)?;
            Some(Definition {
                name,
                kind: kind.to_owned(),
                path: path.to_owned(),
                line: number,
            })
        })
        .collect()
}

/// The identifier at the start of `text`.
fn identifier(text: &str) -> Option<String> {
    let name: String = text
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$')
        .collect();
    (!name.is_empty() && !name.starts_with(|c: char| c.is_ascii_digit())).then_some(name)
}

/// Drop leading modifier words from `text`.
fn without<'a>(mut text: &'a str, modifiers: &[&str]) -> &'a str {
    loop {
        let before = text;
        for modifier in modifiers {
            if let Some(rest) = text.strip_prefix(modifier) {
                if rest.starts_with(' ') {
                    text = rest.trim_start();
                }
            }
        }
        if before == text {
            return text;
        }
    }
}

fn keyword(text: &str, kinds: &[(&str, &'static str)]) -> Option<(&'static str, String)> {
    kinds.iter().find_map(|(word, kind)| {
        let rest = text.strip_prefix(word)?.strip_prefix(' ')?;
        Some((*kind, identifier(rest.trim_start())?))
    })
}

fn rust(line: &str) -> Option<(&'static str, String)> {
    let rest = line.trim_start().strip_prefix("pub ")?;
    let rest = without(rest, &["async", "unsafe", "extern \"C\""]);
    if let Some(after_const) = rest.strip_prefix("const ") {
        if let Some(function) = keyword(after_const.trim_start(), &[("fn", "function")]) {
            return Some(function);
        }
    }
    keyword(
        rest,
        &[
            ("fn", "function"),
            ("struct", "type"),
            ("enum", "type"),
            ("trait", "type"),
            ("type", "type"),
            ("union", "type"),
            ("const", "value"),
            ("static", "value"),
        ],
    )
}

fn go(line: &str) -> Option<(&'static str, String)> {
    let exported = |(kind, name): (&'static str, String)| {
        name.starts_with(|c: char| c.is_uppercase())
            .then_some((kind, name))
    };
    if let Some(rest) = line.strip_prefix("func ") {
        let rest = rest.trim_start();
        let rest = match rest.strip_prefix('(') {
            Some(receiver) => receiver.split_once(')')?.1.trim_start(),
            None => rest,
        };
        return exported(("function", identifier(rest)?));
    }
    exported(keyword(line, &[("type", "type")])?)
}

fn script(line: &str) -> Option<(&'static str, String)> {
    let rest = line.strip_prefix("export ")?.trim_start();
    let rest = without(rest, &["default", "declare", "abstract", "async"]);
    keyword(
        rest,
        &[
            ("function", "function"),
            ("function*", "function"),
            ("class", "type"),
            ("interface", "type"),
            ("type", "type"),
            ("enum", "type"),
            ("const", "value"),
            ("let", "value"),
            ("var", "value"),
        ],
    )
}

fn python(line: &str) -> Option<(&'static str, String)> {
    let rest = without(line, &["async"]);
    let (kind, name) = keyword(rest, &[("def", "function"), ("class", "type")])?;
    (!name.starts_with('_')).then_some((kind, name))
}

fn java(line: &str) -> Option<(&'static str, String)> {
    let rest = line.trim_start().strip_prefix("public ")?;
    let rest = without(
        rest,
        &[
            "abstract",
            "final",
            "static",
            "sealed",
            "non-sealed",
            "strictfp",
        ],
    );
    keyword(
        rest,
        &[
            ("class", "type"),
            ("interface", "type"),
            ("enum", "type"),
            ("record", "type"),
            ("@interface", "type"),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(root: &std::path::Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(root)
            .args([
                "-c",
                "user.name=Vee test",
                "-c",
                "user.email=vee@example.invalid",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    fn checkout(
        parent: &std::path::Path,
        name: &str,
        files: &[(&str, &str)],
    ) -> std::path::PathBuf {
        let root = parent.join(name);
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q"]);
        for (path, text) in files {
            let file = root.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        git(&root, &["add", "."]);
        git(&root, &["commit", "-qm", "base"]);
        root
    }

    #[test]
    fn an_index_finds_definitions_and_references_across_checkouts() {
        let parent = tempfile::tempdir().unwrap();
        let library = checkout(
            parent.path(),
            "config",
            &[(
                "src/lib.rs",
                "pub fn load_config() -> u32 { 1 }\nfn helper() {}\n",
            )],
        );
        let app = checkout(
            parent.path(),
            "app",
            &[(
                "src/main.rs",
                "fn main() {\n    let value = config::load_config();\n}\n",
            )],
        );
        let index = build(&[library.clone(), app.clone()]).unwrap();
        assert_eq!(index.repositories.len(), 2);
        assert_eq!(index.repositories[0].id, "config");
        assert_eq!(index.repositories[0].definitions.len(), 1);
        assert!(index.digest.starts_with("sha256:"));

        save(&app, &index).unwrap();
        let loaded = load(&app).unwrap().unwrap();
        assert_eq!(loaded, index);

        let found = search(&loaded, "load_config", 10).unwrap();
        assert_eq!(
            found.definitions,
            [Location {
                repository: "config".into(),
                path: "src/lib.rs".into(),
                line: 1,
                detail: "function".into(),
            }]
        );
        let used: Vec<(&str, &str, u32)> = found
            .references
            .iter()
            .map(|reference| {
                (
                    reference.repository.as_str(),
                    reference.path.as_str(),
                    reference.line,
                )
            })
            .collect();
        assert_eq!(
            used,
            [("app", "src/main.rs", 2), ("config", "src/lib.rs", 1)]
        );
        assert!(found.stale_repositories.is_empty());

        // A new commit in a checkout makes it stale; its results stay.
        std::fs::write(app.join("src/extra.rs"), "fn extra() {}\n").unwrap();
        git(&app, &["add", "."]);
        git(&app, &["commit", "-qm", "more"]);
        let found = search(&loaded, "load_config", 10).unwrap();
        assert_eq!(found.stale_repositories, ["app"]);
        assert_eq!(found.references.len(), 2);
        assert!(load(&library).unwrap().is_none());
    }

    fn names(path: &str, text: &str) -> Vec<(String, String, u32)> {
        definitions_in(path, text)
            .into_iter()
            .map(|definition| (definition.name, definition.kind, definition.line))
            .collect()
    }

    fn expect(items: &[(&str, &str, u32)]) -> Vec<(String, String, u32)> {
        items
            .iter()
            .map(|(name, kind, line)| ((*name).to_owned(), (*kind).to_owned(), *line))
            .collect()
    }

    #[test]
    fn rust_public_items_are_definitions() {
        let text = "pub fn load() {}\nfn private() {}\npub(crate) fn inner() {}\npub struct Config;\npub async fn fetch() {}\n    pub enum Mode { A }\npub trait Store {}\npub const LIMIT: u32 = 1;\npub type Id = u64;\n";
        assert_eq!(
            names("src/lib.rs", text),
            expect(&[
                ("load", "function", 1),
                ("Config", "type", 4),
                ("fetch", "function", 5),
                ("Mode", "type", 6),
                ("Store", "type", 7),
                ("LIMIT", "value", 8),
                ("Id", "type", 9),
            ])
        );
    }

    #[test]
    fn go_exported_names_are_definitions() {
        let text = "package api\nfunc Load() error {}\nfunc private() {}\nfunc (s *Server) Serve() {}\ntype Server struct {}\ntype inner int\n";
        assert_eq!(
            names("api/server.go", text),
            expect(&[
                ("Load", "function", 2),
                ("Serve", "function", 4),
                ("Server", "type", 5)
            ])
        );
    }

    #[test]
    fn typescript_exports_are_definitions() {
        let text = "export function render() {}\nexport default class App {}\nexport const theme = {};\nexport interface Props {}\nexport type Id = string;\nexport async function load() {}\nfunction local() {}\n";
        assert_eq!(
            names("src/app.tsx", text),
            expect(&[
                ("render", "function", 1),
                ("App", "type", 2),
                ("theme", "value", 3),
                ("Props", "type", 4),
                ("Id", "type", 5),
                ("load", "function", 6),
            ])
        );
    }

    #[test]
    fn python_and_java_public_names_are_definitions() {
        assert_eq!(
            names("pkg/mod.py", "def load():\n    def inner(): pass\ndef _private():\nclass Client:\nasync def fetch():\n"),
            expect(&[("load", "function", 1), ("Client", "type", 4), ("fetch", "function", 5)])
        );
        assert_eq!(
            names("src/Main.java", "public class Main {\n  public static void run() {}\n}\npublic interface Port {}\nclass Hidden {}\n"),
            expect(&[("Main", "type", 1), ("Port", "type", 4)])
        );
        assert!(names("README.md", "pub fn nope() {}").is_empty());
    }
}
