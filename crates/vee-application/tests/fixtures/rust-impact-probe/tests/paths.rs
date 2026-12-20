//! The independent truth for the experiment: which entry paths reach
//! `ledger::tally` in each feature configuration.

use rust_impact_probe::path_markers;

const UNGATED: [&str; 3] = [
    "ledger::tally <- direct",
    "ledger::tally <- bridge <- transitive",
    "decoy::tally <- decoy_caller",
];

#[cfg(not(feature = "audit"))]
#[test]
fn feature_off_reaches_direct_and_transitive_but_not_gated() {
    assert_eq!(path_markers(), UNGATED);
}

#[cfg(feature = "audit")]
#[test]
fn feature_on_also_reaches_gated() {
    let mut expected = UNGATED.to_vec();
    expected.push("ledger::tally <- gated");
    assert_eq!(path_markers(), expected);
}
