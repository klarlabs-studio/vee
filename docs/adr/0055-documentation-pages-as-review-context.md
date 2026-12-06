# ADR 0055: Documentation pages as review context

- **Status:** Accepted
- **Date:** 2026-12-06

## Context

The intent behind a change often lives outside the repository: a design
note, a runbook, an architecture decision in Confluence or Notion. Hosted
reviewers connect to these and read the pages a team points them at. Vee
reads work items (ADR 0033) and linked pull requests (ADR 0050), but no
documentation.

## Decision

**Named pages only.** `vee review --context-page URL`, up to five, reads
each page once and sends its text to reviewers. Vee does not crawl or
search a space.

**Configured sources.** `.vee.yaml` names them under `documentation`:

- `confluence`: the site's host, and optionally its API base and the
  variables holding the token (`CONFLUENCE_API_TOKEN`) and, for Confluence
  Cloud, the account email. With an email Vee reads the Cloud v2 pages API
  with basic authentication; without one, the Data Center content API with
  a personal access token.
- `notion`: the variable holding an integration token (`NOTION_TOKEN`).
  Vee reads the page and its first 100 blocks from `api.notion.com`.
- `figma`: the variable holding a personal access token (`FIGMA_TOKEN`).
  A Figma link must name a frame (`node-id`); a whole file is too large to
  be context. Vee reads that node from `api.figma.com` and keeps one line
  per frame, group, component, instance or section (its type and name) and
  per text layer (its name and words), depth first, at most 5,000. Shapes
  and pixels are left out, so a design reviewer can check copy and
  structure, not visual detail (amended 2026-12-06).

**Credentials stay where they belong.** `.vee.yaml` is shared, so it may
only name allowlisted variables (`CONFLUENCE_API_TOKEN`,
`CONFLUENCE_EMAIL`, `NOTION_TOKEN`, `FIGMA_TOKEN` or a `VEE_` variable). A Confluence URL
on any other host than the configured site is refused before a request is
made. Anyone can create an Atlassian site, so, as for Jira (ADR 0033),
Vee sends a Confluence token only once the person running Vee lists the
site, and any other API host, in `VEE_HOSTING_HOSTS`. Notion's token only
goes to `https://api.notion.com/`, Figma's only to
`https://api.figma.com/`. Offline mode refuses `--context-page`.

**Untrusted and bounded.** Page text is kept as plain text, at most 64 KiB
per page and 16 KiB per page in a reviewer request, marked
`untrusted_documentation_context`. The review records each page's URL,
title, provider and digest under `documentation_context`. A page that
cannot be read fails the review: one someone asked for is not silently
left out.

**The gate is unchanged.** Pages are context; findings still rest on the
change.

## Consequences

- Reviewers can check a change against the design or runbook it should
  follow.
- Pages are read at review time; a later edit to a page is a different
  digest, not a stale review.
- Real-account acceptance against Confluence, Notion and Figma is the owner's;
  the adapters are covered by HTTP fixture tests.
