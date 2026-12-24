# Context the change does not touch (#174)

Three synthetic cases for the local historical review benchmark
(`scripts/historical-review-benchmark.py`). Each has the shape of a defect Vee
missed on a real pull request: the code to judge it is outside the changed
lines, and outside the changed file. The code is written for this corpus;
nothing is copied from the projects where the misses happened.

| Case | Changed file | Ground truth | Context it needs |
| --- | --- | --- | --- |
| `context-sql-foreign-key-deadlock` | `app/ledger.py:27-34` | A fee inserts a ledger entry, then locks the account `FOR UPDATE`. The entry's foreign key already took a key-share lock on that row, so two fees on one account deadlock. | The table definitions in `migrations/001_schema.sql` |
| `context-tool-description-drift` | `handlers/search.py:7-11` | `search_notes` now returns objects and drops weak matches; its description still promises every match's title as a string. | The tool description in `tools/definitions.py` |
| `context-merged-duplicates` | `app/search.py:16-17` | Local and shared results are joined without removing duplicates, so a synced note is cited and counted twice. | The remote index's description in `app/remote.py` |

Each case reviews one single-parent commit that changes only the labeled file;
every labeled line was changed by it. The context file is in the snapshot but
untouched. The acceptance check
(`scripts/acceptance/historical_review_benchmark.py`) rebuilds the repository
and checks all of this.

## Split

Every case is `"regression_only": true` and pinned to `"split": "development"`:
the cases are meant for building and tuning the context additions of #174, so
they may never be held out.

## Running

Build the repository, then run the benchmark against it:

```sh
sh benchmarks/context-174/build.sh
python scripts/historical-review-benchmark.py \
  --manifest benchmarks/context-174/manifest.json \
  --corpus-root benchmarks/context-174 \
  --config <trusted .vee.yaml> --output-dir <results> \
  --scope-language python
```

`build.sh` fixes contents, author, dates and Git configuration, so it yields
the commits `manifest.json` pins on every machine. No measurement has been run
on these cases yet.
