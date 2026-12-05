# ADR 0051: Pull request triage without a server

- **Status:** Accepted
- **Date:** 2026-12-05
- **Supersedes:** the roadmap's "Not planned" note that a cross-repository
  triage queue needs a server.

## Context

A team that reviews many pull requests needs one queue: which pull requests
wait on a reviewer, which wait on their author, which Vee's gate blocks,
which are ready to merge, and which have waited longer than the team
agreed. Hosted reviewers offer this as a web view over every repository
they are installed on. Vee's local UI has a review queue for one checkout,
built from local reviews.

The roadmap listed a cross-repository queue as needing a server. It does
not: the hosts already hold the state, and a person can read it with their
own token.

## Decision

`vee triage` builds the queue on demand, from the hosts, for the
repositories it is given.

- **Input:** `--repository OWNER/REPO`, repeated, on one host (`github` or
  `gitlab`), read with the token the user names (`--token-env`). Nothing is
  stored and no service runs.
- **Per pull request:** title, author, age, time since the last update, the
  people asked to review, the reviews given, and Vee's own gate and risk
  labels (`vee:gate:*`, `vee:risk:*`, written by `vee ci run --labels`).
- **Next action**, from that state, in this order: the author is drafting;
  the author has changes to make (a reviewer asked for changes, or Vee's
  gate blocks); the review must run again (the gate is incomplete); ready to
  merge (approved, nothing requested, gate not blocking); waiting on the
  reviewers asked; needs a reviewer.
- **Priority:** high when the gate blocks or the risk is high; medium when
  the risk is elevated or the review SLA is breached; low otherwise.
- **SLA:** a pull request that has had no review by a person for
  `--sla-hours` (default 24) since it opened is breached. One with no update
  for `--stale-hours` (default 72) is inactive.
- **Order:** priority, then breached first, then oldest first.
- **Output:** text and JSON (`triage-v1`).

The decision is computed from what the hosts report at that moment. It is a
view for people; it never affects a gate or an approval.

## Consequences

- Teams get a cross-repository queue with the same zero-infrastructure
  setup as the rest of Vee.
- Each run costs one listing per repository and one reviews request per
  open pull request; `--limit` bounds the pull requests read per repository.
- The queue is only as current as the moment it ran. There is no alerting;
  teams that want it schedule `vee triage --output json` in their own CI.
- Gate and risk come from Vee's labels, so repositories that do not run
  `vee ci run --labels` show them as unknown.
