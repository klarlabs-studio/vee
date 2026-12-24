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
    let found = definitions(&schema(), &tables);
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
    assert!(definitions(&open, &tables).is_empty());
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
    assert_eq!(chosen["a.py"].len(), 1);
    assert_eq!(
        chosen["b.py"].len(),
        1,
        "the oversized statement is left out"
    );
    assert!(per_changed_path(&BTreeMap::new(), &files).is_empty());
}
