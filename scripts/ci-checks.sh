#!/usr/bin/env bash
# Checks CI runs beside the Rust ones that are quick enough for the push gate.
# Each is the command CI's workflow runs; see .github/workflows/ci.yml.
#
#   scripts/ci-checks.sh workflows|acceptance|web
#
# workflows needs actionlint. web needs npm and Playwright's Chromium, and only
# runs for a change under web/.
set -euo pipefail

cd "$(dirname "$0")/.."

run_workflows() {
  scripts/test-install-pinned-tool.sh
  scripts/test-nox-gate.sh
  actionlint -color
  python3 scripts/patch-release-workflow.py
  git diff --exit-code .github/workflows/release.yml
}

run_acceptance() {
  local check
  for check in compare_historical_reviews release_signature notarize_macos macos_signing_check; do
    python3 "scripts/acceptance/$check.py"
  done
}

run_web() {
  local base
  base="$(git merge-base origin/main HEAD)"
  if git diff --quiet "$base" HEAD -- web; then
    echo "web: nothing changed under web/, not checked"
    return
  fi
  # A copy of the committed web/ is built: an edit that is not committed does
  # not count, and the Rust steps beside this one read web/dist, which a build
  # in place would empty under them.
  work="$(mktemp -d)"
  trap 'rm -rf "$work"' EXIT
  GIT_INDEX_FILE="$work/index" git read-tree HEAD
  GIT_INDEX_FILE="$work/index" git checkout-index -a --prefix="$work/tree/"
  (
    cd "$work/tree/web"
    npm ci --no-audit --no-fund
    npm run build -- --outDir "$work/built" --emptyOutDir
    diff -r "$work/built" dist || {
      echo "web/dist is not what web/src builds to: run npm run build in web/ and commit it" >&2
      exit 1
    }
    npm run test:e2e
  )
}

case "${1:-}" in
  workflows) run_workflows ;;
  acceptance) run_acceptance ;;
  web) run_web ;;
  *)
    echo "usage: scripts/ci-checks.sh workflows|acceptance|web" >&2
    exit 2
    ;;
esac
