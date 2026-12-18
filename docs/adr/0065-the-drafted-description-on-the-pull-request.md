# ADR 0065: The drafted description on the pull request

- **Status:** Proposed
- **Date:** 2026-12-13

## Context

ADR 0032 drafts a pull request description and folds it into Vee's summary
comment, with `--describe`, which is off by default. Every competitor in the
2026-12-13 feature audit (Qodo, PR-Agent, CodeRabbit, Greptile, Augment,
Cubic, Bugbot, Graphite, Copilot) puts a summary or description on the pull
request, and most write it into the description itself. On a default Vee
install, nothing of the kind appears. The audit ranks this fifth of the
table-stakes gaps, because it is the most visible sign that a review ran.

Writing into the description is riskier than writing a comment: the
description is the author's text. A tool that overwrites it, or that keeps
rewriting it while the author edits, loses trust fast.

## Decision

`vee ci run --describe` takes where the description goes: `comment` (what
`--describe` alone means, ADR 0032), `body` or `off`. The Action input
`describe` and GitLab's `VEE_DESCRIBE` take the same values, and `true`
still means `comment`.

With `body`, on GitHub and GitLab:
- **Vee owns only a marked section.** It lies between
  `<!-- vee:description:start head=<oid> -->` and
  `<!-- vee:description:end -->`. The first time, it goes after the
  author's text. Afterwards only the text between the markers changes.
  Everything outside them is kept byte for byte.
- **Once per head.** The start marker names the head it was drafted for. A
  run on the same head changes nothing and makes no model call.
- **The author can opt out.** With `<!-- vee:description:off -->` in the
  description outside Vee's section, or markers that are not one ordered
  pair, Vee leaves the description alone and says so. Vee's footer quotes
  the marker in a code span, so readers can copy it.
- **Concurrent edits are kept.** Drafting takes a while, so Vee reads the
  description again after drafting and merges into what it says then.
- **The title only replaces a placeholder:** an empty title, or one such as
  `WIP`, `Draft`, `Update` or `Untitled`. A `Draft:` or `WIP:` prefix is
  kept.
- **Model text is made inert.** The draft follows the diff, which the
  author controls, and the description is where hosts act on text. Without
  changing how the text reads, Vee:
  - neutralizes its own markers, as in ADR 0032;
  - gives every `@` a zero-width space, as Vee's comments do, so nobody
    is notified;
  - splits closing keywords (`Fixes`, `Closes`, `Resolves`, `Implements`
    and their forms) with a zero-width space, so merging closes no issue;
  - puts a zero-width space before a line's leading `/`, so GitLab runs no
    quick action as Vee's account.
  Hosts decode character references before they look for any of these, so
  Vee first decodes them too (`&#99;loses`, `&commat;user`, `&sol;merge`,
  hex, padded, without the semicolon, and nested such as `&amp;#99;`) and
  checks the text a reader sees. `&lt;` and `&gt;` stay escaped. A
  reference nested more than eight deep is not decoded; a zero-width space
  after its `&` keeps any host from decoding it.
  The title gets the same treatment.
- **A superseded run writes nothing.** After drafting, Vee reads the
  pull request again. If its head is no longer the head Vee reviewed, Vee
  leaves the description to the run for the new head.
- **Vee's section is never read back.** Linked context (ADR 0050) reads only
  the author's text.
- **The summary comment keeps the rest of the walkthrough:** risk, topics,
  review time and the graph, without the description.
- **The gate is unaffected.** A failure to read or write the description is
  a warning.

Writing into the description stays opt-in. Neither `vee init --ci` nor the
Action turns it on. Whether new installs should get it by default is the
owner's decision.

Other hosts keep `comment` behaviour. Their conversation providers report
that they cannot read or write the description, and `vee ci run` warns.

## Consequences

- A repository that opts in makes one more model call per pushed head.
- Text that a person writes inside Vee's markers is replaced on the next
  push. The section's footer says so.
- An author who deletes the markers gets a new section on the next push.
  The opt-out marker is the way to stop that.
- Edits made in the moment between Vee's second read and its write can
  still be lost. Hosts offer no conditional update of a description, so
  this window cannot be closed.
