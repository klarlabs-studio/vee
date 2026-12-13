# ADR 0066: Reviewing pull requests from forks

- **Status:** Proposed
- **Date:** 2026-12-13

## Context

Vee's GitHub workflow runs on `pull_request` and skips pull requests from
forks, because GitHub gives those runs no secrets and Vee needs the model
key. Open-source maintainers therefore cannot use Vee on contributors' pull
requests, which the 2026-12-13 feature audit ranks as the second gap that
loses evaluations.

The usual way to give a fork's pull request secrets is `pull_request_target`.
It runs the base branch's workflow, with secrets and a write token. It is
also the classic "pwn request": a job that checks out the fork's code and
then builds, tests or installs it runs the contributor's code with those
secrets.

Under `pull_request`, `vee ci run` reads `.vee.yaml`, reviewer instructions,
policy and verification profiles from the checkout, which is the pull
request's head. For a contributor's change that is the contributor's
configuration: a fork could name its own provider executable, weaken its
policy, or add a verification command. Repository standards already come
from the base (ADR 0028), and a protected policy can only tighten (ADR
0003), but the rest of the configuration does not.

## Decision

`vee init --ci github --forks` writes a workflow that reviews every pull
request, from forks too, on `pull_request_target`. `vee ci run` reviews a
`pull_request_target` event in a fork-safe mode:

- **The checkout is the base.** The workflow checks out the base branch, as
  `pull_request_target` does by default, and fetches only the pull
  request's commits (`refs/pull/N/head`), without checking them out. Vee
  refuses to run when the checkout is the pull request's head, and says how
  to fetch the head when its commit is missing.
- **Configuration comes from the base.** `.vee.yaml`, reviewer
  instructions, policy, policy packs, standards and review signers are read
  from the checkout, which is the base branch. A pull request cannot change
  how it is reviewed.
- **The change comes from Git objects.** The review's snapshot is the
  commit range from the merge base of the base and the head to the head.
  Vee reads it from the object database. The fork's files are never
  written to disk.
- **Nothing from the fork runs:**
  - Only HTTP providers may review: `openai_compatible` and
    `ollama_native`. Agent CLIs, which have tools, and generic `cli`
    providers are refused.
  - Reviewers with MCP servers are refused.
  - Verification profiles are not run. A policy that requires them leaves
    the gate incomplete, which never counts as a pass (ADR 0010).
  - Language servers are not started, so impact analysis falls back to
    syntax and names, and says so.
  - `@vee fix` and `@vee steward` already refuse forks.
- **A refusal fails closed.** A configuration that needs any of the above
  stops the run as a configuration error (exit 3), before any model call.

Same-repository pull requests that run under this workflow get the same
treatment. That is stricter than the `pull_request` workflow, and it is the
point: one workflow, one rule.

## Consequences

- Maintainers can review contributors' pull requests with their own key,
  and nothing a contributor writes runs on their runner or reaches their
  configuration.
- A fork's pull request still decides what the model reads. Prompt
  injection in a diff can sway findings, as on any pull request. It cannot
  change the gate's policy or run code.
- Teams that need verifications or agent CLIs on every pull request keep
  the `pull_request` workflow for same-repository pull requests. Their
  forks remain unreviewed.
- Each review of a fork costs the maintainer's model tokens, one review per
  push. GitHub does not ask a maintainer to approve `pull_request_target`
  runs the way it can for `pull_request` runs from first-time contributors.
  A maintainer who wants that gate can add a label condition to the job.
