#!/usr/bin/env bash
# The Rust checks CI runs, in one place: CI calls this script, so a local
# run checks exactly what CI checks, for the whole workspace.
#
#   scripts/rust-checks.sh fmt|test|clippy|all
#
# Outside CI it uses the Rust version CI pins in .github/workflows/ci.yml,
# unless RUSTUP_TOOLCHAIN says otherwise.
set -euo pipefail

cd "$(dirname "$0")/.."

if [ -z "${CI:-}" ] && [ -z "${RUSTUP_TOOLCHAIN:-}" ]; then
  pinned=$(sed -n 's/^ *toolchain: \([0-9][0-9.]*\) *$/\1/p' .github/workflows/ci.yml | head -n 1)
  if [ -z "$pinned" ]; then
    # Never fall back to the local default: that silent difference from CI
    # is what this script exists to prevent.
    echo "rust-checks: found no pinned Rust version (a line like 'toolchain: 1.100.1') in .github/workflows/ci.yml; fix the pin there or set RUSTUP_TOOLCHAIN" >&2
    exit 1
  fi
  export RUSTUP_TOOLCHAIN="$pinned"
fi

run_fmt() {
  cargo fmt --all -- --check
}

run_test() {
  # The language-service acceptance tests start bounded compiler servers
  # (gopls, rust-analyzer, and tsserver). Running tests concurrently can
  # starve those servers on smaller hosted runners and make semantic
  # impact results time out nondeterministically.
  cargo test --workspace --locked --no-fail-fast -- --test-threads=1
}

run_clippy() {
  cargo clippy --workspace --all-targets --locked -- -D warnings
}

case "${1:-}" in
  fmt) run_fmt ;;
  test) run_test ;;
  clippy) run_clippy ;;
  all) run_fmt && run_test && run_clippy ;;
  *)
    echo "usage: scripts/rust-checks.sh fmt|test|clippy|all" >&2
    exit 2
    ;;
esac
