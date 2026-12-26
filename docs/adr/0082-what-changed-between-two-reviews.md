# ADR 0082: Say what changed between two reviews, and count the rounds

- Status: Accepted by the owner, 2026-12-26
- Date: 2026-12-26
- Issue: #169
- Builds on: [ADR 0022](0022-incremental-review-after-a-push.md), [ADR 0036](0036-carry-findings-on-unchanged-hunks.md), [ADR 0079](0079-ask-about-carried-findings.md)

## Context

Each review round costs a push, a CI run and a person's attention. Several changes already try to save rounds: dismissed findings stay away, limits the pull request states are listed apart, and less confident findings can open no thread. Two things are missing:

- A later review does not say which findings are new, fixed or still there. The reader compares by hand.
- Nobody can tell whether those changes saved a round, because nothing counts rounds.

## Decision

**1. One line in the summary, the same numbers in the JSON.**

> Since `1a2b3c4`: 2 new finding(s), 1 fixed, 1 not raised again, 3 still there.

- *New*: the last review did not have the finding.
- *Fixed*: a reviewer showed the fix, and Vee found the quoted line among the changed ones (ADR 0079).
- *Not raised again*: the finding is gone without such a proof. A model's output varies, so calling it fixed would be a guess.
- *Still there*: both reviews have it.

Several reviewers' findings at one line are shown as one, and count as one. The line is left out for the first review, a second review of the same head, and an incomplete review: a reviewer that failed says nothing by being silent. An incomplete review also leaves no record, so the next one is compared with the last complete review.

**2. For reading only.** The numbers and the rounds never block, approve, close a thread or change a severity. No model is asked for them.

**3. The record counts rounds.** Vee's record on the pull request gains `rounds`: for each reviewed head, how many findings were new and, for those of medium or lower severity, the file, the function and the category. It keeps no rationale, no source and no line. High and critical findings are counted, but their places are not kept, because a later hint about repeated findings (see below) must not be about them.

**4. The record is public on a public pull request.** It is an encoded, hidden part of a comment, and encoding is not protection: anyone who can read the pull request can read it. The findings themselves are already in it. New is that places from earlier reviews stay readable after their findings are gone.

**5. Every text in a round is neutralized before it is stored:** the file, the function and the category. The first two come from the pull request and the third from a model. Each is one line of at most 200 characters, cannot mention anyone or run a command, and cannot end the record. Whoever shows them later still puts them in a code span.

**6. Limits.** A record keeps at most 50 rounds, and 50 places in each. When the record is too large for a comment, the oldest rounds go first, before anything the next review builds on. A record of an earlier Vee has no rounds; counting starts with the first review of this version, and an earlier Vee that writes the record again drops them.

## Limits of the comparison

Vee recognizes a finding by its category, its file and the text of the line it names. When one of these changes, the same finding counts as one new and one not raised again. The guide says so next to the line. This is the reason for point 2.

## Not part of this decision

- **Reporting rounds** in `vee analytics pull-requests` follows as its own change.
- **A hint to narrow a claim** when one function gets new findings again and again. It is built only when the counted rounds show that this happens often enough.

## Alternatives

- **Call every finding that is gone fixed.** Shorter, and wrong whenever a model leaves out what it reported before.
- **Keep the severity and the text of old findings in the rounds.** More to analyze, but it would keep findings readable that no longer apply.
