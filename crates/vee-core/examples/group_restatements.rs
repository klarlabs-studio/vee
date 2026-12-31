//! Apply `review.finding_grouping: meaning` to a recorded finding list, for
//! offline measurement of the grouping on reviews already run.
//!
//! Reads a JSON array of findings, each with `id`, `category`, `severity`,
//! `confidence` (0 to 1, or absent), `rationale`, `path` and `line`, and
//! writes the grouped list in the same shape, each finding with
//! `restated_ids`: the ids of the findings merged into it.
//!
//!     cargo run -q -p vee-core --example group_restatements < findings.json

use std::io::Read;

use serde::{Deserialize, Serialize};
use vee_core::{group_restatements, Finding, Severity};

#[derive(Deserialize, Serialize)]
struct Recorded {
    id: String,
    category: String,
    severity: Severity,
    #[serde(default)]
    confidence: Option<f64>,
    rationale: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    line: Option<u32>,
    #[serde(default, skip_deserializing)]
    restated_ids: Vec<String>,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input)?;
    let recorded: Vec<Recorded> = serde_json::from_str(&input)?;
    let findings = recorded
        .into_iter()
        .map(|finding| Finding {
            rating: None,
            known: None,
            cited_lines: Vec::new(),
            // the recorded id stands in for the fingerprint: both are unique per review
            fingerprint: finding.id.clone(),
            id: finding.id,
            category: finding.category,
            severity: finding.severity,
            confidence: finding
                .confidence
                .map(|c| (c * 100.0).round().clamp(0.0, 100.0) as u8),
            rationale: finding.rationale,
            path: finding.path,
            line: finding.line,
            provenance: "model_inference".into(),
            reviewer_ids: Vec::new(),
            evidence_ids: Vec::new(),
            rule_attributions: Vec::new(),
            sample_agreement: None,
            advisory: false,
            suggestion: None,
            sources: Vec::new(),
            restated_fingerprints: Vec::new(),
        })
        .collect();
    let grouped: Vec<Recorded> = group_restatements(findings)
        .into_iter()
        .map(|finding| Recorded {
            id: finding.id,
            category: finding.category,
            severity: finding.severity,
            confidence: finding.confidence.map(|c| f64::from(c) / 100.0),
            rationale: finding.rationale,
            path: finding.path,
            line: finding.line,
            restated_ids: finding.restated_fingerprints,
        })
        .collect();
    serde_json::to_writer(std::io::stdout(), &grouped)?;
    Ok(())
}
