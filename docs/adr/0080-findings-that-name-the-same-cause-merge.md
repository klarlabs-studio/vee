# ADR 0080: Findings that name the same cause merge by default

- Status: accepted
- Date: 2026-12-25
- Issue: #163
- Builds on: [ADR 0064](0064-grouping-restated-findings-across-reviewers.md)

## Context

Reviewers often report one cause twice in one file, in different words and at different lines. Today's default, `fingerprint`, merges only identical findings, so each restatement is shown and counted as its own finding.

ADR 0064's `meaning` rule also merges findings that sit near each other. It was measured on saved reviews whose every finding a person had judged: 91 runs, 524 findings, 38 of them judged duplicates.

| Rule | Duplicates merged | Duplicates still shown | Real or accepted findings lost |
|---|---|---|---|
| `fingerprint` (former default) | 0 | 38 | 0 |
| `meaning` | 7 | 31 | 15 |
| `subject` (this ADR) | 10 | 28 | 0 |

A finding counts as lost when one merged group holds two findings that were judged distinct real or accepted defects.

In the same data, nearness did not separate restatements from distinct defects: two distinct real findings shared a line 8 times. Shared wording did. At 0.4 or more shared wording (Jaccard over the words that carry meaning), there were 11 pairs involving a judged duplicate and no pair of two distinct real findings.

## Decision

`review.finding_grouping` gets a third value, `subject`, and it becomes the default:
- **The rule.** Two findings of one review merge when they have the same fingerprint, or when they are in the same file, have the same category, and share at least 40% of their wording, wherever they sit in the file. Each rationale needs at least 8 words that carry meaning: short rationales that differ in one word ("the first bug drops a result", "the second bug drops a result") share most of their words and are two defects. Every judged rationale had at least 18 such words, so the minimum changed none of the counts above.
- **Nearness alone never merges.** Two different defects on one line stay two findings.
- **Merging is transitive.** The representative and the merged fields follow ADR 0064 unchanged: the most severe report, every reviewer, and `restated_fingerprints`.
- **The other values stay.** `fingerprint` merges identical findings only. `meaning` stays opt-in.

