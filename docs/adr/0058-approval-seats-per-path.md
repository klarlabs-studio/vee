# ADR 0058: Approval seats per path

- **Status:** Accepted
- **Date:** 2026-12-06

## Context

`approval.require_owner_approval` (ADR 0034) makes Vee's approval wait for
one code owner per owned file. Teams often want more: two people on
payment code, a security reviewer on authentication, one person anywhere.
Hosted reviewers offer "seats", a number of human approvals per path, and
some hosts model approval counts only on paid tiers. Vee had no count.

## Decision

`approval.seats` lists rules, each with:

- `paths`: globs, matched as `never_paths` are;
- `approvals`: how many distinct people (1 to 10) must approve the current
  head;
- `from` (optional): who counts, as `@user` or `@org/team`; anyone with an
  approval otherwise.

**A new stage, `approval_seats`.** Vee may approve only when, for every
rule whose paths match a changed file, enough people approve the current
head. An approval counts as it does for owner approval: the person's latest
approving or blocking review approves the current head; bots and Vee's own
account never count; a team matches a member as the host reports it, and
an error counts as not a member. Files no rule matches need nobody.

**Where it is checked.** As for owner approval, only `vee ci run
--approve` can read the pull request's reviews. Local `vee gate approval`
reports the stage as not passed and says why, and `vee hosting publish
--approval` refuses the setting on hosts where Vee cannot read reviews.

**Validation.** At most 20 rules, 1 to 50 globs each, `approvals` from 1 to
10, and `from` entries that are a plain login or `org/team`, each with an
`@`.

## Consequences

- Vee's approval stays additive: it is the last approval, never one of the
  seats.
- Seats count people, not the host's notion of required reviewers; a team
  that wants the host to enforce the count still sets its branch rules.
- Re-checking works as for owner approval: on GitHub a review event runs
  `vee ci run` again with carried files and no model calls.
