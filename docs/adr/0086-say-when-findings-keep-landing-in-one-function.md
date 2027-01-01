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

## Local reviews

Refined on 2027-01-01: our own repeated rounds are local reviews before a push.
`vee review` and the pre-push hook now show the same line about what changed
since the last review, and the same hint.

- **Nothing new is stored.** The rounds are worked out each time from the saved
  reviews and the branch's reflog, and nothing is sent anywhere. The lines are
  printed, not saved with the review.
- **The change** is the branch: the commits its reflog says it pointed at that
  the remote's default branch does not have, without the commit it was created
  at. Without a remote default branch, the base given to the review stands in.
- **A round** is a complete review of other content. A finding is new when no
  earlier round had it, and only findings on files the last review covered are
  called gone: a push is reviewed from what the remote already has.
- **Kept** as long as both are: reviews stay in the local store, and Git drops
  reflog entries after 90 days, 30 for commits no longer on the branch.
- **Settings** come from the default branch's `.vee.yaml`, as in CI.

Not covered: there is no line on the default branch (`main` or `master` when no
remote names one) or on a detached head; a
review made before the branch's first own commit does not count; after reflog
entries expire, the hint can come again. With more than 200 saved reviews, the
hint is off unless the reflog shows that the branch was created after the
oldest one searched was saved. An incomplete review counts nowhere.

## Limits

- On a pull request, an incomplete review's findings are still what the next
  one is compared with, so they are not counted as new later: the hint can
  only come later.
- A record drops its oldest rounds when it holds more than 50 or grows too
  large for a comment. Each round keeps its number, and once rounds are
  missing there is no hint: it could not know whether it was given before.
- A function is its name and file: two of one name in one file count as one.
- A finding whose wording or line changed is counted as new (ADR 0082), so one
  that is never fixed can reach the number.
- Dismissed findings count too: the record does not know of the dismissal when
  the round is written.
