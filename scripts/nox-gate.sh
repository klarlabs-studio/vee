#!/usr/bin/env bash
# What CI's Security job would fail a change on, before the push:
#
#   1. nox ci-gate, with .nox/baseline.json: also a low finding of a code
#      security family, an ignore comment that covers nothing, and a check that
#      did not run.
#   2. A new finding of any severity on a line this change adds. CI opens a
#      review thread for each one, and an open thread blocks the merge. Fix it,
#      or ignore it in the code with its reason.
#
#   scripts/nox-gate.sh [base]     base: what the change is compared with
#                                  (default: origin/main)
#
# It judges the commit that is pushed, not the files as they are in the folder.
#
# It runs the nox on PATH, and writes no version down here. For another version
# than the one CI pins, the security-scan step of .warden.yaml warns, and
# refuses only once .nox/baseline.json no longer matches the scan.
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"

base="$(git merge-base "${1:-origin/main}" HEAD)" || {
  echo "nox-gate: no common commit with ${1:-origin/main}; fetch it first" >&2
  exit 1
}

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# The commit's files, through an index of their own. Not git archive, which
# leaves out what .gitattributes marks export-ignore.
GIT_INDEX_FILE="$work/index" git read-tree HEAD
GIT_INDEX_FILE="$work/index" git checkout-index -a --prefix="$work/tree/"

# nox exits non-zero for any finding at all; the two checks below decide.
(cd "$work/tree" && nox scan . -format json -output "$work") >"$work/scan.log" 2>&1 || true
if [ ! -s "$work/findings.json" ]; then
  echo "nox-gate: the scan produced no findings.json" >&2
  tail -20 "$work/scan.log" >&2
  exit 1
fi

failed=0
nox ci-gate --input "$work/findings.json" --baseline "$work/tree/.nox/baseline.json" || failed=1

python3 -I - "$work/findings.json" "$base" <<'PY' || failed=1
import functools, json, re, subprocess, sys


@functools.cache
def added(path):
    """The line numbers the change adds to this file. Git is asked about one
    file at a time, so that no file name has to be read out of a diff."""
    diff = subprocess.run(
        ["git", "diff", "-U0", "-M", "--text", "--no-textconv", "--inter-hunk-context=0", "--no-color", "--no-ext-diff",
         sys.argv[2], "HEAD", "--", *(f":(top,literal){name}" for name in changed[path])],
        check=True, capture_output=True, text=True, errors="replace",
    ).stdout
    numbers = set()
    for first, count in re.findall(r"^@@ -\S+ \+(\d+)(?:,(\d+))? @@", diff, re.M):
        numbers.update(range(int(first), int(first) + int(count or 1)))
    return numbers


# Each changed file, with the name it had before when it was renamed: git needs
# both to show a rename as one, and not as a file of new lines.
listing = subprocess.run(
    ["git", "diff", "--name-status", "-M", "-z", sys.argv[2], "HEAD"],
    check=True, capture_output=True,
).stdout.decode("utf-8", "replace")
fields = iter(listing.split("\0")[:-1])
changed = {}
for status in fields:
    names = [next(fields)]
    if status[0] in "RC":
        names.append(next(fields))
    changed[names[-1]] = names

# A finding with a status is one the baseline or a comment already answers.
found = []
for finding in json.load(open(sys.argv[1]))["findings"]:
    place = finding["Location"]
    path, first = place["FilePath"], place["StartLine"]
    lines = range(first, max(first, place.get("EndLine") or first) + 1)
    if not finding.get("Status") and path in changed and added(path).intersection(lines):
        found.append(f'  {finding["Severity"]} {finding["RuleID"]} {path}:{first}  {finding["Message"]}')

if found:
    print(f"nox-gate: {len(found)} new finding(s) on changed lines:", *found, sep="\n")
    sys.exit(1)
PY

exit "$failed"
