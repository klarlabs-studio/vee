# ADR 0073: Measured correctness instructions, consistency reviewer opt-in

- **Status:** Proposed
- **Date:** 2026-12-13
- **Supersedes in part:** [ADR 0048](0048-consistency-reviewer-by-default.md)
  (the consistency reviewer stays, but `vee init` scaffolds it disabled)

## Context

ADR 0048 made a `consistency` reviewer (three runs, all must agree) a
default next to `correctness`. It measured the gain counting only findings
that met each reviewer's quorum, at `medium` effort.

A new benchmark harness scores what a person sees: every finding Vee
displays, including the below-quorum findings shown as advisory. It also
reruns each configuration live. It used the development half of the same
public 50-PR benchmark (25 PRs; the other 25 are held out, untouched until
a final configuration is chosen). There was one judge for every arm, and
paired case-cluster bootstrap intervals (5,000 resamples). Runs used
Claude through the Claude Code CLI with this machine's effort unset: the
scaffolded `vee init` setup.

The baseline was the same model as one agent with a generic prompt, as
`claude -p` with read-only git tools. It beat every Vee configuration that
`vee init` produced. Five rounds of changes separated where the gap came
from:

| Configuration (24 paired PRs) | F1 | Precision | Recall |
|---|---|---|---|
| Same model, generic prompt, one agent | 0.694 | 0.654 | 0.739 |
| `vee init` default, run 1 | 0.549 | 0.427 | 0.768 |
| `vee init` default, run 2 | 0.526 | 0.413 | 0.725 |
| Default, consistency findings at quorum only (run 1) | 0.613 | 0.568 | 0.667 |
| Correctness only, earlier instructions (runs 1, 2) | 0.667, 0.606 | 0.698, 0.635 | 0.638, 0.580 |
| **Correctness only, new instructions, one run** | **0.657** | **0.648** | **0.667** |
| New instructions, two runs, union | 0.600 | 0.525 | 0.700 |
| New instructions, `review.exploration` on | 0.623 | 0.623 | 0.623 |

Paired differences for the new configuration (correctness, new
instructions, one run, consistency off), 95% intervals:

- **Against the `vee init` default (run 2):**
  - F1 +0.131 [+0.030, +0.222].
  - Precision +0.235 [+0.143, +0.312].
  - Recall −0.058 [−0.154, +0.028], not significant.
  - It shows 3.0 findings per PR instead of 6.9, with one provider call
    instead of four.
- **Against the generic-prompt agent:**
  - F1 −0.037 [−0.114, +0.042].
  - Precision −0.006 [−0.104, +0.083].
  - Recall −0.072 [−0.152, +0.015].
  - None of these differences is significant.
- **Against the earlier correctness instructions alone:**
  - −0.010 to +0.051 across three runs, within run-to-run noise (about
    ±0.06 F1 between repeated runs of one configuration).

What the rounds showed:

- **The consistency reviewer lowered F1 in every round.**
  - Counting its quorum findings only, as ADR 0048 did, it was still
    below correctness alone: 0.613 against 0.667 in one run, 0.565 against
    0.606 in another. Its findings that missed quorum were mostly false
    positives.
  - Next to the earlier correctness instructions, the unanimous findings
    were roughly two true positives to one false positive.
- **Most of the gain is in removing consistency, not in the
  instructions.** The new instructions match the earlier ones within
  noise, and are shorter and closer to how the strongest baseline is
  asked.
- **Sampling trades precision for recall about one for one.** Two
  correctness runs with a union reach the baseline's recall and lose
  precision. Requiring both runs to agree does the reverse. Neither beats
  one run.
- **Reading more of the snapshot (`review.exploration`) lowered recall
  again,** as in ADR 0017.

## Decision

- **`vee init` writes new correctness instructions:** "Report the real
  problems this change introduces: bugs, security issues, data loss or
  corruption, concurrency issues, and API misuse. Report each problem once,
  at the file and line where it is introduced. Do not report style
  preferences or praise." This is the measured text, unchanged.
- **`vee init` scaffolds the `consistency` reviewer with
  `enabled: false`.** Its instructions, `samples: 3`, `sample_quorum: 3` and
  `min_effort: medium` are unchanged, so turning it on gives the
  ADR 0048 setup.
- **Correctness keeps one run** when this machine's effort is unset, as
  before.

## Consequences

**Benefits:**

- About +0.13 F1 and +0.24 precision over the current default on the
  development split, with half the findings shown and a quarter of the
  provider calls.

**Costs and limits:**

- **Recall may drop.** Across two development runs the recall difference
  against the current default was −0.058 (not significant) and −0.101
  (significant). On the held-out half it was −0.033 (−0.121 to +0.048),
  not significant.
- **Existing repositories are unchanged.** `vee init` does not rewrite an
  existing `.vee.yaml` or reviewer instructions. Teams that want the new
  setup edit `.vee/reviewers/correctness.md` and set `enabled: false` on
  `consistency`.
- **Measured on one benchmark, with one model.** The configuration was
  tuned on the development half only. The held-out half (25 PRs, 24
  paired) was then run once with comparisons fixed in advance. Strict F1
  was 0.540 against 0.426 for the current default, +0.114 (+0.036 to
  +0.183), with precision +0.190 (+0.122 to +0.257). That is one live
  run; run-to-run noise on the development half was about ±0.06 F1.
- **The instructions no longer say "Do not edit files or run commands."**
  The sentence was dropped so the shipped text is the measured text. Every
  provider's own review prompt still says it, and the CLI reviewers run
  without built-in tools (Claude Code) or in a read-only sandbox (Codex).
- **One known benchmark loss comes from the gate, not the reviewer.** A
  finding pinned one line off its changed line makes the gate
  `incomplete` (#117). With fewer, more precise findings this is rarer,
  but not gone.
