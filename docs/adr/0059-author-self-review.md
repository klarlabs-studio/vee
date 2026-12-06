# ADR 0059: Author self-review on GitHub

- **Status:** Accepted
- **Date:** 2026-12-06

## Context

Hosted reviewers let a pull request's author confirm, with a checkbox under
the findings, that they read them; the confirmation can be required before
merge or before the tool approves. Vee publishes findings and a summary
comment on GitHub, but nothing asked the author to confirm they read them.

## Decision

**`self_review: true`** in `.vee.yaml` adds a checkbox to Vee's summary
comment on GitHub, for the head Vee reviewed:

> - [ ] @author: I read Vee's findings for `abc1234`.

**Who ticked it.** Ticking the box edits Vee's comment, and GitHub sends an
`issue_comment` `edited` event. `vee ci command` handles it: the event's
`sender`, which GitHub sets to whoever made the edit, must be the pull
request's author (from the same event), and the box must name the head
that Vee's summary record holds. Anyone else's tick is undone and the
author's confirmation is kept as it was. A confirmed box is recorded in
the summary's review record (`self_review: { head_oid, author }`), so a
later review keeps it for the same head and drops it for a new one.

**A check.** Vee publishes a "Vee self-review" check on the head: pending
until the author confirms, then successful. Branch protection can require
it, which is how a team makes self-review a condition of merging. The gate
is unchanged.

**Approval.** `approval.require_self_review: true` adds a `self_review`
approval stage that passes only when the record holds the author's
confirmation for the current head. Like owner approval, only `vee ci run
--approve` can read it; `vee gate approval` reports the stage as pending.

## Consequences

- An author's confirmation is a recorded, attributable act, not a click
  anyone with write access can make for them.
- The workflow needs `issue_comment: types: [created, edited]`; `vee init
  --ci github` writes it.
- GitHub only: other hosts have no task-list edit event Vee can attribute.
- Self-review never changes the gate; it is a check and an approval stage.