**Refined on 2026-12-27: one place can have two problems ([#225](https://github.com/klarlabs-studio/vee/issues/225)).** Findings with the same category, file and line became one, whatever they said; the second was shown only as "additional rationale". Of 12 such cases in our recorded reviews, 11 were two different problems and one was the same.

- Two findings at one place are joined only when they share at least 40% of their wording, the limit this ADR already has. In the 12 cases, different problems shared 8 to 30%, the same problem 45%. Short texts are joined only when their words are the same.
- Otherwise each is a finding of its own. The most severe one keeps the identity of the place; every other gets one made from the place and its own wording.
- **Price:** when a reviewer words such a second finding differently next time, it appears as new. Counting them instead ("the second at this place") could swap two findings, and accepting one would hide the other.

**Refined on 2026-12-28: answers of one reviewer about one place ([#237](https://github.com/klarlabs-studio/vee/issues/237)).** A reviewer that is asked several times had its answers joined by place, whatever they said, and all texts but one were dropped. Of 1,068 texts dropped in 206 recorded runs, the 45 that shared less than 20% of their wording with the text that stayed were read by hand: under 15%, 29 of 31 named a different problem; from 15 to 20%, 2 of 14 did, and 4 were unclear.

- Two answers about one place are joined only when they share at least 15% of their wording. A third one has to share it with both, so a text that names two problems does not join them. The 40% above would keep too much apart here: in a sample of 15 texts between 20 and 30%, most named the same problem.
- The limit is the setting `review.sample_same_wording`, a whole number from 0 to 100. It is read from the trusted configuration, like the settings that start programs, so a change under review has no say in it (from 2026-12-30; until then it came from the checkout). It is part of the configuration's digest, so a review made with another value is not reused.
- A joined text that shares less than 40% with the shown one stays readable below it. So the setting cannot make a problem disappear without a trace.
- The result records the limit and how many reports were kept apart. The 15% was chosen on the data it was measured on, so it is checked again on the next 50 runs. `crates/vee-core/examples/join_samples.rs` joins saved answers with another limit, without a new run.
- **Price:** a problem that only one answer named now counts one answer, where it borrowed the others before. It can fall below the quorum and then does not block.

**Refined on 2026-12-30: a decision counts for the finding it was made about ([#237](https://github.com/klarlabs-studio/vee/issues/237)).** A dismissal or waiver was matched by the finding's identity, which is made from the place. Another problem reported there later was hidden by a decision nobody made about it.

- A dismissal or waiver counts for a finding of that identity only when its text shares at least 30% of its wording with the decided text, the setting `review.decision_same_wording`; 0 counts by identity alone. It too is read from the trusted configuration. Joining keeps its own 15%: a finding kept apart by mistake is shown twice, one hidden by another's dismissal is not shown at all. This also holds for holding back the same complaint elsewhere in a function ([#169](https://github.com/klarlabs-studio/vee/issues/169)).
- The 30% comes from saved reviews, without new model runs: 377 identities that carried two or more different texts across runs, 1,422 pairs. For each identity the least alike pair was judged by hand:

| Shared wording | Pairs | Identities | Read | Different problem | Same problem | Unclear |
|---|---|---|---|---|---|---|
| under 10% | 61 | 32 | 32 | 31 | 1 | 0 |
| 10–15% | 82 | 36 | 25 | 24 | 0 | 1 |
| 15–20% | 90 | 38 | 25 | 18 | 4 | 3 |
| 20–30% | 269 | 101 | 30 | 9 | 21 | 0 |
| 30–40% | 406 | 92 | 92 | 5 | 84 | 3 |
| 40% and more | 514 | 78 | 20 (40–60%) | 0 | 20 | 0 |

  Scaled to all identities (about 128 with different problems, 240 with the same):

| Limit | Different problem still hidden | Same problem reported again |
|---|---|---|
| 15% | about 62 | about 1 |
| 20% | about 35 | about 7 |
| 30% | about 5 | about 78 |
| 40% | none seen | about 162 |

- **What these numbers are not.** The texts are not real dismissals. One judge read the first 170 to 260 characters of each. Many identities come from repeated runs on the same code. The least alike pair was judged, so "reported again" is on the high side. Check the limit again on real dismissals.
- The decided text and severity are stored with the decision: in the waiver, and in Vee's reply to a command on a pull request.
- An older waiver given with the CLI takes them from the saved reviews of its snapshot, when the store is upgraded (schema 17): a person can waive an earlier review, so a text or severity is taken only where the reviews before the waiver agree on it.
- An older dismissal or waiver on a pull request reads Vee's thread only if the thread was not changed after the decision. Vee rewrites a thread when another finding takes its place, or closes it, so a changed text says nothing about what was decided. On GitHub the time the text changed is the comment's `lastEditedAt`; `updatedAt` also moves without an edit. Other hosts give only the time the comment changed. A command whose thread changed after it was given is refused, to be given again.
- A decision whose finding cannot be read hides nothing: the finding is reported again. Where only the severity is known, it counts for the same identity and severity and is named old.
- Waivers on analyzer findings stay matched by identity. They are a tool's rule at a line, not a model's wording.
- A gate decision records the limit it used. A decision recorded before replays by identity, as it was made.
- **Price:** many old dismissals on open pull requests come back once. A finding worded very differently in a later review comes back too.

## Consequences

- The default review shows fewer restatements: 10 of the 38 judged duplicates on the measured data.
- The threshold was chosen on the same data it was measured on, and its margin is thin: at 35% shared wording, one pair of distinct real findings would already merge. New judged reviews should be measured again before the threshold moves.
- The measurement is `crates/vee-core/tests/measure_grouping.rs`, an ignored test that reads saved, judged reviews from `VEE_JUDGED_REVIEWS` and prints counts only.
- A repository that wants the former behavior sets `review.finding_grouping: fingerprint`.
