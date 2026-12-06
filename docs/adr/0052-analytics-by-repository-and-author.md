# ADR 0052: Analytics by repository and author

- **Status:** Accepted
- **Date:** 2026-12-05
- **Supersedes:** in part, ADR 0044's "No person is named", for one
  explicit, opt-in grouping.

## Context

ADR 0044 aggregates the analytics documents a team already has, and names
no person: its inputs hold no authors. Teams that compare code reviewers
also ask a narrower question: on which repositories, and for whose pull
requests, do people act on Vee's findings? Hosted reviewers answer it with
acted-on and accepted findings by repository and by pull request author.

The pull requests hold the answer. Vee already reads them for weak labels
(ADR 0031): Vee's threads, the dismissals, the reactions, and which findings
were gone by merge time.

## Decision

`vee analytics pull-requests` reads the last N closed pull requests of one
or more repositories, with the user's token, and counts per group:

- pull requests read, and those with at least one Vee thread;
- Vee's findings on them;
- findings people accepted (fixed by merge time or a thumbs-up) and
  rejected (dismissed or a thumbs-down); a finding that got both counts as
  neither;
- the acted-on rate (accepted and rejected over findings) and the accepted
  rate (accepted over acted on), each with its denominator.

**Grouping.** `--by repository`, the default, names no person. `--by author`
groups by the pull request's author. It is opt-in on each run, and it is the
only place Vee names a person in analytics; `vee analytics aggregate`
keeps ADR 0044's rule.

**No score.** The report states counts and rates, not a ranking or a score
of a person, and says that a rate describes how Vee's findings fared on
that person's pull requests, not the person.

**No server.** As in ADR 0044, the report is computed on demand from the
hosts and stored nowhere. JSON follows `pull-request-analytics-v1`.

## Consequences

- Teams can see where Vee's findings help and where they are ignored, per
  repository and, when they choose, per author.
- A person's grouping can be misread as their performance. The opt-in flag,
  the absence of any ranking, and the wording of the report limit that,
  but cannot prevent it.
- Counts cover Vee's threads only, so repositories that do not publish
  threads show none.
