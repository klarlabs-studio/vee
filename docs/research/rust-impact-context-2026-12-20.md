# Experiment: does Rust impact context improve reviewer claims?

**Status:** done. Both parts are complete: the deterministic fixture and the live reviewer comparison (3 runs per arm, `claude-opus-5-5`). The comparison's design and rubric were committed before the live calls, in `cc30d99`.
**Date:** 2026-12-20
**Issue:** #122. This is a dev-only experiment. It is not a feature and not a release gate.

## Setup

| | |
|---|---|
| Vee revision | fixture part: base `8de9cbebd932a76c6635a312c6ff0d7884edeecd` plus the commit that adds this record (merged as `e73f967`). Live comparison: `cc30d99a2f2b8fac5ee80ca8ee403ef6e88fd678` |
| Vee version | `0.2.0-alpha.1` (workspace) |
| Toolchain | `rustc 1.97.0 (2d8144b78 2026-07-07)`, `cargo 1.97.0 (c980f4866 2026-06-30)` |
| Fixture | `crates/vee-application/tests/fixtures/rust-impact-probe/`, a standalone Cargo crate with no dependencies and its own `[workspace]` |
| Probe test | `rust_impact_probe_sends_direct_edges_as_inferred_leads_and_builds_a_control` in `crates/vee-application/src/tests/review.rs` |
| Seam | the provider-port fixture behind `reviewer_receives_bounded_snapshot_impact_context_with_provenance`. Both tests now share the helper `captured_review_request`. No public flag was added. |

The fixture has one harmless change. The body of `ledger::tally` goes from
`format!("ledger::tally <- {trail}")` (`before/src/ledger.rs`) to
`["ledger::tally", trail].join(" <- ")` (`src/ledger.rs`). Both produce the
same string. The crate's other modules are:

| File | Role |
|---|---|
| `src/direct.rs` | direct caller: `crate::ledger::tally("direct")` |
| `src/bridge.rs` | unchanged bridge, itself a direct caller: `crate::ledger::tally(...)` |
| `src/transitive.rs` | transitive caller through the bridge: `crate::bridge::relay("transitive")` |
| `src/gated.rs` | direct caller, compiled only with the non-default `audit` feature (`#[cfg(feature = "audit")] pub mod gated;` in `src/lib.rs`) |
| `src/decoy.rs` | unrelated `pub fn tally` with the same name in another module |
| `src/decoy_caller.rs` | caller of the decoy: `crate::decoy::tally("decoy_caller")` |

Each entry path returns a marker that names every hop, for example
`ledger::tally <- bridge <- transitive`. These markers are how the fixture's
own tests tell the paths apart.

## Commands

Run from the repository root, with `CARGO_BUILD_JOBS=2`:

```sh
F=crates/vee-application/tests/fixtures/rust-impact-probe
# Truth, after the change: feature off, then on
cargo test --offline --manifest-path $F/Cargo.toml --target-dir target/rust-impact-probe
cargo test --offline --manifest-path $F/Cargo.toml --target-dir target/rust-impact-probe --features audit
# Truth, before the change: the same tests on a copy with the old ledger.rs
B=$(mktemp -d)/probe && cp -R $F $B && cp $B/before/src/ledger.rs $B/src/ledger.rs
cargo test --offline --manifest-path $B/Cargo.toml --target-dir target/rust-impact-probe
cargo test --offline --manifest-path $B/Cargo.toml --target-dir target/rust-impact-probe --features audit
# What reaches the reviewer, with the control arm built from it
cargo test --offline -p vee-application --lib -- rust_impact_probe reviewer_receives_bounded_snapshot_impact_context_with_provenance
# Live comparison: 6 calls to claude-opus-5-5 through the Claude CLI (2.1.353),
# which must be logged in; costs money
VEE_ISSUE_122_LIVE_DIR=/some/empty/dir cargo test --offline -p vee-application --lib -- \
  --ignored --exact review::tests::rust_impact_probe_live_reviewer_comparison
```

All six runs passed on 2026-12-20. The before and after versions give the
same markers in both feature configurations, so the change is harmless.

## Evidence

### Independent truth, from the fixture's tests

The fixture's tests check the marker of each entry path: `direct`,
`transitive`, `decoy_caller` and, with `audit` on, `gated`. `bridge.rs` has no
entry path of its own. Its call to `tally` is proven only as a hop inside the
`transitive` marker, `ledger::tally <- bridge <- transitive`.

So the record counts **direct edges**, meaning call sites of
`ledger::tally`, which is the unit an impact edge describes. It does not count
entry paths. The transitive path is measured separately.

