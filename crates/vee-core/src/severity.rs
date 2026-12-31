//! Severity decided from a reviewer's answers to closed questions (ADR 0085).

use serde::{Deserialize, Serialize};

use crate::Severity;

/// The worst thing a finding's defect leads to.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Damage {
    DataUnrecoverable,
    Security,
    WrongResult,
    CheckPassesWrongly,
    CrashOrNoResult,
    Degraded,
    Cosmetic,
}

/// When the defect happens.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum When {
    NormalUse,
    ChosenByOutsider,
    Unusual,
}

/// The answers the severity is decided from.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SeverityFacts {
    pub damage: Damage,
    pub when: When,
    /// One sentence naming the code that shows `damage` and `when`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<String>,
    /// The same party could do the same harm directly, without this defect.
    #[serde(default)]
    pub already_possible: bool,
    /// Why; without it `already_possible` counts for nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub already_possible_reason: Option<String>,
}

/// A severity that `already_possible` made lower than the table's.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Lowered {
    pub from: Severity,
    pub reason: String,
}

/// What the facts decide.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decided {
    pub severity: Severity,
    pub lowered: Option<Lowered>,
}

/// The severity of a finding with these facts. Not written yet.
pub fn decide_severity(_facts: &SeverityFacts) -> Decided {
    Decided {
        severity: Severity::Info,
        lowered: None,
    }
}
