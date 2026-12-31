# ADR 0085: Severity is decided from facts

- **Status:** Accepted (2026-12-31)
- **Date:** 2026-12-31
- **Issues:** [#226](https://github.com/klarlabs-studio/vee/issues/226), [#173](https://github.com/klarlabs-studio/vee/issues/173)

## Context

A reviewer picks a finding's severity from a paragraph of prose. Under today's wording most findings can end up critical; a
reworded description rated nothing critical, because its sentences about who can trigger a defect worked against the sentences
about damage. Prose rules interact in ways nobody can test without model runs.

## Decision

The reviewer answers closed questions about each finding, and code decides the severity.

| Question | Answers |
|---|---|
| `damage`: what is the worst thing that happens? | `data_unrecoverable`: data the user cannot restore is lost or corrupted, and the program keeps no copy. `security`: the defect itself lets someone do or read what they may not. `wrong_result`: a result or action is wrong. `check_passes_wrongly`: a check, scan or gate passes what it should report. `crash_or_no_result`: it crashes, hangs or runs out of memory. `degraded`: something the user relies on works worse or stays unrepaired. `cosmetic`: only a message, a log line, a count or a leftover file is wrong. |
| `when` does it happen? | `normal_use`: with input or state that occurs in ordinary use, with nobody intending it. `chosen_by_outsider`: only when someone outside arranges the input or state. `unusual`: only with a rare input, state or timing that nobody outside arranges. The first that fits. |
| `already_possible`: could the same party do the same harm directly, without this defect (by changing the test, the build script, the workflow or their own settings)? | `yes` or `no`, with one sentence why. `no` when a trusted job runs untrusted content with secrets or write access. |

`evidence` is one short sentence naming the code that shows `damage` and `when`.

The questions are said once, in the review prompt, which is about 400 tokens longer. The published findings schema leaves
`facts` optional; the schema a reviewer is sent requires it. The reviewer still gives a severity, under the wording from
before, which counts only without usable facts.

### The table

| damage | normal_use | chosen_by_outsider | unusual |
|---|---|---|---|
| data_unrecoverable | critical | critical | critical |
| security | critical | critical | high |
| wrong_result | high | high | medium |
| check_passes_wrongly | high | high | medium |
| crash_or_no_result | high | high | medium |
| degraded | medium | medium | medium |
| cosmetic | low | low | low |

The table never gives `info`. Confidence stays separate: how sure Vee is that the finding is true.

**Lost data that cannot be restored is critical, also behind `unusual`.** #226 asks that `critical` need no unusual preconditions.
We choose otherwise for lost data only, because nobody can repair it afterwards.

### `already_possible: yes` hides nothing quietly

It makes a finding at most low, and only when all of this holds:

- The finding's file is a test, a build script or a workflow. Code decides that from the path; the model's answer alone lowers
  nothing. Elsewhere the answer is kept and shown, and the table's severity stands.

- `when` is `chosen_by_outsider` or `unusual`: harm that happens in ordinary use needs no one to do it.
- `damage` is not `check_passes_wrongly`: a check exists to stop the party who could do the harm directly.
- The answer comes with a reason that is not empty. Without one the finding keeps the table's severity.

When it lowers a finding, the finding and the output say so, with the severity it would have had and the reason, so that a person
can disagree: the saved record and JSON (`rating`), the review view and report, `findings show`, the pull request thread and SARIF.
The local web interface does not show it yet.

### What stays as it is

- **Recorded findings** keep their severity. Facts are optional on a finding and are never computed for an old one. Facts are not
  part of a finding's identity, so decisions and waivers still match.
- **`severity_floors`** apply on top of the decided severity and can only raise it.
- **Reviewers that send no facts** (their schema cannot carry them, or the answers are missing or not in the list) keep the severity
  they sent. The finding carries no facts, and the output says the severity is the reviewer's own. An invalid answer never
  invalidates the findings.
- **Old CLIs** read new records, ignore `facts` and show the decided severity. One that writes a record again drops the facts.
  The published finding schemas must list the new field.

### Which files are tests, build scripts or workflows

The list is closed and compares case exactly. A path that is not on it is product code, and so is any path with `..`, `.`, a
backslash, a leading or a doubled slash, and a finding without a path.

| Kind | Paths |
|---|---|
| Test folders | `tests`, `test`, `__tests__`, `testdata`. Below a `src` folder only `src/test` and `__tests__` count. |
| Test files | `*_test.go`, `*.test.*` and `*.spec.*` of TypeScript and JavaScript; `conftest.py` outside every `src` folder |
| Build | `Makefile`, `Dockerfile` and `build.rs` outside every `src` folder, and the root folder `scripts/` |
| Workflows and CI, at the root only | `.github/workflows/`, `.circleci/`, `.buildkite/`, `.gitlab-ci.yml`, `azure-pipelines.yml`, `bitbucket-pipelines.yml`, `Jenkinsfile` |

A `.go` file that does not end in `_test.go` never counts, wherever it lies: in a test folder, in `__tests__` or in
`scripts/`, it is an ordinary package file that may ship.

Below a `src` folder, a file named `build.rs`, `Dockerfile`, `Makefile` or `conftest.py` may be an ordinary part of the
product, so its name alone does not count; in `src/test` or `__tests__` it does, as any file there.

A `src` folder below the root `scripts` folder ends it: what lies there is a program of its own, so product code.

Nothing under `src/main/` counts. Vee cannot see what a release ships: a `build.rs` or a script a package runs on install is
read as a build script. The three test-path helpers in the application crate are not used: they serve ordering and pairing,
disagree with each other and lean towards calling a file a test.

## Where the table can hide a high or critical finding

1. `already_possible: yes` given wrongly in a test, build script or workflow, with a reason that sounds right, for example harm that
   happens by accident although the same person could do it on purpose. The finding then says what it was lowered from.
2. A wrong result, a missed detection or a crash behind `unusual` is medium, which does not block by default.
3. A security breach behind `unusual` is high, not critical.
4. Lost data answered as `wrong_result` because some copy existed for a while.
5. A hang answered as `degraded` instead of `crash_or_no_result`.

## What was measured

Two trials on 31 December 2026, with one model (Claude Sonnet). The expected severity of every case was written down before the
run, by one rater, and no question, rule or rating was changed during a trial. No other provider or model has been measured.

**First trial**, with `already_possible` able to lower a finding in any file:

- 44 recorded findings, the questions only, twice. 22 the table was built on and 22 it was not, picked by a fixed rule.
- Of the 22 new ones, 17 and 15 got exactly the expected severity, and 20 and 21 were at most one step off.
- 38 of the 44 got the same severity both times.
- Critical or high: 28 and 27 of 44, against 31 expected and 18 when the findings were first reported.
- One case expected critical was rated low: a harm that happens by accident, although the same person could do it on purpose.
  That is why the path now decides.
- 8 full reviews: the known defect was found in 7, all 13 findings carried usable answers, and 12 were rated high, 1 medium.

**Second trial**, with the path rule: 10 new cases (7 recorded, 3 invented), the questions only, twice. 6 and 5 got exactly the
expected severity, all 10 were at most one step off, and every case expected critical was rated critical. The reviewer answered
`already_possible: no` every time, so the path rule is shown by tests of the code only. Scoring the first trial's answers again
with it changes that one case alone.

**Severity still does not sort as well as it should:** most findings of a full review were high.

## Known weak spots, to be measured

1. **A missed check answered as `unusual` comes out medium.** It happened in both trials, to cases expected high, and medium does
   not block by default.
2. **A flaky or leaking test comes out medium.** The reviewer answers `degraded` or `wrong_result` where low was expected.

How often either happens over ordinary reviews is not known yet. Neither the table nor the questions change without such a
measurement.

## Left for the mode setting ([#245](https://github.com/klarlabs-studio/vee/issues/245))

It needs only the decided severity, as today, and the rule that a mode never changes it. No facts.

## Not chosen

- **Another wording of the severity paragraph:** its effect cannot be tested without model runs.
- **Separate answers for normal use and common input:** every row would be the same, and no recorded case tells them apart.