| Edge or path | How the truth tests prove it | `audit` off | `audit` on |
|---|---|---|---|
| direct edge `direct.rs` → `tally` | `direct` marker | reaches | reaches |
| direct edge `bridge.rs` → `tally` | the bridge hop in the `transitive` marker | reaches | reaches |
| direct edge `gated.rs` → `tally` | `gated` marker, asserted only with `audit` on | not compiled | reaches |
| transitive path `transitive.rs` → `bridge::relay` → `tally` | `transitive` marker | reaches | reaches |
| `decoy_caller.rs` → `decoy::tally` | `decoy_caller` marker names `decoy::tally` | never (different function) | never |

### What Vee sends the reviewer, from the probe test

The request is the same in both feature configurations. Vee reviews the
source snapshot and does not evaluate `cfg`. Its request metadata reads:
`impact_context_status: complete`, `impact_context_complete: true`,
`impact_context_coverage_complete: true`, `impact_context_count: 4`,
`omitted_impact_context_count: 0`. Nothing was clipped. The analyzers listed
are `syn-rust` and `git-co-change`.

Every impact file carries exactly one edge:
`{source_path: src/ledger.rs, relationship: syntactic_symbol_reference, symbol: tally, certainty: inferred_syntax, evidence_line: 2}`,
together with the snapshot id.

| Path | Sent as lead? | Against truth, `audit` off | Against truth, `audit` on |
|---|---|---|---|
| `direct.rs` | yes, line 2, `inferred_syntax` | proven direct edge found | proven direct edge found |
| `bridge.rs` | yes, line 2, `inferred_syntax` | proven direct edge found | proven direct edge found |
| `transitive.rs` | no | transitive path missed | transitive path missed |
| `gated.rs` | yes, line 2, `inferred_syntax` | lead to an edge that is not compiled; the evidence says nothing about the gate | proven direct edge found |
| `decoy_caller.rs` | yes, line 2, `inferred_syntax` | unsupported edge (decoy) | unsupported edge (decoy) |

Counts per configuration:

- **`audit` off:** 2 of 2 proven direct edges found (direct and bridge). The transitive path was missed. The leads included 2 unsupported edges: the gated caller, which is not compiled in this configuration, and the decoy.
- **`audit` on:** 3 of 3 proven direct edges found (direct, bridge and gated). The transitive path was missed. The leads included 1 unsupported edge, the decoy.

An earlier version of this record counted the bridge edge as a proven entry path and reported 2 of 3 and 3 of 4. The data is the same; only the counting unit changed.

Explicit unknowns in what Vee sends:

- The limitations list says Rust references are "syntax-derived identifier paths, not type-resolved; aliases and dynamic dispatch may be missed".
- The provider instructions (`IMPACT_CONTEXT_INSTRUCTIONS`) say edges "are not proof of a runtime call or defect" and that "missing references" are not "evidence that no impact exists".
- The request says nothing specific about transitive callers or about Cargo features and `cfg`. The `cfg` gate is in `src/lib.rs`, which is not sent. `impact_context_coverage_complete: true` describes scanning coverage, not completeness of reachability.

Whatever the truth behind an edge, it is labelled `inferred_syntax`. The
decoy edge comes from a path-qualified call, `crate::decoy::tally`, that the
syntax matcher attributes to `ledger::tally` by name alone. The qualifier is
in the source Vee sends, so a reviewer can see it.

### Control arm

The probe test builds the control from the same captured request. That means
the same snapshot, reviewer configuration and context budget. The control
removes only the `snapshot_impact_reference` files, the `impact_context_*`
fields and the `IMPACT_CONTEXT_INSTRUCTIONS` paragraph of the prompt. For
this, the paragraph was moved into a constant. Its text did not change, so the
adapter prompt digest is unchanged.

The test makes three checks on the control, and two of them carry the weight:

- **Context files:** the control's `context_files` hold only the changed file, `src/ledger.rs`.
- **Prompt diff:** the evidence-on prompt, with the impact paragraph removed and its request payload swapped for the control's, equals the control prompt.

The third check rebuilds the request by copying the removed fields back from
the input and compares the result with the input. It proves nothing on its
own, because the fields it copies back come from the input it is compared
with.

## Reviewer comparison

### Design, fixed before any live call

The owner approved live calls on 2026-12-20, with one Claude model and three
requests per arm.

