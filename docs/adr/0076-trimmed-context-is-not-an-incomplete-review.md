# ADR 0076: Trimmed context is not an incomplete review

- **Status:** Accepted
- **Date:** 2026-12-17
- **Refines:** [ADR 0010](0010-unreviewed-changes-leave-the-gate-incomplete.md)

## Context

A reviewer whose request left anything out for the context budgets ends
`context_limited`. This covers configured supplemental files, full
contents replaced by a diff that then did not fit, binary or Git LFS
content, and the file count. Its findings were kept, but the review was
also marked incomplete whenever any reviewer was `context_limited`. So
"the reviewer saw part of the context" and "the review did not complete"
became the same status.

Issue #120 shows the cost. A 108-file change ended with every reviewer
`context_limited`. Eight specific findings were anchored on changed lines,
and the review was still `analysis_complete: false` with the reason
"required review did not complete". A CI gate or benchmark that treats
`incomplete` as a failure lost the whole pull request. The outcome did not
say which budget was hit or what was left out.

ADR 0010 already answers the question that matters for completeness. It
asks whether a changed file in scope reached a reviewer as source or diff,
lists the ones that did not in `unreviewed_paths`, and lets
`policy.on_unreviewed` decide.

## Decision

1. `context_limited` no longer marks the review incomplete by itself.
   Completeness follows `unreviewed_paths` (ADR 0010), together with the
   other existing causes: failed reviewers, missing required reviewers and
   missing verification.
2. When changed files reached no reviewer and `on_unreviewed` is `block`,
   the review's `reasons` name them, up to 20 with a count of the rest.
   `unreviewed_paths` always lists all of them. The gate's own reasons are
   unchanged, because they are part of the decision identity and its
   replay.
3. A `context_limited` reviewer outcome carries a `detail` that says how
   many changed and supplemental files were left out, and which limits or
   causes did it. For example: `omitted 1 changed file and 1 supplemental
   context file: max_context_file_bytes (1024 bytes), file and bounded
   diff`.

## Consequences

- A large change whose every changed hunk was sent is a complete review.
  Its findings decide the gate.
- Coverage is judged across all reviewers together, not per reviewer.
  `unreviewed_paths` lists the changed files that reached no reviewer, so
  a required reviewer that did not receive file X no longer makes the
  review incomplete when another reviewer received X. Before, that
  reviewer's `context_limited` made the review incomplete. A team that
  needs every required reviewer to read every changed file cannot express
  that today. It would need a per-reviewer coverage rule.
- This does not by itself complete a change too large for the budgets:
  changed files that went out neither whole nor as a diff still leave the
  review `incomplete` under the default `on_unreviewed: block`. Splitting
  such a change across requests is the open part of issue #120.
- A review that did leave changed files unread is still `incomplete` by
  default, and now says exactly which files.
- Findings are kept either way, and `blocking_findings` lists those that
  meet the policy even when the gate is `incomplete`.
- `on_unreviewed: allow` now governs budget-trimmed files too. Before, a
  `context_limited` reviewer made the review incomplete even under
  `allow`.

## Alternatives considered

- **Split a change over the budget into several reviewer requests.** It
  would let every file be read. It changes cost, latency and the meaning
  of a reviewer's run, so it deserves its own decision. This one makes the
  status accurate either way.
- **A separate coverage status on the gate.** ADR 0010 already rejected a
  fourth gate status for what `unreviewed_paths` and `incomplete` express.
