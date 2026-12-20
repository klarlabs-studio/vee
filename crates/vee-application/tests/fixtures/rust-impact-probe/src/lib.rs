//! Every entry path returns a marker naming each hop, so the fixture tests
//! prove which paths reach `ledger::tally` with the `audit` feature off and on.

pub mod bridge;
pub mod decoy;
pub mod decoy_caller;
pub mod direct;
#[cfg(feature = "audit")]
pub mod gated;
pub mod ledger;
pub mod transitive;

/// The marker of every entry path compiled into this configuration.
pub fn path_markers() -> Vec<String> {
    #[allow(unused_mut)]
    let mut markers = vec![
        direct::direct_path(),
        transitive::transitive_path(),
        decoy_caller::decoy_path(),
    ];
    #[cfg(feature = "audit")]
    markers.push(gated::gated_path());
    markers
}
