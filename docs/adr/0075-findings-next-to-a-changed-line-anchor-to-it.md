# ADR 0075: Findings next to a changed line anchor to it

- **Status:** Accepted
- **Date:** 2026-12-17

## Context

A finding can block the gate only when its source evidence is observed on
a changed line. A blocking finding without such evidence leaves the gate
`incomplete`, on the reasoning that Vee cannot tell whether the finding is
about the change.

Reviewers, however, often cite the line next to the one they describe. In
issue #117 a review completed and found a real critical defect, reported
by both samples. The finding cited line 96, the unchanged line above the
changed call on line 97 that it described. Its evidence was classified
`unknown`, and the gate said the complete review was `incomplete`. Four
other findings on changed lines would have blocked on their own. Anything
that treats `incomplete` as "no usable review" lost all of them: CI keyed
on gate status, and the benchmark harness.

## Decision

1. Source evidence for a finding whose line did not change is anchored to
   the nearest changed line at most three lines away, the later one on a
   tie. Three is the context a unified diff shows around a change, so the
   finding lies in that changed line's hunk.
2. The finding keeps the line its reviewer gave. Its evidence is
   `observed` and spans both lines (`start_line` to `end_line`), which
   records that the anchor moved. The evidence identity includes the
   anchor, so it never collides with evidence for the exact line.
3. The gate accepts observed source evidence whose span covers the
   finding's line and ends at most three lines after it starts, the
   widest an anchor can make it. A wider span is not evidence of the finding's line, so
   evidence written by hand or by a faulty adapter cannot reach a finding
   far from any change. The window is one constant in `vee-core`, which
   the evidence builder uses too. Evidence that Vee wrote before this
   change covers a single line, so saved decisions replay unchanged.
4. A blocking finding further than three lines from any changed line still
   leaves the gate `incomplete`, as before.

## Consequences

- An off-by-one line no longer turns a complete review with a true
  positive into an incomplete one. The finding blocks as the policy says.
- Text and Markdown output show the span (`path:96-97`), so a reader sees
  the evidence was anchored.
- A finding on unchanged code within three lines of a change can block.
  Such a finding is about code in the change's hunk, which reviewers
  received as part of the change.
- Inline threads still go only to added lines. An anchored finding on an
  unchanged line appears in the summary, as before.

## Alternatives considered

- **Move the finding's line to the changed line.** It would put the inline
  thread on the change, but it rewrites what the reviewer said and moves
  the finding's location and identity between samples and pushes.
- **Demote such findings to non-blocking.** The gate would then decide on
  the remaining blockers. In #117 those blocked anyway, but with no other
  blocker a critical true positive would let the gate pass. That is worse
  than `incomplete`.
- **Treat any finding in a changed file as anchored.** It drops the link
  between a blocking finding and the change, which is why the rule exists.
