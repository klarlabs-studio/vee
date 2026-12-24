use super::*;

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS public.\"accounts\" (\n    id BIGINT PRIMARY KEY\n);\n\nCREATE TABLE ledger_entries (\n    id BIGSERIAL PRIMARY KEY,\n    account_id BIGINT NOT NULL REFERENCES accounts (id)\n);\n\nCREATE TABLE audit_log (\n    id BIGSERIAL PRIMARY KEY\n);\n\nALTER TABLE ONLY ledger_entries ADD COLUMN memo TEXT;\n";

fn schema() -> Vec<(String, String)> {
    vec![("migrations/001_schema.sql".into(), SCHEMA.into())]
}

/// Only SQL on the changed lines names tables; prose and other lines do not.
#[test]
fn tables_are_named_by_sql_on_the_changed_lines() {
    let text = "# Read rows from the file.\nconn.execute(\"INSERT INTO ledger_entries (account_id) VALUES (%s)\")\nconn.execute(\"SELECT balance FROM public.accounts WHERE id = %s FOR UPDATE\")\nconn.execute(\"SELECT * FROM audit_log\")\n";
    let named = named_tables(text, &[(1, 3)]);
    assert_eq!(
        named,
        BTreeSet::from(["accounts".to_owned(), "ledger_entries".to_owned()])
    );
    assert!(named_tables(text, &[]).is_empty());
    assert!(named_tables("let total = from_parts(a, b);\n", &[(1, 1)]).is_empty());
}

