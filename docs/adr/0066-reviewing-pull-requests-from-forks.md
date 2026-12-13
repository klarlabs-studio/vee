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

- **The checkout is exactly the base commit.** The workflow checks out
  `github.event.pull_request.base.sha` and fetches only the pull request's
  commits (`refs/pull/N/head`), without checking them out. Vee refuses to
  run on any other commit. A merge commit (`refs/pull/N/merge`) is a common
  `pull_request_target` checkout, and it would bring the pull request's own
  `.vee.yaml`, for example an `openai_compatible` endpoint that collects the
  model key. Vee also refuses when a tracked file differs from the base,
  or when the base has no committed `.vee.yaml`. It says how to fetch the
  head when the head's commit is missing.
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
- **No approval.** `--approve` and `--approval` are ignored. The author
  may be anyone, and the diff can prompt the model into a clean review.
  The workflow's token can approve pull requests, so an approval here
  would let an outsider approve their own change. The gate's check is
  still published.
- **A token budget per review.** Each reviewer sends one request: effort
  `low`, and one sample and the whole change in one request, replacing any
  configured `samples`, `sample_quorum` or `strategy: focused`, also for
  reviewers with `min_effort`, which effort alone leaves alone. The review may send
  `--fork-input-tokens` input tokens in all (default 60,000), split evenly
  over the enabled reviewers as their `max_input_tokens`. The total is
  hard: a budget that cannot give each enabled reviewer the minimum of
  1,024 stops the run before any model request. A change that does not fit
  makes the review incomplete, which fails the job and publishes no pass.
- **Outsiders wait for a maintainer, per review.** GitHub does not ask
  anyone to approve `pull_request_target` runs.
  - The generated job reviews owners', members' and collaborators' pull
    requests on every push.
  - It reviews anyone else's once, on the event that adds the `vee:review`
    label (which needs triage access), and removes the label first. A
    label that stayed on would let the fork's later pushes spend the key
    without a person looking.
  - Other labels start no review.
  - A GitHub environment with required reviewers is the stricter
    alternative.
- **One review at a time.** A concurrency group per pull request cancels a
  review still running when a newer push or label arrives.
- **Only the default branch.** A fork may open its pull request against any
  branch. That branch's `.vee.yaml` and workflow would then apply, perhaps
  an older one. The generated job reviews only pull requests into the
  default branch.
- **No description** is drafted (ADR 0065). It would be a model request
  outside the budget.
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
- An outsider's pull request costs at most one token budget per
  maintainer label. Output tokens are bounded by the model, not by Vee.
- GitHub reports members with private membership as `CONTRIBUTOR`, so
  their pull requests wait for the label too.
- A large pull request from a fork is not reviewed until it is split or
  the budget is raised.
- `--labels` still applies. A `vee:gate:pass` label on a fork is as
  trustworthy as the gate's check, and so is any automation that reads it.
