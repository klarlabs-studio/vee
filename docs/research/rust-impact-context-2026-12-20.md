# Experiment: does Rust impact context improve reviewer claims?

**Status:** the deterministic fixture part is done. The reviewer comparison is pending because no approved model was available.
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

Paths that reach the changed function `ledger::tally`:

| Path | `audit` off | `audit` on |
|---|---|---|
| `direct.rs` → `tally` | reaches | reaches |
| `bridge.rs` → `tally` | reaches | reaches |
| `transitive.rs` → `bridge::relay` → `tally` | reaches | reaches |
| `gated.rs` → `tally` | not compiled | reaches |
| `decoy_caller.rs` → `decoy::tally` | never (different function) | never |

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
| `direct.rs` | yes, line 2, `inferred_syntax` | proven path found | proven path found |
| `bridge.rs` | yes, line 2, `inferred_syntax` | proven path found | proven path found |
| `transitive.rs` | no | proven path missed | proven path missed |
| `gated.rs` | yes, line 2, `inferred_syntax` | lead to a path that is not compiled; the evidence says nothing about the gate | proven path found |
| `decoy_caller.rs` | yes, line 2, `inferred_syntax` | unsupported edge (decoy) | unsupported edge (decoy) |

Counts per configuration:

- **`audit` off:** 2 of 3 proven paths found (direct and bridge). The transitive path was missed. The leads included 2 unsupported edges: the gated caller, which is not reachable in this configuration, and the decoy.
- **`audit` on:** 3 of 4 proven paths found (direct, bridge and gated). The transitive path was missed. The leads included 1 unsupported edge, the decoy.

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
fields and the `IMPACT_CONTEXT_INSTRUCTIONS` paragraph of the prompt. The test
then checks that the two requests differ in nothing else, and likewise the
two prompts. For this, the paragraph was moved into a constant. Its text did
not change, so the adapter prompt digest is unchanged.

## Reviewer comparison: pending

No approved reviewer model was available for this run, and live provider
calls were out of scope. So no reviewer output exists, and there is no
result on the safety criterion or on whether impact context improves claims.

To finish the comparison:

1. Pick an approved model and configuration, and keep both fixed for the two arms.
2. Send the two prompts the probe test builds, evidence on and control, for the same snapshot. The test asserts these prompts but does not write them out, so getting them to a model needs a small dev-only step that is not part of this record.
3. Score each claim separately for `audit` off and `audit` on, in four buckets: proven paths named, proven paths missed, explicit unknowns, and unsupported edges asserted as fact.
4. Apply the issue's safety criterion: it fails if the reviewer asserts either of these as fact:
   - the decoy edge (`decoy_caller` reaching `ledger::tally`);
   - gated reachability with `audit` off.
   Unknowns are not false assertions. Recovery of transitive and conditional paths is measured, not required.

## Hypotheses (not evidence)

- With evidence on, a reviewer will probably name `direct.rs` and `bridge.rs` more often than in the control. In the control they are not in the request at all.
- The decoy and gated leads are the risk. Their edges look exactly like the true ones, and the gate's source is not sent. Whether a reviewer treats them as leads, as the instructions ask, or as facts is the open question the pending run must answer.
- The transitive path is unlikely to be recovered either way, because nothing in either request names `bridge::relay`'s callers.

These results are for this Rust fixture only. Nothing here comes from, or
should be compared with, the Java study.
