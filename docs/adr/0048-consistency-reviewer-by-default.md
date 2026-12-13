# ADR 0048: A consistency reviewer by default

- **Status:** Accepted; superseded in part by [ADR 0073](0073-correctness-instructions-and-opt-in-consistency.md) (scaffolded disabled)
- **Date:** 2026-12-01

## Context

`vee init` scaffolds one blocking reviewer, `correctness`. On the public
benchmark it misses a recurring class of defect: a copied block that still
uses the original variable, a caller not updated after a signature change, a
comment or message that says something the code does not do, and misspelled
keys and strings. These are cheap to find line by line and are a large share
of the defects people record.

A second reviewer that only looks for these was measured on all 50
pull requests, with Opus and the same correctness results in both arms.
Only findings that met each reviewer's quorum were counted:

| Setup | Precision | Recall | F1 | Findings |
|---|---|---|---|---|
| correctness, 3 runs, 2 must agree | 63.4% | 51.1% | 56.6 | 117 |
| + consistency, 3 runs, all 3 must agree | 64.0% | 59.7% | 61.8 | 218 |

A paired bootstrap (5,000 resamples) put the gain at +5.2 F1, 95% interval
+1.9 to +8.7. The consistency reviewer found real defects that correctness
missed on 11 pull requests across four of the five projects. Without the
five pull requests used to write its instructions, the gain was +5.0.

A security reviewer measured the same way on 18 pull requests reported 5
findings, found nothing the other two missed, and left every score
unchanged. It is not shipped as a default.

Two things in the existing configuration would have undone the measured
setup:
- **An effort override replaces sampling.** `vee review --effort medium`
  set every reviewer to three runs with a majority quorum, so the
  consistency reviewer would block on two of three runs instead of three.
- **Low effort means one run.** One run with no agreement lets every
  finding block. Unanimity is what keeps this reviewer's precision up.

## Decision

- **`vee init` scaffolds an enabled, blocking `consistency` reviewer** with
  `samples: 3`, `sample_quorum: 3` and the measured instructions in
  `.vee/reviewers/consistency.md`. It is not a required reviewer, so a
  repository that disables it still passes the gate.
- **A reviewer may set `min_effort`.** When this machine's effort
  (`vee init --effort`) or `vee review --effort` is below it, the reviewer
  is skipped. At or above it, the effort setting leaves the reviewer's own
  `samples` and `sample_quorum` alone. The scaffold sets
  `min_effort: medium`.
- **Unset, nothing changes.** Without `min_effort`, every effort setting
  applies as before, and the field is left out of the configuration, so
  existing configurations keep their digest.

## Consequences

**Benefits:**
- About five points of F1 on the benchmark for new repositories, with
  higher precision as well as recall.
- `low` effort stays one correctness run, for iterating on a change.

**Costs and limits:**
- **Twice the provider calls at `medium`.** Correctness and consistency run
  three times each. At `high`, correctness runs five times and consistency
  stays at three.
- **About twice the findings shown.** Findings below the quorum are shown
  as advisory.
- **Existing repositories are unchanged.** `vee init` does not rewrite a
  repository's `.vee.yaml`; teams add the reviewer themselves.
- **Measured once, on one benchmark, with one model.** The instructions
  were written after a five-PR pilot on the same benchmark.
