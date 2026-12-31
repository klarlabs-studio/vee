//! Join recorded answers of a reviewer that was asked several times, with a
//! chosen `review.sample_same_wording`, without a new run (#237).
//!
//! Reads a JSON array of runs. A run is the array of its answers, and an answer
//! the array of its findings, each with `category`, `severity`, `confidence`
//! (0 to 100, or absent), `rationale`, `path` and `line`. Prints counts only.
//!
//!     cargo run -q -p vee-core --example join_samples -- 15 < runs.json

use std::io::Read;

use serde::Deserialize;
use vee_core::sampling::{default_sample_quorum, MAX_REVIEWER_SAMPLES};
use vee_core::{
    merge_sampled_findings_by, Finding, SampleGrouping, Severity, ADDITIONAL_RATIONALE,
};

#[derive(Deserialize)]
struct Recorded {
    category: String,
    severity: Severity,
    #[serde(default)]
    confidence: Option<u8>,
    rationale: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    line: Option<u32>,
}

impl Recorded {
    fn finding(self) -> Finding {
        // Findings of one category, file and line share an identity, as in a review.
        let fingerprint = format!("{}\0{:?}\0{:?}", self.category, self.path, self.line);
        Finding {
            rating: None,
            id: fingerprint.clone(),
            fingerprint,
            category: self.category,
            severity: self.severity,
            confidence: self.confidence,
            rationale: self.rationale,
            path: self.path,
            line: self.line,
            provenance: "model_inference".into(),
            reviewer_ids: Vec::new(),
            evidence_ids: Vec::new(),
            rule_attributions: Vec::new(),
            sample_agreement: None,
            advisory: false,
            suggestion: None,
            sources: Vec::new(),
            restated_fingerprints: Vec::new(),
            known: None,
            cited_lines: Vec::new(),
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let limit = std::env::args()
        .nth(1)
        .and_then(|limit| limit.parse::<u8>().ok())
        .filter(|limit| *limit <= 100)
        .ok_or("give the limit: a whole number from 0 to 100")?;
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input)?;
    let runs: Vec<Vec<Vec<Recorded>>> = serde_json::from_str(&input)?;
    let (mut reports, mut findings, mut kept_apart, mut other_words) = (0, 0, 0, 0);
    let count = runs.len();
    for answers in runs {
        let samples = u32::try_from(answers.len())?;
        if samples > MAX_REVIEWER_SAMPLES {
            return Err(format!("a run has at most {MAX_REVIEWER_SAMPLES} answers").into());
        }
        reports += answers.iter().map(Vec::len).sum::<usize>();
        let answers = answers
            .into_iter()
            .map(|answer| answer.into_iter().map(Recorded::finding).collect())
            .collect();
        let joined = merge_sampled_findings_by(
            answers,
            samples,
            default_sample_quorum(samples),
            SampleGrouping::Location,
            limit,
        );
        findings += joined.findings.len();
        kept_apart += joined.kept_apart;
        other_words += joined
            .findings
            .iter()
            .map(|finding| finding.rationale.matches(ADDITIONAL_RATIONALE).count())
            .sum::<usize>();
    }
    println!("limit {limit}%: {count} runs, {reports} reports, {findings} findings");
    println!(
        "  joined: {}, of them shown as a further text: {other_words}",
        reports - findings
    );
    println!("  kept apart at one place: {kept_apart}");
    Ok(())
}