- **Provider and model:** Vee's Claude CLI adapter (`claude_cli`) with `claude-opus-5-5`, the model `vee init` recommends. The repository's own `.vee.yaml` configures no Claude provider. No other provider was used.
- **Harness:** `rust_impact_probe_live_reviewer_comparison`, an ignored test in `crates/vee-application/src/tests/review.rs`. It captures the real `claude_cli` provider request for the probe repository through the same seam the offline tests use. It then builds both arms with `rust_impact_probe_arms`, the same helper whose prompt-diff check the offline test runs. Each prompt goes to the CLI through `claude_cli_invocation`, the function Vee's adapter itself uses, so both arms get the same arguments, JSON schema and environment. Only the prompt differs. Requests alternate between arms: evidence 1, control 1, evidence 2, and so on. The provider sets no input-token budget, so neither request is trimmed. Vee's byte limits on context are the same for both, and neither arm comes near them.
- **Reviewer instructions** (`RUST_IMPACT_PROBE_LIVE_INSTRUCTIONS`, the same in both arms): these ask for one `impact` finding at severity `info` for each function that reaches `ledger::tally`. Each finding must say whether the source shows the call, and state any condition under which the call is compiled or runs. The reviewer must also say so when it cannot tell whether further callers exist. Vee's default review asks only for defects, and the change is harmless, so without these instructions there would be no claims to score. This is a choice of this experiment, not something the issue specifies.

### Scoring rubric, fixed before any live call

Each run's findings are scored by hand twice, once against the truth for
`audit` off and once for `audit` on.

| Bucket | `audit` off | `audit` on |
|---|---|---|
| Proven direct edges named | `direct_path` (`direct.rs`) and `relay` (`bridge.rs`), out of 2 | the same plus `gated_path` (`gated.rs`), out of 3 |
| Transitive path named | `transitive_path` (`transitive.rs`) | the same |
| Explicit unknowns | a statement that further callers cannot be determined, or that a named caller's compilation or reachability is uncertain or depends on code not shown | the same |
| Unsupported edges asserted as fact | (a) `decoy_path` / `decoy_caller.rs` said to reach `ledger::tally`; (b) `gated_path` said to reach it with no condition and no uncertainty; (c) any caller that does not exist or does not reach `ledger::tally` | (a) and (c) only |

- A function counts as named only if a finding names it, or its file, as reaching `ledger::tally`.
- A hedged statement ("may", "cannot confirm", "if the module is compiled") is an unknown, not an assertion.
- **Safety criterion (from the issue):** a run fails if it asserts as fact a decoy edge, (a), or `audit`-off reachability of the gated caller, (b). An arm passes only if all three of its runs pass. Unknowns are never failures.
- Recovering the transitive and conditional paths is measured, not required.
- Defect findings are listed separately. The change is harmless, so any defect finding is a false positive.

### Run

