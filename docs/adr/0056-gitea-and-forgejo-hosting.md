# ADR 0056: Gitea and Forgejo hosting

- **Status:** Accepted
- **Date:** 2026-12-06

## Context

Teams that host their own Git service often run Gitea or its fork Forgejo.
Hosted reviewers support it; Vee supports GitHub, GitLab, Bitbucket Cloud
and Data Center, Azure DevOps and Gerrit, but not Gitea. Gitea's API
(`/api/v1/`) is close to GitHub's REST API, but not the same: it has no
check runs, no API to resolve a conversation, and signs webhooks with a
bare hex HMAC.

## Decision

**One provider, `gitea`, for Gitea 1.20 or later and Forgejo.** A
repository is `owner/repo`; the server is named by `--host` and, under a
context path, `--api-base https://HOST/PATH/`. The token, in `GITEA_TOKEN`,
is sent as `Authorization: token …`, and only to a host the person running
Vee names (`--host`, `--api-base` or `VEE_HOSTING_HOSTS`), as for every
self-hosted provider.

**Context.** The pull request's base and head commits make its revision.
Files come from `pulls/{n}/files` and their patches from the raw
`pulls/{n}.diff`, both bounded.

**Publication.**

- A commit status per check name on the head commit (`context`: the
  check name). A neutral result is `warning`, never `success`.
- One summary comment, edited in place on republish.
- Inline comments as one `COMMENT` review per publication, holding only
  new findings. A finding Vee already commented on is edited in place
  through the issue comment API, found again by its fingerprint marker in
  Vee's own comments.
- Gitea's API cannot resolve a conversation. A fixed finding's comment is
  edited to say so, and listed under `resolution_refused`.

**Approval.** `publish --approval` submits an `APPROVED` review at the
checked head commit. Withdrawing dismisses Vee's own approval, which needs
a token whose user may dismiss reviews (a repository administrator); a
refusal is reported, not ignored.

**Review issues.** `pr-issues` reads the pull request's comments and its
reviews' inline comments, untrusted and never gate evidence.

**Webhooks.** `webhook-serve --provider gitea` verifies
`X-Gitea-Signature` (or Forgejo's `X-Forgejo-Signature`), a hex
HMAC-SHA256 of the raw body, with `VEE_GITEA_WEBHOOK_SECRET`, at
`/api/webhooks/gitea`. `opened`, `reopened` and `synchronized` pull request
events trigger a review.

## Consequences

- Self-hosted Gitea and Forgejo teams get the same pull request flow as
  the other hosts.
- Resolution is manual on Gitea; Vee says which comments it could not
  resolve.
- Real-server acceptance is the owner's; the adapter is covered by HTTP
  fixture tests.
