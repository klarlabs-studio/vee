# ADR 0057: Mining rules from merged pull requests

- **Status:** Accepted
- **Date:** 2026-12-06

## Context

Vee's rule candidates come from feedback on Vee's own findings: explicit
labels (ADR 0031's predecessors) and weak labels on its pull request
threads (ADR 0031). A team that starts using Vee has neither, but it has
years of human review on merged pull requests: the things reviewers keep
asking for. Hosted reviewers mine that history into rules, and let a team
say what to look for. Vee could not.

## Decision

**A backfill command.** `vee rules mine --pull-requests OWNER/REPO` reads
the most recently closed pull requests (`--pull-requests-limit`, 100 by
default), keeps the merged ones, and collects the review comments people
wrote on them. It leaves out Vee's own comments, bots, the pull request's
author answering a reviewer, comments shorter than 20 characters, and
`@vee` commands. Each comment is cut at 1,000 characters; at most 400
comments, 128 KiB, go to the model, newest pull requests first.

**The team's own model, steered by the team.** The comments go to the
provider of a configured reviewer (`rule_mining.reviewer`, else the first
enabled blocking reviewer), as a bounded, schema-checked provider task, the
same boundary as `@vee ask`. The comments are untrusted data. The
instructions say what makes a rule: a convention reviewers asked for on
at least two pull requests, stated so a reviewer could check it. The
team's `rule_mining.instructions` in `.vee.yaml`, or `--instructions` for
one run, add what to look for and what to leave out, such as "only
security and error handling" or "ignore naming".

**Evidence, checked.** Each proposed rule names its category, instruction,
the directory or file it applies to (`.` for the whole repository, no
globs, as an approval's scope) and the comments it rests on. Vee keeps a rule only when it
cites at least two comments that it sent, on at least two pull requests;
anything else is dropped and counted. The evidence digest covers the
rule's text and the cited comments, so an approval binds to exactly what
the approver saw.

**Proposals, not rules.** Mined candidates are saved under
`.vee/rule-mining/candidates.json` and listed by `vee rules candidates`
as `mined_pull_request_reviews`. They take effect only through
`vee rules approve`, like every other candidate, and never change the
gate on their own. A model run is not repeatable, so a later
`vee rules mine` replaces the saved candidates; an approval already given
is kept.

## Consequences

- A team gets rule candidates on its first day, from its own review
  history, steered toward what it cares about.
- Mining costs one provider call per run and sends review comments to the
  configured provider under its egress mode; offline mode refuses a network
  provider as for any task.
- Hosts with a conversation reader (GitHub, GitLab) are supported, as for
  weak labels.
