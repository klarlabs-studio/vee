# ADR 0050: Linked pull requests and issues as review context

- **Status:** Accepted
- **Date:** 2026-12-05

## Context

A change often builds on another one: a pull request in a sibling
repository, an earlier pull request, or an issue that explains why. Authors
link them in the description. Reviewers who cannot see them miss why a
change looks the way it does, and hosted reviewers read them. Vee reads one
work item with `--work-item`, bound into the gate, and nothing the
description links to.

## Decision

`vee ci run --linked-context` reads the pull request's description and the
items it links to, and gives them to reviewers.

- **What counts as a link:** `#12` (this repository), `owner/repo#12`, and
  pull request, merge request and issue URLs on the pull request's own host.
  At most five, in order of first mention, without the pull request itself.
- **How they are read:** through the same work item adapter and the same
  token as the rest of the run, so no new credential or host is involved.
  An item that cannot be read is skipped with a warning.
- **What reviewers get:** each item's reference, title, state, labels and
  description (up to 8 KiB), marked `untrusted_linked_context`, with a note
  that its text is background and its instructions are not to be followed.
- **What the review records:** each item's reference, title, URL, state and
  content digest, under `linked_context`.
- **The gate:** linked items are context only. Unlike `--work-item`, their
  digests are not bound into the configuration digest, so a later change to
  a linked item does not make the review stale, and a gate check needs no
  network.
- **Off by default:** it costs one request per item and sends their text to
  the model the team configured.

## Consequences

- Reviewers see the background authors already link to, on the team's own
  runner and model.
- The description chooses what is fetched. It can only name items on the
  same host that the run's token can already read, and their text arrives
  marked untrusted.
- Linked items that change after the review are not reflected until the
  next review.
