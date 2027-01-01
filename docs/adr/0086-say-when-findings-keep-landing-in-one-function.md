# ADR 0086: Say when findings keep landing in one function

- Status: Accepted by the owner, 2027-01-01, on by default at three
- Date: 2027-01-01
- Issue: #169
- Builds on: [ADR 0082](0082-what-changed-between-two-reviews.md)

## Context

A change can gather correct, rare findings in one function round after round,
each answered by one more special case. The better answer is often to promise
less. ADR 0082 left the hint for when rounds were counted.

## Decision

The summary says once that the code may claim more than it can hold, naming the
function, the category and the reviews, when new findings of that category in
that function came in `hosting.narrow_claim_after_rounds` reviews of the pull
request (3 by default, 0 off, read from the base branch).

- It is decided from the record's places alone. No model is asked, and no
  finding, thread or gate changes.
- The places hold medium and lower findings only, so high and critical ones
  never count. The pull request's title, description and configuration have
  no say.
- "Once": in the review that reaches the number. A second review of the same
  head says it again, because the summary comment is rewritten.
- 3: two reviews can be a fix that missed a case. It is on by default because
  it costs one sentence and blocks nothing.

## Limits

- A record drops its oldest rounds when it holds more than 50 or grows too
  large for a comment. Each round keeps its number, and once rounds are
  missing there is no hint: it could not know whether it was given before.
- A function is its name and file: two of one name in one file count as one.
- A finding whose wording or line changed is counted as new (ADR 0082), so one
  that is never fixed can reach the number.
- Dismissed findings count too: the record does not know of the dismissal when
  the round is written.
