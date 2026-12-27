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

## Consequences

- The default review shows fewer restatements: 10 of the 38 judged duplicates on the measured data.
- The threshold was chosen on the same data it was measured on, and its margin is thin: at 35% shared wording, one pair of distinct real findings would already merge. New judged reviews should be measured again before the threshold moves.
- The measurement is `crates/vee-core/tests/measure_grouping.rs`, an ignored test that reads saved, judged reviews from `VEE_JUDGED_REVIEWS` and prints counts only.
- Clarification of 2026-12-27: a finding taken over from an earlier review keeps its identity, also when a new one at the same place is more severe.
- A repository that wants the former behavior sets `review.finding_grouping: fingerprint`.
