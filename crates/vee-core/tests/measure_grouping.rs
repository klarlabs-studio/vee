//! Measures finding grouping on saved, judged reviews (#163). Ignored: it
//! runs only by hand, with `VEE_JUDGED_REVIEWS` naming a directory that
//! holds `raw/<run>.json` (Vee's review output) and `findings.jsonl` (one
//! verdict per finding: `label` = run, `id`, `verdict` = real, accepted,
//! duplicate, false or none). It prints counts only, never finding text:
//! for each grouping, the findings judged duplicates that stay separate and
//! that merge, and the real or accepted findings lost, meaning merged into
//! a group with another finding judged a distinct real defect.

use std::collections::{BTreeMap, BTreeSet};

#[derive(Default, Debug)]
struct Counts {
    runs: usize,
    findings: usize,
    duplicates_judged: usize,
    still_separate: usize,
    duplicates_merged: usize,
    real_lost: usize,
    groups_with_lost_real: usize,
}

fn verdicts(dir: &std::path::Path) -> BTreeMap<(String, String), String> {
    std::fs::read_to_string(dir.join("findings.jsonl"))
        .unwrap()
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter_map(|entry| {
            Some((
                (
                    entry.get("label")?.as_str()?.to_owned(),
                    entry.get("id")?.as_str()?.to_owned(),
                ),
                entry
                    .get("verdict")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("none")
                    .to_owned(),
            ))
        })
        .collect()
}

/// Group `findings` with `group` and count against the verdicts. A group is
/// the set of member IDs under one merged finding.
fn measure(
    dir: &std::path::Path,
    group: &dyn Fn(Vec<vee_core::Finding>) -> Vec<BTreeSet<String>>,
) -> Counts {
    let verdicts = verdicts(dir);
    let mut counts = Counts::default();
    let mut runs: Vec<_> = std::fs::read_dir(dir.join("raw"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .collect();
    runs.sort();
    for path in runs {
        let run = path.file_stem().unwrap().to_string_lossy().into_owned();
        let Ok(review) =
            serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(&path).unwrap())
        else {
            continue;
        };
        let Some(findings) = review.get("findings").and_then(serde_json::Value::as_array) else {
            continue;
        };
        let findings: Vec<vee_core::Finding> = findings
            .iter()
            .filter_map(|finding| serde_json::from_value(finding.clone()).ok())
            .collect();
        let judged = |id: &str| verdicts.get(&(run.clone(), id.to_owned())).cloned();
        if findings.is_empty() || findings.iter().all(|finding| judged(&finding.id).is_none()) {
            continue;
        }
        counts.runs += 1;
        counts.findings += findings.len();
        for group in group(findings) {
            let verdicts_in: Vec<String> = group.iter().filter_map(|id| judged(id)).collect();
            let duplicates = verdicts_in.iter().filter(|v| *v == "duplicate").count();
            let real = verdicts_in
                .iter()
                .filter(|v| *v == "real" || *v == "accepted")
                .count();
            counts.duplicates_judged += duplicates;
            if group.len() == 1 {
                counts.still_separate += duplicates;
            } else {
                counts.duplicates_merged += duplicates;
            }
            if real > 1 {
                counts.real_lost += real - 1;
                counts.groups_with_lost_real += 1;
            }
        }
    }
    counts
}

fn ids(findings: &[vee_core::Finding]) -> BTreeSet<String> {
    findings.iter().map(|finding| finding.id.clone()).collect()
}

#[test]
#[ignore = "measures saved, judged reviews; set VEE_JUDGED_REVIEWS"]
fn measure_grouping_on_judged_reviews() {
    let Some(dir) = std::env::var_os("VEE_JUDGED_REVIEWS") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    // Fingerprint grouping: each finding on its own (fingerprints within one
    // run are distinct after deduplication).
    let fingerprint = measure(&dir, &|findings| {
        findings
            .into_iter()
            .map(|finding| BTreeSet::from([finding.id]))
            .collect()
    });
    // Each grouping: members are recovered through the restated
    // fingerprints the merged finding records.
    let grouped = |grouping: vee_core::FindingGrouping| {
        move |findings: Vec<vee_core::Finding>| {
            let by_fingerprint: BTreeMap<String, String> = findings
                .iter()
                .map(|finding| (finding.fingerprint.clone(), finding.id.clone()))
                .collect();
            let all = ids(&findings);
            let mut seen = BTreeSet::new();
            let mut groups: Vec<BTreeSet<String>> = vee_core::group_findings(findings, grouping)
                .into_iter()
                .map(|merged| {
                    let mut members = BTreeSet::from([merged.id.clone()]);
                    for fingerprint in &merged.restated_fingerprints {
                        if let Some(id) = by_fingerprint.get(fingerprint) {
                            members.insert(id.clone());
                        }
                    }
                    seen.extend(members.iter().cloned());
                    members
                })
                .collect();
            groups.extend(all.difference(&seen).map(|id| BTreeSet::from([id.clone()])));
            groups
        }
    };
    let meaning = measure(&dir, &grouped(vee_core::FindingGrouping::Meaning));
    let subject = measure(&dir, &grouped(vee_core::FindingGrouping::Subject));
    println!("fingerprint: {fingerprint:?}");
    println!("meaning: {meaning:?}");
    println!("subject: {subject:?}");
}