/// CREATE and ALTER statements of the named tables, whole and in order.
#[test]
fn definitions_are_the_create_and_alter_statements_of_named_tables() {
    let tables = BTreeSet::from(["accounts".to_owned(), "ledger_entries".to_owned()]);
    let found = definitions_for("app/ledger.py", &schema(), &tables);
    let summary: Vec<(&str, usize, usize)> = found
        .iter()
        .map(|definition| {
            (
                definition.table.as_str(),
                definition.start_line,
                definition.end_line,
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            ("accounts", 1, 3),
            ("ledger_entries", 5, 8),
            ("ledger_entries", 14, 14)
        ]
    );
    assert!(found[1].text.contains("REFERENCES accounts (id)"));
    // An unterminated statement is left out rather than sent to the end.
    let open = vec![(
        "a.sql".to_owned(),
        "CREATE TABLE accounts (\n    id BIGINT\n".to_owned(),
    )];
    assert!(definitions_for("app/ledger.py", &open, &tables).is_empty());
}

/// The whole review sends at most `MAX_DEFINITION_BYTES`; a statement two
/// changed files share is sent once and counted once.
#[test]
fn definitions_are_bounded_for_the_whole_review() {
    let named = BTreeMap::from([
        ("a.py".to_owned(), BTreeSet::from(["accounts".to_owned()])),
        (
            "b.py".to_owned(),
            BTreeSet::from(["accounts".to_owned(), "big".to_owned()]),
        ),
    ]);
    let big = format!(
        "CREATE TABLE big (\n{}\n);\n",
        "    c TEXT,\n".repeat(1_000)
    );
    let files = vec![
        ("migrations/001_schema.sql".to_owned(), SCHEMA.to_owned()),
        ("migrations/002_big.sql".to_owned(), big),
    ];
    let chosen = per_changed_path(&named, &files);
    // accounts, and ledger_entries, whose foreign key references it.
    assert_eq!(chosen["a.py"].len(), 2);
    assert_eq!(chosen["b.py"].len(), 2);
    assert!(
        chosen["b.py"]
            .iter()
            .all(|definition| definition.table != "big"),
        "the oversized statement is left out"
    );
    assert!(per_changed_path(&BTreeMap::new(), &files).is_empty());
}

/// A statement over several lines names its tables on lines that start with
/// a keyword, when its start is just above with no blank line or `;`
/// between; Python's `from x import y` is no SQL.
#[test]
fn a_statement_over_several_lines_names_its_tables() {
    let text = "rows, err := db.QueryContext(ctx, `\n\tSELECT a.id, l.amount\n\tFROM accounts a\n\tJOIN ledger_entries l ON l.account_id = a.id\n\tWHERE a.id = $1`, id)\n";
    assert_eq!(
        named_tables(text, &[(3, 4)]),
        BTreeSet::from(["accounts".to_owned(), "ledger_entries".to_owned()])
    );
    let broken = "\tSELECT a.id\n\n\tFROM accounts a\n";
    assert!(
        named_tables(broken, &[(3, 3)]).is_empty(),
        "a blank line ends it"
    );
    let ended = "\tSELECT 1;\n\tlet x = y;\n\tFROM accounts a\n";
    assert!(named_tables(ended, &[(3, 3)]).is_empty(), "a ; ends it");
    let python = "query = \"SELECT id FROM accounts\"\nfrom ledger_entries import Entry\n";
    assert!(
        named_tables(python, &[(2, 2)]).is_empty(),
        "an import is no SQL"
    );
    assert!(
        named_tables("\tFROM accounts a\n", &[(1, 1)]).is_empty(),
        "no statement above"
    );
}

/// A table given as a placeholder is taken from the quoted identifiers of
/// the same call, on the line or just below.
#[test]
fn a_table_built_at_runtime_is_taken_from_the_call() {
    let same_line = "stmt := fmt.Sprintf(`UPDATE %s SET trust_score = $1 WHERE id = $2`, qualify(r.ns, \"claims\"))\n";
    assert_eq!(
        named_tables(same_line, &[(1, 1)]),
        BTreeSet::from(["claims".to_owned()])
    );
    let next_line = "lock, err := tx.QueryContext(ctx, fmt.Sprintf(`SELECT id FROM %s WHERE id = ANY($1) FOR NO KEY UPDATE`,\n\tqualify(r.ns, \"claims\")), pgArray(ids))\n";
    assert!(named_tables(next_line, &[(1, 1)]).contains("claims"));
    assert!(named_tables("log.Printf(\"read %s\", \"claims\")\n", &[(1, 1)]).is_empty());
}

/// Each table is taken from the nearest schema files: the changed file's
/// directory, then its SQL dialect, then the rest; tables whose foreign keys
/// reference a named table come before the named table's ALTER statements.
#[test]
fn definitions_come_from_the_nearest_schema_and_bring_referencing_tables() {
    let claims = "CREATE TABLE IF NOT EXISTS claims (\n  id text PRIMARY KEY\n);\n";
    let postgres = format!("{claims}ALTER TABLE claims ADD COLUMN IF NOT EXISTS trust_score double precision;\n\nCREATE TABLE IF NOT EXISTS claim_evidence (\n  claim_id text NOT NULL REFERENCES claims(id),\n  event_id text NOT NULL\n);\n\nCREATE TABLE IF NOT EXISTS events (\n  id text PRIMARY KEY\n);\n");
    let files = vec![
        (
            "internal/store/mysql/schema.sql".to_owned(),
            claims.replace("text", "varchar(64)"),
        ),
        ("internal/store/postgres/schema.sql".to_owned(), postgres),
        ("sql/postgres/schema.sql".to_owned(), claims.to_owned()),
        ("sql/sqlite/schema.sql".to_owned(), claims.to_owned()),
    ];
    let tables = BTreeSet::from(["claims".to_owned()]);
    let found = definitions_for(
        "internal/store/postgres/claim_repository.go",
        &files,
        &tables,
    );
    let summary: Vec<(&str, &str, Option<&str>)> = found
        .iter()
        .map(|definition| {
            (
                definition.path.as_str(),
                definition.table.as_str(),
                definition.references.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            ("internal/store/postgres/schema.sql", "claims", None),
            (
                "internal/store/postgres/schema.sql",
                "claim_evidence",
                Some("claims")
            ),
            ("internal/store/postgres/schema.sql", "claims", None),
        ]
    );
    assert!(found[1].text.contains("REFERENCES claims(id)"));
    assert!(found[2].text.starts_with("ALTER TABLE"));
    // A changed file elsewhere in Postgres code still prefers a Postgres schema.
    let elsewhere = definitions_for("cmd/postgres/migrate.go", &files, &tables);
    assert!(
        elsewhere
            .iter()
            .all(|definition| definition.path.contains("postgres")),
        "{elsewhere:?}"
    );
}

/// One changed file's long definitions do not crowd out another's: each
/// gets an equal share first (mnemos#620 changed MySQL, Postgres and SQLite
/// repositories at once).
#[test]
fn each_changed_file_gets_its_share_of_the_bound() {
    let long = |dialect: &str| {
        let alters: String = (0..200)
            .map(|n| {
                format!(
                    "ALTER TABLE claims ADD COLUMN IF NOT EXISTS c{n} text NOT NULL DEFAULT '';\n"
                )
            })
            .collect();
        (
            format!("internal/store/{dialect}/schema.sql"),
            format!("CREATE TABLE IF NOT EXISTS claims (\n  id text PRIMARY KEY\n);\n\nCREATE TABLE IF NOT EXISTS claim_evidence (\n  claim_id text NOT NULL REFERENCES claims(id)\n);\n{alters}"),
        )
    };
    let files = vec![long("mysql"), long("postgres"), long("sqlite")];
    let named: BTreeMap<String, BTreeSet<String>> = ["mysql", "postgres", "sqlite"]
        .iter()
        .map(|dialect| {
            (
                format!("internal/store/{dialect}/claim_repository.go"),
                BTreeSet::from(["claims".to_owned()]),
            )
        })
        .collect();
    let chosen = per_changed_path(&named, &files);
    for dialect in ["mysql", "postgres", "sqlite"] {
        let definitions = &chosen[&format!("internal/store/{dialect}/claim_repository.go")];
        assert!(
            definitions
                .iter()
                .any(|definition| definition.references.as_deref() == Some("claims")),
            "{dialect}: the referencing table"
        );
        assert!(definitions
            .iter()
            .all(|definition| definition.path.contains(dialect)));
    }
    let total: usize = chosen
        .values()
        .flatten()
        .map(|definition| definition.text.len())
        .sum();
    assert!(total <= MAX_DEFINITION_BYTES, "{total}");
}