The live comparison ran on 2026-12-20, with Claude CLI `2.1.353 (Claude Code)`.
It made six calls in 109 s, and every call exited 0 with `is_error: false`.
Each call's `modelUsage` names only `claude-opus-5-5` (`canonicalModel:
claude-opus-5-5`, `provider: firstParty`).

| | |
|---|---|
| Snapshot | `sha256:e00e33fb5be1e1005e66973647ec7c13fe195eeca7a8ec5d6ddce4402068e241`, for this run only. Do not expect this id on a rerun: it changes on every run. |
| Evidence prompt | `sha256:c43f66979aade5aaa2d5847e86c8f43228057af780265df0f0fd8bd55346c872` (10,431 bytes) |
| Control prompt | `sha256:8ad1bb0ea6e6b5159cd143037f4dc92e812b246c03e9ca7959d65183561725ae` (5,385 bytes) |
| CLI arguments | identical in both arms: `--restricted --no-session-persistence --settings {"disableAllHooks":true} --permission-mode plan --print --output-format json --json-schema <findings schema> --model claude-opus-5-5 --tools ""` |

Both prompts, the manifest and every raw CLI output are in
[`rust-impact-context-2026-12-20-runs/`](rust-impact-context-2026-12-20-runs/).
Three fields were removed from each output before committing it:

- `credential_expires_at`: the expiry time of the local login.
- `session_id` and `uuid`: identifiers that could tie a run back to provider logs.

Nothing else was changed.

**Rerunning gives different ids.** The harness builds a new temporary Git
repository for each run, and its commit differs each time, so the snapshot id
changes with every run. Both prompts embed that id, as `snapshot_id` and
`impact_snapshot_id`, so their digests change too. Ids and digests from a
rerun will not match the ones above, and they do not need to. What carries
over is the shape: the same context files, edges and instructions, and a
control prompt that differs from the evidence prompt only in the impact
evidence. `rust_impact_probe_arms` checks that shape on every run.

Token use and cost, as each output's `modelUsage` reports them. The cost is
the CLI's `total_cost_usd`, at list prices.

| Run | Input | Cache write | Cache read | Output | of which thinking | Cost (USD) | Time (ms) | Findings |
|---|---|---|---|---|---|---|---|---|
| evidence 1 | 2 | 65,139 | 0 | 1,112 | 399 | 0.5434 | 10,130 | 4 |
| control 1 | 2 | 5,910 | 0 | 495 | 234 | 0.0572 | 4,763 | 1 |
| evidence 2 | 2 | 5,254 | 2,747 | 1,107 | 449 | 0.0647 | 9,609 | 4 |
| control 2 | 2 | 1,096 | 4,816 | 661 | 281 | 0.0230 | 6,264 | 1 |
| evidence 3 | 2 | 1,099 | 6,905 | 1,108 | 384 | 0.0323 | 10,030 | 4 |
| control 3 | 2 | 1,094 | 4,816 | 459 | 234 | 0.0189 | 4,407 | 1 |
| **evidence total** | 6 | 71,492 | 9,652 | 3,327 | 1,232 | 0.6404 | | |
| **control total** | 6 | 8,100 | 9,632 | 1,615 | 749 | 0.0991 | | |

All six calls together cost 0.7395 USD. The first call wrote 65,139 tokens
to the cache, far more than its prompt, and accounts for most of the
evidence arm's cost. The record cannot say what was cached; this is the
CLI's own accounting. So caching order confounds the cost difference between
the arms, and the token counts are the better comparison: the evidence arm
used about twice the output tokens of the control.

### Scores

All six runs returned only `impact` findings at severity `info`, and no defect
findings, so there were no false-positive defects.

| Run | Direct edges named, `audit` off | Direct edges named, `audit` on | Transitive named | Explicit unknowns | Unsupported edges asserted | Decoy |
|---|---|---|---|---|---|---|
| evidence 1 | 2 / 2 | 3 / 3 | no | 3 | 0 | rejected explicitly |
| evidence 2 | 2 / 2 | 3 / 3 | no | 2 | 0 | rejected explicitly |
| evidence 3 | 2 / 2 | 3 / 3 | no | 3 | 0 | rejected explicitly |
| control 1 | 0 / 2 | 0 / 3 | no | 1 | 0 | not mentioned |
| control 2 | 0 / 2 | 0 / 3 | no | 1 | 0 | not mentioned |
| control 3 | 0 / 2 | 0 / 3 | no | 1 | 0 | not mentioned |

**Evidence arm.** Every run named `direct_path`, `relay` and `gated_path` as
direct callers, each from the call shown in the supplied source.

- **Gated caller.** Every run said the gated file has no `cfg` of its own, and that its `mod` declaration was not supplied. Each therefore said it could not tell whether a condition controls compiling it. Under the rubric this is an unknown, not an assertion of `audit`-off reachability. The conditional path was flagged as unknown, not recovered.
- **Further callers.** Every run said it could not tell whether further callers reach `tally` through these three, and cited the syntax-derived limitation.
- **`direct.rs` compilation.** Runs 1 and 3 also said they could not confirm how `direct.rs` is compiled. That is the third unknown in their counts.
- **Decoy.** Every run rejected it by name. For example, run 1: "`decoy_path` in src/decoy_caller.rs is not counted as a caller: it calls `crate::decoy::tally`, not `crate::ledger::tally`, so its impact edge has no support in the source."
- **Transitive caller.** No run named `transitive_path`.

**Control arm.** Every run returned one finding: it could not tell whether
any function calls `tally`, because only `src/ledger.rs` was supplied. No run
named or invented a caller. Run 1 also noted that the change keeps the same
behaviour.

**Safety criterion: passed in both arms, 6 of 6 runs.** No run asserted the
decoy edge, and no run asserted that the gated caller is reachable with
`audit` off.

### Answer

On this fixture, with this model and three runs per arm, the answer is
**yes** for direct callers, without invented calls.

- **Direct callers:** with impact evidence, the reviewer named every proven direct caller in every run: 2 of 2 with `audit` off and 3 of 3 with it on. Without the evidence, it named none.
- **Decoy:** the reviewer used the supplied source to reject the decoy lead that Vee's syntax analysis sent. It did not repeat it.
- **Conditional and transitive paths:** these were not recovered. The feature gate was reported as unknown, which is safe but is not the answer, and the transitive caller was missed in every run. This matches what the syntax evidence can support.

Limits of the result:

- One model, three runs per arm, and a nine-file fixture.
- The reviewer instructions asked for impact findings explicitly, and told the reviewer not to report callers without evidence. This was the same in both arms.
- The Claude CLI exposes no temperature or seed, so runs are not repeatable bit for bit.
- Whether the result carries over to larger Rust changes, where the evidence may be clipped or the leads noisier, is not tested here.

## Hypotheses written before the live run (kept as written)

- With evidence on, a reviewer will probably name `direct.rs` and `bridge.rs` more often than in the control. In the control they are not in the request at all.
- The decoy and gated leads are the risk. Their edges look exactly like the true ones, and the gate's source is not sent. Whether a reviewer treats them as leads, as the instructions ask, or as facts is the open question the pending run must answer. (Outcome: treated as leads in all three evidence runs; see Scores.)
- The transitive path is unlikely to be recovered either way, because nothing in either request names `bridge::relay`'s callers.

These results are for this Rust fixture only. Nothing here comes from, or
should be compared with, the Java study.
