//! `ToView` implementations, one module per bounded context.

mod analysis;
mod context;
mod findings;
mod gate;
mod governance;
mod history;
mod hosting;
mod insights;
mod lists;
mod patch;
mod pull_request_analytics;
mod quorum;
mod records;
mod repos;
mod repository_index;
pub mod review;
mod setup;
mod steward;
mod team;
mod triage;

pub use setup::BEST_RESULTS_GUIDE;
mod tests_gen;
pub(crate) mod verification;
pub(crate) mod work;

/// The serialized (snake_case) name of a unit enum value, as the JSON documents spell it.
pub(crate) fn serde_name<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}
