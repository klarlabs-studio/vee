# Experiment: does Rust impact context improve reviewer claims?

**Status:** the deterministic fixture part is done. The reviewer comparison is in progress; its design and rubric were fixed before the live calls.
**Date:** 2026-12-20
**Issue:** #122. This is a dev-only experiment. It is not a feature and not a release gate.

## Setup

| | |
|---|---|
| Vee revision | base `8de9cbebd932a76c6635a312c6ff0d7884edeecd` (`origin/main`), plus the commit that adds this record, the fixture and the probe test |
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
- **Harness:** `rust_impact_probe_live_reviewer_comparison`, an ignored test in `crates/vee-application/src/tests/review.rs`. It captures the real `claude_cli` provider request for the probe repository through the same seam the offline tests use. It then builds both arms with `rust_impact_probe_arms`, the same helper whose prompt-diff check the offline test runs. Each prompt goes to the CLI through `claude_cli_invocation`, the function Vee's adapter itself uses, so both arms get the same arguments, JSON schema and environment. Only the prompt differs. Requests alternate between arms: evidence 1, control 1, evidence 2, and so on.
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

## Hypotheses (not evidence)

- With evidence on, a reviewer will probably name `direct.rs` and `bridge.rs` more often than in the control. In the control they are not in the request at all.
- The decoy and gated leads are the risk. Their edges look exactly like the true ones, and the gate's source is not sent. Whether a reviewer treats them as leads, as the instructions ask, or as facts is the open question the pending run must answer.
- The transitive path is unlikely to be recovered either way, because nothing in either request names `bridge::relay`'s callers.

These results are for this Rust fixture only. Nothing here comes from, or
should be compared with, the Java study.
