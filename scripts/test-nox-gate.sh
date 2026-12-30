#!/usr/bin/env bash
# Tests scripts/nox-gate.sh in a throwaway repository with the nox on PATH.
set -euo pipefail

gate="$(cd "$(dirname "$0")" && pwd)/nox-gate.sh"
# A hook hands git's variables on. With them set, every git command below would
# act on the caller's repository, not on the throwaway one.
# shellcheck disable=SC2046
unset $(git rev-parse --local-env-vars)
# Nor the developer's own settings, such as signing every commit.
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1

repo="$(mktemp -d)"
trap 'rm -rf "$repo"' EXIT
cd "$repo"

git() { command git -c user.name=test -c user.email=test@localhost -c core.hooksPath=/dev/null "$@"; }

# An address in code is a low finding (DATA-001). Put together at run time, so
# this file holds none.
address() { printf 'contact = "%s@%s"\n' "$1" corp-mail.io; }

git init -q -b main
mkdir .nox
echo '{"schema_version":"1.0.0","entries":[]}' > .nox/baseline.json
address old > old.py
git add -A
git commit -qm base

base="$(git rev-parse HEAD)"
# restart : go back to the base. commit : one commit on top of it.
restart() { git reset -q --hard "$base"; }
commit() {
  git add -A
  git commit -qm change
}
# expect <status> <what> : run the gate against the base commit.
expect() {
  local want="$1" got=0
  "$gate" "$base" >"$repo/.git/out.log" 2>&1 || got=$?
  [ "$got" = "$want" ] || { echo "FAIL: $2: exit $got, want $want"; cat "$repo/.git/out.log"; exit 1; }
  echo "ok: $2"
}

restart
echo "x = 1" > new.py
commit
expect 0 "a clean change passes, an old finding elsewhere does not stop it"

restart
address new > new.py
commit
expect 1 "a low finding on a changed line stops the gate"
grep -q 'new.py:1' .git/out.log || { echo "FAIL: the finding is not shown"; cat .git/out.log; exit 1; }
echo "ok: the finding is shown with its place"

restart
printf '# nox:%s SEC-999 -- nothing here\nx = 1\n' ignore > new.py
commit
expect 1 "an ignore comment that covers nothing stops the gate, as in CI"

restart
address new > café.py
commit
expect 1 "a file name outside ASCII is matched"

restart
address new > new.py
commit
echo "x = 1" > new.py
expect 1 "the committed tree is judged, not an edit that is not committed"

restart
address new > 'new file.py'
commit
expect 1 "a file name with a space is matched"

restart
git mv old.py moved.py
commit
expect 0 "a file that is only renamed adds no finding"

# Two edits close together, an old finding on the unchanged line between them.
# The setting would merge them into one hunk that seems to add that line.
restart
{ echo "a = 1"; address between; echo "b = 1"; } > near.py
git add -A
git commit -qm "an old finding between two lines"
git config diff.interHunkContext 5
previous="$(git rev-parse HEAD)"
{ echo "a = 2"; address between; echo "b = 2"; } > near.py
commit
base="$previous" expect 0 "an unchanged line between two edits is not a changed one"

restart
echo "new.py export-ignore" > .gitattributes
address new > new.py
commit
expect 1 "a file left out of archives is scanned all the same"

restart
echo "*.py -diff" > .gitattributes
address new > new.py
commit
expect 1 "a file marked as binary for diffs has its changed lines all the same"

# A converter that drops lines would move every line number after them.
restart
echo "*.py diff=short" > .gitattributes
git config diff.short.textconv "sed -e 1,2d"
{ echo "a = 1"; echo "b = 1"; address new; } > new.py
commit
expect 1 "a converter set for diffs does not move the changed lines"
