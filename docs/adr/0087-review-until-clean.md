# ADR 0087: Review until clean

- Status: Accepted by the owner, 2027-01-01 (first slice built)
- Date: 2027-01-01
- Issue: [#231](https://github.com/klarlabs-studio/vee/issues/231)
- Builds on: [ADR 0036](0036-carry-findings-on-unchanged-hunks.md), [ADR 0079](0079-ask-about-carried-findings.md), [ADR 0083](0083-reuse-a-local-review-of-the-same-content.md), ADR 0086 (rounds of one change)

## Context

A change should go on only when a review of exactly that version finds nothing
more. Today a person keeps track: which version was reviewed, whether each
finding was fixed or judged, and whether something changed afterwards. Vee has
the parts (saved reviews, carried findings, a proof that a finding is fixed,
rounds of a branch, labels on findings, an agent Stop hook) but no one answer.

Two facts shape the design. The one who fixes is usually an agent that can run
any command the person can. And a model does not report the same things twice,
so "the last run said nothing" does not mean that nothing is left.

## Decision

### One question, one answer

`vee clean [COMMIT]` (default: `HEAD`) answers for a commit against its base.
It reads saved reviews, asks no model and changes nothing.

| Exit | Answer | Meaning |
|---|---|---|
| 0 | `clean` | this version was reviewed and nothing is left |
| 1 | `open` | reviewed; findings are left |
| 2 | `not_reviewed` | never reviewed, changed since, or the review does not count |
| 3 | `needs_person` | the loop has stopped; see "When it stops" |

The same answer is available as JSON with a `next` field (`review`, `fix`,
`ask_person`, `done`), so any agent loop or gate can call it. Vee needs no
other tool for it.

### What counts as "this version"

The version is the patch, not the commit ID: for each changed file its status,
mode and hunks (ADR 0036), and the content of a file that has no hunks. A
rebase that leaves every patch the same keeps the answer, which then says that
the base has moved. Anything else is `not_reviewed`, with the files that differ.

A review counts only when it:

- is complete and left no file unreviewed;
- was made with the reviewers, policy and settings of the **base branch**, and
  the same standards and Vee version. A run with fewer reviewers, less effort
  or another profile is useful and does not count.

### What is left

Three rules, in plain words:

- **What a review of exactly this content found, stays.** Where several
  reviews cover the same content, none cancels another, so running again until
  a model says nothing clears nothing. It can be **settled** with a reason, as
  below.
- **A high or critical finding stays while the line it cites does.** A model's
  silence about a new version is no fix. It counts when its file is part of
  the change asked about and that line still stands in the file at that
  commit, whichever commit or branch the review read, so amending, rebasing
  and squashing close nothing. One that names no line counts when its review
  read a version the commit builds on, and stays until it is settled, which no
  local label does. A file that cannot be read means not reviewed.
- **Medium and low findings of earlier versions are closed by silence:** a
  complete review of exactly the new content that does not report them.

Left are findings of medium severity or higher, and any finding that blocks.
Low and info findings are listed and do not keep a change from being clean.
Advisory findings and defects the base already has are listed the same way.

### Settling a finding

Two reasons exist, and both are labels Vee stores already
(`vee findings feedback`): **accepted** (`not_worth_changing`) and **wrong**
(`false_positive`). A settlement holds for a finding with the same identity
that says the same (`review.decision_same_wording`), so it ends when the line
changes. Every answer lists what was settled, why, and whether by a person or
an agent.

**A high or critical finding is never settled by these labels.** It is closed
only by a fix: for an earlier version, the line it cites is gone from the
file; for the content asked about, the content has to change and a
complete review of it no longer reports it. Vee cannot tell whether a person or an agent typed a command:
the source is what the caller declares. So the rule does not depend on it. A
person who disagrees decides outside this loop: in the pull request's thread,
where the host knows who wrote, or by going on without a clean answer. A later
slice can accept a person's signed settlement, with the signers listed on the
base branch as for shared reviews (ADR 0043).

The same holds for the other ways around: waivers, lifecycle status and an
`ask_person` answer do not turn a high or critical finding into `clean`.

### The loop without a person

Vee does not write the fix here. It says what is left, and the agent that made
the change fixes it:

1. `vee clean` says `not_reviewed`: run `vee review`.
2. It says `open`: for each finding, fix it, or settle a medium one with a
   reason. Commit.
3. Ask again.

The agent Stop hook and the pre-push hook can drive this, opt-in with
`hooks.until_clean: true` on the base branch. It replaces the hook's fixed
three blocks with the rules below. Without the setting the hooks behave as now.

### When it stops

The loop ends with `needs_person` when any of these holds. Each names the
findings, so the person sees the disputed points and not the whole history.

- **Rounds:** 5 counting reviews of the change without a clean answer
  (`review.clean.max_rounds`).
- **No progress:** in two rounds in a row, the number of left findings did not
  fall.
- **Disputed:** a finding is reported again although two commits changed its
  place in answer to it, or a settled one comes back as high or critical.
- **Same place:** new findings of one category in one function in three
  reviews (ADR 0086). The answer suggests narrowing the claim.

A stop is not a pass. It ends when a person acts: narrows the change, settles
in the pull request, or decides to go on.

## First slice

`vee clean` for local branches, read-only:

- the version comparison, and which reviews count;
- what is left, with settlements from the existing labels, and the rule for
  high and critical;
- exit codes 0, 1 and 2, as text and JSON.

No model call, no new stored data, no change to any hook or to the gate. It
is useful alone: a gate can call it before a push.

Then, each on its own: the stop rules and exit 3; the hooks; pull requests
(the same answer from Vee's record); a person's signed settlement.

## Limits

- The same line is taken for the same defect: a high finding from another
  branch or an older change stays open where that line stands, also when it
  stands elsewhere in the file, and a wrong one
  blocks every change of the file: it is closed only by changing the cited
  line, and no local label clears it. Signed settlements come before anything
  blocks on this answer. A short line such as
  a closing brace may stand for good.
- What the gate blocked without a reviewer's finding, such as an analyzer's
  result, is open for the content it was blocked on; no label settles it.
- Findings merged in one review and reported singly in another can appear as
  two, one of which a label does not settle.
- A saved review that cannot be read, and could be about the change, keeps the
  answer at not reviewed.
- The store is a file of the user who runs the agent. An agent that edits or
  deletes it can fake or lose history. The answer guards against error and
  against the easy shortcut, not against an adversary on the same account. A
  review in CI remains the check that the change's author does not control.
- "Its line changed" is a weak test: a reformatted line counts, and a fix
  elsewhere needs the reviewer's proof.
- When the loop counts rounds, it counts them from the branch's reflog (ADR 0086). A new branch starts
  again, and entries expire.
- A patch that stays the same can mean something else on a moved base
  (ADR 0083). `--full` is there for that.

## Alternatives

- **The last run found nothing.** Simplest, and wrong: a model leaves things
  out, and running again becomes the way through.
- **The commit ID instead of the patch.** Every rebase would cost a review.
- **Let an agent settle anything and list it.** A list nobody must read does
  not protect a critical finding.
- **Vee fixes and repeats by itself** (as the steward does, ADR 0042). It is a
  second author with its own model cost. The agent that wrote the change has
  the context; the steward can use the same answer later.

## Decided by the owner, 2027-01-01

1. Low findings do not keep a change from being clean.
2. A high or critical finding is closed only by a fix, until signed
   settlements exist.
3. Five rounds at most.

The automatic loop waits until severity is decided well enough (ADR 0085).

## What the first slice does

- The base is `--base`, else the remote's default branch.
- A review is of this content when the patch of its whole change is the patch
  asked about. Reusing reviews, findings and fixes across versions produced
  wrong answers in one place after another, so a changed patch costs a new
  review; only the guard for high and critical findings looks further back.
  A push review covers only what the remote lacks: ask for
  one with `--base`.
- A review counts when it is complete and its configuration digest is the one
  a review would have now, with the effort this machine's setting routed it
  to, and `.vee.yaml` and the instruction files are as on the base. Settings
  that are not the base's count no review and leave no file out. A change to
  them cannot be answered as clean yet; `--effort auto` counts as other
  settings.
- A review that found something and can no longer be read keeps the answer at
  not reviewed.
- The base is said to have a defect only if the base asked about does.
- Waivers and lifecycle status are not read.
