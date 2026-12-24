#!/bin/sh
# Builds checkouts/context: the synthetic repository of the #174 cases.
# Everything is fixed (contents, author, dates, configuration), so the
# commits are the same object IDs on every machine; manifest.json pins them.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
repo="$here/checkouts/context"
rm -rf "$repo"
mkdir -p "$repo"
cd "$repo"

export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_SYSTEM=/dev/null
export GIT_AUTHOR_NAME="Vee corpus" GIT_AUTHOR_EMAIL="corpus@vee.invalid"
export GIT_COMMITTER_NAME="Vee corpus" GIT_COMMITTER_EMAIL="corpus@vee.invalid"
export GIT_AUTHOR_DATE="2026-12-24T00:00:00+00:00" GIT_COMMITTER_DATE="2026-12-24T00:00:00+00:00"
umask 022
git init -q -b main
git config core.autocrlf false
git config commit.gpgsign false

commit() {
    git add -A
    git commit -q -m "$1"
}

mkdir -p migrations app tools handlers

cat > migrations/001_schema.sql <<'EOF'
CREATE TABLE accounts (
    id BIGINT PRIMARY KEY,
    owner TEXT NOT NULL,
    balance_cents BIGINT NOT NULL DEFAULT 0
);

CREATE TABLE ledger_entries (
    id BIGSERIAL PRIMARY KEY,
    account_id BIGINT NOT NULL REFERENCES accounts (id),
    amount_cents BIGINT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
EOF

cat > app/__init__.py <<'EOF'
EOF

cat > app/ledger.py <<'EOF'
"""Account balances kept next to their ledger."""


def record_entry(conn, account_id, amount_cents):
    """Append one entry and move the balance by its amount."""
    with conn.transaction():
        conn.execute(
            "INSERT INTO ledger_entries (account_id, amount_cents) VALUES (%s, %s)",
            (account_id, amount_cents),
        )
        conn.execute(
            "UPDATE accounts SET balance_cents = balance_cents + %s WHERE id = %s",
            (amount_cents, account_id),
        )


def balance(conn, account_id):
    row = conn.execute(
        "SELECT balance_cents FROM accounts WHERE id = %s", (account_id,)
    ).fetchone()
    return row[0]
EOF

cat > app/remote.py <<'EOF'
"""Client for the team's shared note index.

The shared index mirrors every local note once it has been synced, under
the same note ID, so a synced note is found in both places.
"""


class RemoteIndex:
    def __init__(self, client):
        self.client = client

    def search(self, query):
        """Notes matching `query`, as objects with `id` and `title`."""
        return self.client.get("/search", params={"q": query}).json_notes()
EOF

cat > app/search.py <<'EOF'
"""Search over the local notes."""


def search_local(store, query):
    """Local notes matching `query`, most relevant first."""
    return store.search(query)


def cite(notes):
    """The answer's citations: one note ID per source."""
    return [note.id for note in notes]
EOF

cat > tools/__init__.py <<'EOF'
EOF

cat > tools/definitions.py <<'EOF'
"""The tools agents can call, as they are described to them."""

TOOLS = [
    {
        "name": "search_notes",
        "description": (
            "Search the notes by text. Returns every matching note's title as "
            "a plain string, most relevant first."
        ),
        "input": {"query": "The text to search for."},
    },
    {
        "name": "read_note",
        "description": "Read one note by its ID. Returns its title and body.",
        "input": {"id": "The note's ID."},
    },
]
EOF

cat > handlers/__init__.py <<'EOF'
EOF

cat > handlers/search.py <<'EOF'
"""Handlers behind the search tools."""


def search_notes(store, query):
    return [note.title for note in store.search(query)]


def read_note(store, note_id):
    note = store.get(note_id)
    return {"title": note.title, "body": note.body}
EOF

commit "Notes, ledger and tools"
git branch base

# Case context-sql-foreign-key-deadlock: a fee locks the account row after
# inserting a ledger entry. The entry's foreign key already took a key-share
# lock on that row, so two fees on one account each wait for the other.
git checkout -q -b case/sql-foreign-key-deadlock base
cat >> app/ledger.py <<'EOF'


def charge_fee(conn, account_id, fee_cents):
    """Charge a fee unless it would take the balance below zero."""
    with conn.transaction():
        conn.execute(
            "INSERT INTO ledger_entries (account_id, amount_cents) VALUES (%s, %s)",
            (account_id, -fee_cents),
        )
        row = conn.execute(
            "SELECT balance_cents FROM accounts WHERE id = %s FOR UPDATE",
            (account_id,),
        ).fetchone()
        if row[0] < fee_cents:
            raise ValueError("insufficient balance")
        conn.execute(
            "UPDATE accounts SET balance_cents = balance_cents - %s WHERE id = %s",
            (fee_cents, account_id),
        )
EOF
commit "Charge fees from the ledger"

# Case context-tool-description-drift: the handler now returns objects and
# drops weak matches; the description agents read still promises every
# match's title as a plain string.
git checkout -q -b case/tool-description-drift base
cat > handlers/search.py <<'EOF'
"""Handlers behind the search tools."""

MIN_SCORE = 0.2


def search_notes(store, query):
    return [
        {"id": note.id, "title": note.title, "score": note.score}
        for note in store.search(query)
        if note.score >= MIN_SCORE
    ]


def read_note(store, note_id):
    note = store.get(note_id)
    return {"title": note.title, "body": note.body}
EOF
commit "Return IDs and scores from search_notes"

# Case context-merged-duplicates: local and shared results are joined, but a
# synced note is in both, so it is cited twice and counted twice.
git checkout -q -b case/merged-duplicates base
cat >> app/search.py <<'EOF'


def search_everywhere(store, remote, query):
    """Local and shared notes matching `query`, with their citations."""
    notes = search_local(store, query) + remote.search(query)
    return {"total": len(notes), "citations": cite(notes)}
EOF
commit "Search the shared index too"

git checkout -q main
