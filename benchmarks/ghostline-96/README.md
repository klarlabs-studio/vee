# Ghostline review-quality regression cases (#96)

Three pinned cases from [Ghostline](https://github.com/felixgeelhaar/ghostline)
for the local historical review benchmark
(`scripts/historical-review-benchmark.py`). Each case reviews one single-parent
commit. Every labeled line was changed by that commit.

| Case | Reviewed commit | Ground truth | Scored as |
| --- | --- | --- | --- |
| `ghostline-copy-sha-stale-status` | `1ef0650` | `frontend/src/presentation/App.vue:67-70`. An earlier clipboard write that settles last overwrites the newer copy status. Fixed and tested in `06164e2`. | `concurrency` defect |
| `ghostline-identifier-error-fragment-assertion` | `7c99238` | `backend/qodo_mcp_test.go:1393-1395`. `strings.Contains(err.Error(), test.raw)` catches only the whole rejected value, so a leaked fragment passes. Fixed with exact messages in `f44bca2` (Ghostline #199). | `coverage-gap` |
| `ghostline-bash-cleanup-control` | `0aded63` | `stop_servers` in `dev-servers.sh` stops the live first group when the last recorded group has exited. The `&&` list is exempt from `set -e`. | Negative control: every finding is a false positive |

The control function is byte-identical at the merge `1c10be9`, where the #96
evaluation reviewed it.

## Split

Every case is marked `"regression_only": true` and pinned to
`"split": "development"`. These cases were used while tuning reviewers for
#96, so they must never enter the quality benchmark's holdout split. The runner
and the corpus schema refuse a regression-only case whose split is anything
other than `development`, including a missing split. They also refuse an
unknown split.

## Running

The checkout must be a real clone under this directory, because the runner
refuses paths that leave the corpus root:

```sh
git clone --no-checkout https://github.com/felixgeelhaar/ghostline benchmarks/ghostline-96/checkouts/ghostline
python scripts/historical-review-benchmark.py \
  --manifest benchmarks/ghostline-96/manifest.json \
  --corpus-root benchmarks/ghostline-96 \
  --config <trusted .vee.yaml> --output-dir <results> \
  --scope-language typescript --scope-language go
```

The control is a Bash change. Add the reviewers and scope your configuration
needs to review shell scripts.

## Reading the report

The runner scores findings as Vee displayed them. It applies no extra quorum,
and each finding's `gate_standing` (`blocking` or `advisory`) comes from the
review's own gate decision.

- `distinct_valid_findings`: one per matched label.
- `missed_labels`: labels that no finding strictly matched.
- `duplicate_findings`: further reports that would also strictly match an
  already matched label, such as the same race from correctness and
  consistency. They do not raise recall, and they are not false positives.
- `false_positive_findings`: findings on a defect case that match no label
  and are not localization candidates, plus every finding on the control.
