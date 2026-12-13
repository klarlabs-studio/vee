# ADR 0064: Grouping restated findings across reviewers

- **Status:** Proposed
- **Date:** 2026-12-13

## Context

A review merges its reviewers' findings by fingerprint only. Findings that
describe the same defect in different words therefore stay separate, in two
ways:
- **Within one run.** A reviewer reports one defect several times, anchored
  to the declaration, the use and the caller.
- **Across reviewers.** `correctness` and `consistency` both report the same
  defect, each in its own words.

On the development split (25 pull requests) of the public offline
code-review benchmark, Vee's shipped defaults (correctness, and consistency
with three samples) reported 7.1 findings per pull request. 36% of them
restated another finding of the same review, as judged by the benchmark's
own deduplication step. A bare Claude CLI agent with a generic prompt,
reviewing the same commits, reported 3.5. Its rate was 5%. Both found the
same known defects, so the restatements cost Vee precision and bought it
nothing.

## Decision

A repository may set `review.finding_grouping: meaning`; the default stays
`fingerprint`. With `meaning`, after fingerprint deduplication, findings of
one review are merged when they restate one defect, whichever reviewer or
sample reported them:
- **The rule is ADR 0046's,** unchanged, applied across the whole review:
  - The findings are in the same file.
  - Either they are at most 3 lines apart, unless both category and wording
    differ.
  - Or they are at most 30 lines apart, with the same category and at least
    50% shared wording.
- **Restatement is transitive.** Findings linked through a chain of
  restatements form one group.
- **The representative** is located first, then the most severe, then the
  most confident. It keeps its own rationale and takes the union of
  reviewers, evidence, rule attributions and sources.
- **Advisory and agreement.** The merged finding is advisory only while
  every member is. It takes the sample agreement of its best member, or
  none when any member is unsampled. So a group blocks whenever one of its
  members would have.
- **Merged fingerprints** are recorded on the representative in
  `restated_fingerprints`. The gate maps a blocking report to the visible
  finding that absorbed it, so blocking findings stay visible.
- **The gate is unchanged.** It still decides on every reviewer's own
  reports (`policy_findings`). Grouping changes only the list people read.

Like ADR 0046, it is deterministic and costs no model call. When unset, the
field is left out of the configuration, so existing configurations keep
their digest.

## Evidence

Offline, on the same development split: the 24 recorded Vee reviews were
passed through this grouping (cargo example `group_restatements`, which runs
the same code). They were then re-judged by the same judge as before. That
judge's per-tool ranking agreed with the benchmark's published judges at a
Spearman correlation of 0.97.

| | Shipped defaults | With `meaning` | Bare agent |
|---|---|---|---|
| Strict precision | 42.1 | 46.8 | 65.4 |
| Strict recall | 73.9 | 73.9 | 73.9 |
| Strict F1 | 53.7 | 57.3 | 69.4 |
| Findings per PR | 7.1 | 5.2 | 3.5 |

The bare agent's column covers the same 24 pull requests.

- **The change itself:** F1 +3.6 (95% paired bootstrap CI +1.3 to +5.5),
  precision +4.6, recall unchanged on every pull request.
- **Restatements:** the share of findings the benchmark's deduplication
  groups fell from 36% to 14%.
- **Against the bare agent:** Vee remains 12.1 F1 points behind (CI −18.4
  to −5.2). Most of the remaining gap is findings that match no known
  defect, not restatements.

## Consequences

**Benefits:**
- Fewer repeated findings for people to read, with no lost recall on the
  measured split.
- Correctness and consistency can overlap without doubling what is shown.

**Costs and limits:**
- **Wording is lexical, not semantic** (as in ADR 0046). Restatements in
  entirely different words still stay apart, as 14% did here.
- **Distinct defects can merge.** Two defects close together in one file,
  with one category, become one finding. Its rationale shows only the
  representative's, though `restated_fingerprints` names the others.
- **Lifecycle follows the representative.** Finding history follows the
  representative's fingerprint, so a different representative in a later
  review reads as one finding resolved and another new.
- **Opt-in.** It was measured offline on 24 pull requests, one run each,
  and not yet on the held-out split. The default stays `fingerprint` until a
  live rerun, including the held-out split, confirms it.
