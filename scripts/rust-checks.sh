#!/usr/bin/env bash
# The Rust checks CI runs, in one place: CI calls this script, so a local
# run checks exactly what CI checks, for the whole workspace.
#
#   scripts/rust-checks.sh fmt|test|clippy|all
#   scripts/rust-checks.sh coverage
#
# coverage runs the same tests once more, instrumented, and compares each
# crate with .coverctl.yaml. It needs cargo-llvm-cov and coverctl, and is not
# part of "all" because it builds the workspace a second time.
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

run_coverage() {
  # Older versions do not find the unit tests in the build folder of cargo
  # 1.100, and report values that are too low without a word about it.
  local oldest=0.9.4 found
  found="$(cargo llvm-cov --version | awk '{print $2}')"
  if [ "$(printf '%s\n' "$oldest" "$found" | sort -V | head -n 1)" != "$oldest" ]; then
    echo "coverage needs cargo-llvm-cov $oldest or later, found ${found:-none}" >&2
    exit 1
  fi
  # A crate without a line of its own falls under the default minimum of 0.
  local crate missing=0
  for crate in crates/*/; do
    crate="${crate%/}"
    if ! grep -qF "match: [\"$crate/**\"]" .coverctl.yaml; then
      echo "$crate has no minimum in .coverctl.yaml" >&2
      missing=1
    fi
  done
  [ "$missing" -eq 0 ] || exit 1
  mkdir -p .cover
  # Test modules in their own files would count as covered code.
  cargo llvm-cov --workspace --locked --no-fail-fast \
    --ignore-filename-regex '/src/(.*/)?tests(/|\.rs$)' \
    --lcov --output-path .cover/lcov.info -- --test-threads=1
  coverctl check --from-profile --profile .cover/lcov.info
}

case "${1:-}" in
  fmt) run_fmt ;;
  test) run_test ;;
  clippy) run_clippy ;;
  coverage) run_coverage ;;
  all) run_fmt && run_test && run_clippy ;;
  *)
    echo "usage: scripts/rust-checks.sh fmt|test|clippy|all|coverage" >&2
    exit 2
    ;;
esac
