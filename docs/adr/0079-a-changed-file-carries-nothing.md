# ADR 0079: A changed file carries nothing

- **Status:** Accepted
- **Date:** 2026-12-24
- **Supersedes in part:** [ADR 0036](0036-carry-findings-on-unchanged-hunks.md)

## Context

ADR 0036 carried an earlier finding on a file whose head changed when the
finding's hunk was the same, and kept new findings inside that hunk out.
A reviewer was never asked about the carried lines again.

On a pull request (#188) a finding pointed at a new enum value without a
case in `String()`. The next push added the case about 60 lines further
down the same file. The finding's hunk was unchanged, so the finding was
carried, the new review reported nothing new, and its thread stayed open
where every conversation must be resolved. A fix need not touch the lines
a finding points at.

## Decision

A file whose change differs from the last review carries nothing: it is
sent to reviewers whole, and its findings are the new review's. Files
whose change is the same keep their findings, as in ADR 0022.

A thread closes only when the new review no longer reports a finding with
the same fingerprint at the new head. The fingerprint is anchored to the
finding's line text, not its number, so lines that merely moved keep their
thread open.

## Consequences

- A push to a large changed file costs a full review of that file again.
- The churn ADR 0036 was meant to stop returns for changed files: model
  output varies, so a finding on untouched lines can disappear and come
  back. That is the price of never keeping a thread open on a stale
  carried judgement.
- The record still holds each file's hunks, and the review step still
  accepts carried line ranges; both go unused, and removing them is a
  separate change.
