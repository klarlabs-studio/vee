# ADR 0070: Reviews in Bitbucket Pipelines

- **Status:** Proposed
- **Date:** 2026-12-13

## Context

On GitHub and GitLab, `vee ci run` reviews each pull request in the team's
CI (ADR 0019). On Bitbucket Cloud, Vee could publish a saved review with
`vee hosting publish`. It could also review on webhooks through a server
the team runs. But it had no CI integration. The 2026-12-13 feature audit
ranks this third among the gaps that lose evaluations: enterprise
evaluations on Bitbucket fail on setup.

Bitbucket Pipelines differs from the other two systems in three ways:
- A `pull-requests` pipeline builds the pull request merged into its
  destination, not the pull request's head.
- `BITBUCKET_PR_DESTINATION_COMMIT` is a short hash.
- Pipelines clone 50 commits by default.

## Decision

- **Detection.** `vee ci run` recognizes Bitbucket Pipelines by
  `BITBUCKET_BUILD_NUMBER`:
  - The pull request comes from `BITBUCKET_PR_ID`,
    `BITBUCKET_REPO_FULL_NAME`, `BITBUCKET_COMMIT` (the head) and
    `BITBUCKET_PR_DESTINATION_COMMIT` (the base).
  - A branch pipeline is refused with a pointer to `pull-requests`.
  - The credential is `BB_TOKEN`, as for `vee hosting publish`.
- **Base and head.** The short destination hash is resolved in the clone,
  and a clone without it is refused with a pointer to
  `clone: depth: full`. Like everywhere else, the checkout must be the
  head. The generated step checks out `$BITBUCKET_COMMIT` first.
- **Publication.** The existing Bitbucket adapter publishes a build status
  and inline comments, and resolves Vee's comments on fixed findings.
- **Setup.** `vee init --ci bitbucket` writes `bitbucket-pipelines.yml`. It
  never overwrites an existing file; the guide shows the step to copy in.
  The step uses Atlassian's default image and installs the release with
  its checksum, as the GitHub Action does.
- **Fixtures.** `VEE_BITBUCKET_API_URL` points `vee ci run` at another API,
  for tests and for a proxy. Credentials still go only to a host the
  operator names (`VEE_HOSTING_HOSTS`).

## Consequences

- Teams on Bitbucket Cloud get a review on every pull request with one
  file and two secured variables.
- Without a conversation provider for Bitbucket, the following are not
  available there yet: Vee's summary comment and the incremental record it
  carries, dismissals and waivers from comments, labels, approval from CI
  and comment commands. Each push reviews the whole change. A Bitbucket
  conversation provider is the next step, and it also enables comment
  commands (audit item E9).
- Bitbucket Data Center has no Pipelines. Its webhook server stays the way
  to review there (ADR 0047).
