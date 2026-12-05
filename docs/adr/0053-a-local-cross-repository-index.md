# ADR 0053: A local cross-repository index

- **Status:** Accepted
- **Date:** 2026-12-06
- **Supersedes:** the roadmap's "Not planned" note on a hosted,
  cross-repository semantic index, for an index built and kept locally.

## Context

A change in one repository can break code in another: a renamed function a
service still calls, a type a client still uses. Hosted reviewers keep an
index of every repository they are installed on and show reviewers the
consumers of what a change touches. Vee's `vee repos map`, `package` and
`impact` compute dependency edges and Rust symbol references between
explicit local checkouts, on demand, and reviewers see none of it.

A hosted index conflicts with local-first. A local one does not: the
checkouts are on the machine, and an index of their public definitions is
small.

## Decision

**Build.** `vee repos index --repo <path> …` reads the given checkouts at
their heads and writes `.vee/repository-index.json` in the current
repository:

- the manifest dependency map `vee repos map` builds;
- for each checkout, its head commit and the public definitions in its
  tracked source files: Rust `pub` items, Go exported functions and types,
  TypeScript and JavaScript exports, Python top-level functions and classes
  not starting with `_`, and Java public types; each with path and line;
- a digest over all of it.

Definitions are found by reading declaration lines, not by compiling.
Files over 512 KiB and checkouts over
20,000 tracked files are skipped and named in `limitations`.

**Search.** `vee repos search <name>` lists the definitions of a name across
the indexed checkouts and its references, found with `git grep -w` at each
checkout's indexed head. A checkout whose head moved since indexing is
marked stale; its results are still shown.

**Reviews.** When the index exists, a review looks up the public names the
change defines or removes in its changed files and sends reviewers, for
each, up to ten references in the other indexed checkouts, marked
`untrusted_cross_repository_reference`. The index's digest is recorded in
the review. References are context: they never reach the gate.

**Nothing leaves the machine.** The index is a file in `.vee/`, which Vee
already keeps out of Git.

## Consequences

- Reviewers see which other repositories use what a change touches, with
  no service and no upload.
- The index is as fresh as its last build. Stale checkouts are marked, not
  rebuilt automatically.
- Name matching finds textual references; a common name can match
  unrelated code. Each reference shows its file and line so a reviewer can
  judge.
