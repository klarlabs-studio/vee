# ADR 0083: Reuse a local review of the same content

- Status: Accepted by the owner, 2026-12-27
- Date: 2026-12-26
- Builds on: [ADR 0022](0022-incremental-review-after-a-push.md), [ADR 0036](0036-carry-findings-on-unchanged-hunks.md), [ADR 0043](0043-review-once-reuse-in-ci.md)

## Context

On a pull request, Vee sends a file to the model again only when its change differs from the last review. A local review does not do that. It has only the cache of identical requests, and a request names its snapshot, so the same diff was paid for again after a new commit message or a rebase. Providers called directly over an API have no such cache at all.

That matters when a gate runs `vee review` before each push.

## Decision

**1. A local review builds on the saved reviews.** `vee review`, the pre-push hook and the agent's Stop hook look through the latest 50 reviews in the store, and use the carrying that pull requests use. A changed file is not sent again when its content is the same before *and* after the change. In a file whose base is the same, unchanged hunks keep their findings. The newest review that covers every file is taken, else the one that covers the most.

**2. What makes it another review:** another effective configuration (policy, model, provider version, effort, reviewer instructions), other repository standards, or another version of Vee. The version is saved with the review and compared here. It is not part of the configuration digest, because gate decisions and waivers are bound to that, and an update would end them all. The same rule now holds for the records on pull requests.

**3. The base may move.** After a rebase, the review still counts when the changed files are the same on both sides. The output then names the base it was reviewed against, says that the base has moved, and counts the other files that changed.

**4. A reused review never looks like a new one.** The output says when and by which Vee the model was asked, and that there is no new cost. A reuse of a reuse names the review that asked the model. `model_runs` is 0, and no tokens are counted.

**5. No reuse where a reviewer looks outside the repository.** Documentation pages, MCP servers and web search can say something else today, and no file of the change would show it. Such a review runs in full.

**6. `--full` reviews everything again.**

## Consequences

- A second push pays only for the files that changed.
- **A problem that only the moved base causes is missed.** Example: the change calls a function, and another change on the base gives it a new meaning. The files of the change are the same, so no reviewer looks again. Without this, each rebase would cost a new review. Tests still run on the new base, and `--full` is there for a change where it matters.
- A model's answer varies, and running the same review again no longer gives another sample. `--full` or a higher effort does.
- The configuration digest holds the digest of a provider's key. A new key, also a short-lived token such as Vertex AI's, therefore means a new review.
- The first review after an update of Vee covers the whole change.
- The MCP tools and the steward review as before.

## Alternatives

- **Take the commit out of the request, so that the cache matches.** It would help only when the whole request is the same, and still not for API providers.
- **Compare the diff alone.** The same diff on another version of the file can mean something else.
