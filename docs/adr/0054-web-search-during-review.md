# ADR 0054: Web search during review, opt-in and cited

- **Status:** Accepted
- **Date:** 2026-12-06
- **Supersedes:** the roadmap's "Not planned" note on web search during
  review, for an opt-in reviewer setting.

## Context

A reviewer sometimes needs facts the repository does not hold: whether an
API is deprecated, what a library version changed, whether a function has
a known vulnerability. Hosted reviewers search the web for these. Vee's
reviewers see only the change, its context and the repository.

Searching sends text derived from the change to a search service. That
must never happen by default, and a finding that rests on a web page must
say which one, so a person can check it.

## Decision

**Opt-in per reviewer.** `web_search: true` on a reviewer in `.vee.yaml`
turns it on; the default is off. The setting is part of the reviewer's
configuration, so it is in the configuration digest and a gate check
reproduces it.

**Only providers that search themselves.** Vee adds no search service,
account or key. Web search works with the agent CLIs that bring their own:

- Claude Code: the `WebSearch` and `WebFetch` tools are named in `--tools`
  and `--allowedTools`; every other built-in tool stays off.
- Codex: the `--search` flag.

Any other provider with `web_search: true` is a configuration error, so the
setting never silently does nothing. API providers' server-side search
tools are billed per search and stay later.

**Cited.** Only reviewers with web search are offered `sources` in their
output schema; the others' requests stay as they were. Reviewers with web
search are told to cite, in a finding's `sources`, every web page a
finding relies on. Sources are recorded with the finding: at most five
distinct `https` URLs, each at most 2,048 characters. Anything else is
dropped. Pull request comments list them.

**The gate is unchanged.** A finding with sources blocks or passes like
any other; sources are evidence for people, not an input to the gate.

## Consequences

- Teams that want lookups during review turn them on per reviewer and
  know which provider sends queries where.
- Queries go to the provider's search service, under the provider's terms.
  The guide says so where the setting is described.
- A model can still cite a page that does not support its claim. Sources
  make that checkable; they do not make it true.
