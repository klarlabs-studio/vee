//! Reviewer sampling: merge repeated runs of one reviewer into agreement-scored findings.

use serde::{Deserialize, Serialize};

use crate::{Finding, Severity};

/// Lines at most this far apart in the same file are treated as one reported defect.
pub const SAMPLE_LINE_WINDOW: u32 = 3;

/// How a sampled reviewer's runs are matched into one reported defect.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SampleGrouping {
    /// Same file and lines at most [`SAMPLE_LINE_WINDOW`] apart.
    #[default]
    Location,
    /// Location, refined by what each report says: reports with the same
    /// category and closely matching rationale join across a wider window,
    /// and nearby reports that share neither stay apart.
    Meaning,
}

/// The widest line distance at which two reports can still be the same defect
/// by meaning.
pub const MEANING_LINE_WINDOW: u32 = 30;
/// Rationale word overlap (Jaccard) from which two reports say the same thing.
const SAME_MEANING: f64 = 0.5;
/// Rationale word overlap below which two reports say different things.
const DIFFERENT_MEANING: f64 = 0.15;

/// The wording, in percent, that two answers about one place have to share to
/// be joined, unless `review.sample_same_wording` says otherwise (#237). Of 45
/// joined texts read by hand, 29 of 31 below it named a different problem, and
/// 2 of 14 between 15 and 20%.
pub const DEFAULT_SAMPLE_SAME_WORDING: u8 = 15;

/// The wording a finding has to share with a decided one by default (#237):
/// hiding another problem is silent, so it asks for more than joining does.
pub const DEFAULT_DECISION_SAME_WORDING: u8 = 30;

/// What stands between the text of a finding and the further texts joined with
/// it. Wording is compared without them.
pub const ADDITIONAL_RATIONALE: &str = "\n\nAdditional reviewer rationale: ";

/// Shared wording from which two findings in one file and category name the
/// same subject. On judged reviews, 0.4 merged findings judged duplicates
/// and joined no two findings judged distinct real defects; 0.35 already
/// joined one such pair.
const SAME_SUBJECT: f64 = 0.4;

/// Words that carry meaning a rationale needs before its wording can say
/// that two findings share a subject: "the first bug drops a result" and
/// "the second bug drops a result" share most of their few words and are
/// two defects. Judged rationales had at least 18 such words.
const SUBJECT_MIN_WORDS: usize = 8;

/// The largest number of samples a reviewer may request.
pub const MAX_REVIEWER_SAMPLES: u32 = 5;

/// How many of a reviewer's samples reported a finding, and how many must agree for it to block.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SampleAgreement {
    pub reported: u32,
    pub samples: u32,
    pub quorum: u32,
}

impl SampleAgreement {
    pub fn meets_quorum(&self) -> bool {
        self.reported >= self.quorum
    }
}

/// The default quorum: a strict majority of the samples.
pub fn default_sample_quorum(samples: u32) -> u32 {
    samples / 2 + 1
}

/// Merge the findings of each sample of one reviewer into one agreement-scored list.
///
/// Located findings group by path and nearby line; line-less findings group by fingerprint.
/// A group takes at most one report from each sample. `sample_count` is how many samples
/// the reviewer ran, including any that failed. An unsampled reviewer (`sample_count` 1)
/// gets its findings back unchanged, with no agreement record.
pub fn merge_sampled_findings(
    samples: Vec<Vec<Finding>>,
    sample_count: u32,
    quorum: u32,
) -> Vec<Finding> {
    merge_sampled_findings_by(
        samples,
        sample_count,
        quorum,
        SampleGrouping::Location,
        DEFAULT_SAMPLE_SAME_WORDING,
    )
    .findings
}

/// The joined findings of one reviewer's samples.
#[derive(Clone, Debug, PartialEq)]
pub struct SampledFindings {
    pub findings: Vec<Finding>,
    /// Reports at the place of an earlier one that were kept as findings of
    /// their own, because the two share too little of their wording.
    pub kept_apart: usize,
}

/// [`merge_sampled_findings`] with a chosen grouping, and with the wording in
/// percent that two reports at one place have to share to be joined; 0 joins
/// them by place alone.
pub fn merge_sampled_findings_by(
    samples: Vec<Vec<Finding>>,
    sample_count: u32,
    quorum: u32,
    grouping: SampleGrouping,
    same_wording: u8,
) -> SampledFindings {
    if sample_count <= 1 {
        return SampledFindings {
            findings: samples.into_iter().flatten().collect(),
            kept_apart: 0,
        };
    }
    let mut groups: Vec<Group> = Vec::new();
    let mut kept_apart = 0;
    for (sample_index, findings) in samples.into_iter().enumerate() {
        let mut ordered = findings;
        ordered.sort_by(representative_order);
        // Match this sample's reports to existing groups closest pair first, so
        // one report cannot take a group that a nearer report of the same sample
        // belongs to. Ties go to the earlier group and the earlier report.
        let mut pairs = Vec::new();
        let mut other_words = vec![Vec::new(); ordered.len()];
        for (group_index, group) in groups.iter().enumerate() {
            for (finding_index, finding) in ordered.iter().enumerate() {
                match group.distance(finding, grouping, same_wording) {
                    Some(distance) => pairs.push((distance, group_index, finding_index)),
                    None => {
                        if group.distance(finding, grouping, 0).is_some() {
                            other_words[finding_index].push(group_index);
                        }
                    }
                }
            }
        }
        pairs.sort_unstable();
        let mut assigned_group = vec![false; groups.len()];
        let mut target = vec![None; ordered.len()];
        for (_, group_index, finding_index) in pairs {
            if !assigned_group[group_index] && target[finding_index].is_none() {
                assigned_group[group_index] = true;
                target[finding_index] = Some(group_index);
            }
        }
        for ((finding, target), other_words) in ordered.into_iter().zip(target).zip(other_words) {
            match target {
                Some(group_index) => groups[group_index].add(sample_index, finding),
                None => {
                    // A group another report of this sample belongs to was
                    // never open to this one, whatever it says.
                    kept_apart +=
                        usize::from(other_words.iter().any(|group| !assigned_group[*group]));
                    groups.push(Group::new(sample_index, finding));
                }
            }
        }
    }
    let mut merged: Vec<Finding> = groups
        .into_iter()
        .map(|group| group.into_finding(sample_count, quorum))
        .collect();
    merged.sort_by(|left, right| left.fingerprint.cmp(&right.fingerprint));
    SampledFindings {
        findings: merged,
        kept_apart,
    }
}

struct Group {
    samples: Vec<usize>,
    reports: Vec<Finding>,
}

impl Group {
    fn new(sample_index: usize, finding: Finding) -> Self {
        Self {
            samples: vec![sample_index],
            reports: vec![finding],
        }
    }

    /// The closest line distance to a report in this group that describes the same
    /// defect, or `None` when no report does. Fingerprint matches count as distance 0.
    fn distance(
        &self,
        finding: &Finding,
        grouping: SampleGrouping,
        same_wording: u8,
    ) -> Option<u32> {
        // With every report, not with any: a text that holds two problems must
        // not join the reports of either one.
        if !self
            .reports
            .iter()
            .all(|report| shares_wording(report, finding, same_wording))
        {
            return None;
        }
        self.reports
            .iter()
            .filter_map(|report| match grouping {
                SampleGrouping::Location => reported_defect_distance(report, finding),
                SampleGrouping::Meaning => same_meaning_distance(report, finding),
            })
            .min()
    }

    fn add(&mut self, sample_index: usize, finding: Finding) {
        self.samples.push(sample_index);
        self.reports.push(finding);
    }

    fn into_finding(mut self, samples: u32, quorum: u32) -> Finding {
        self.reports.sort_by(representative_order);
        let reported = self.samples.len() as u32;
        let mut representative = self.reports.remove(0);
        // A joined text that says it in other words stays readable.
        let mut shown = vec![representative.rationale.clone()];
        for report in &self.reports {
            if shown
                .iter()
                .all(|text| rationale_similarity(text, &report.rationale) < SAME_SUBJECT)
                && !shown.contains(&report.rationale)
            {
                representative.rationale.push_str(ADDITIONAL_RATIONALE);
                representative.rationale.push_str(&report.rationale);
                shown.push(report.rationale.clone());
            }
            representative.merge_cited_lines(report);
            for evidence_id in &report.evidence_ids {
                if !representative.evidence_ids.contains(evidence_id) {
                    representative.evidence_ids.push(evidence_id.clone());
                }
            }
        }
        representative.sample_agreement = Some(SampleAgreement {
            reported,
            samples,
            quorum,
        });
        representative
    }
}

/// What is still known of the finding a person dismissed or waived.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DecidedFinding {
    /// Its rationale, as stored with the decision or as posted on the thread.
    pub text: Option<String>,
    pub severity: Option<Severity>,
}

/// Why a decision counts for a finding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecisionMatch {
    /// The finding says what the decided one said.
    SameWording,
    /// The decision is from before its text was stored and none can be read:
    /// it counts for the same identity and severity, and every output says
    /// that it is old.
    Old,
}

/// Whether a decision still concerns what a thread now shows. A thread that
/// shows no finding any more shows no other one.
pub fn decision_covers_shown(
    decided: &DecidedFinding,
    shown: &DecidedFinding,
    percent: u8,
) -> bool {
    match (&decided.text, decided.severity, &shown.text, shown.severity) {
        (Some(decided), _, Some(shown), _) => texts_share_wording(decided, shown, percent),
        (None, Some(decided), _, Some(shown)) => decided == shown,
        _ => true,
    }
}

/// Whether a decision made about one finding counts for another of the same
/// identity, which the caller has already matched. The identity is the place,
/// so the problem reported there later can be another one (#237). `None`
/// means the finding is reported again: repeating a report costs less than
/// hiding a problem.
pub fn decision_covers(
    decided: &DecidedFinding,
    finding: &Finding,
    percent: u8,
) -> Option<DecisionMatch> {
    match (&decided.text, decided.severity) {
        (Some(text), _) => texts_share_wording(text, &finding.rationale, percent)
            .then_some(DecisionMatch::SameWording),
        (None, Some(severity)) => (severity == finding.severity).then_some(DecisionMatch::Old),
        (None, None) => None,
    }
}

/// Whether two reports share at least `percent` of their wording. Texts without
/// a word to compare, such as `x < 0`, have to be the same.
fn shares_wording(left: &Finding, right: &Finding, percent: u8) -> bool {
    texts_share_wording(&left.rationale, &right.rationale, percent)
}

fn texts_share_wording(left: &str, right: &str, percent: u8) -> bool {
    if percent == 0 {
        return true;
    }
    let (left_words, right_words) = (rationale_words(left), rationale_words(right));
    let (shared, all) = (
        left_words.intersection(&right_words).count(),
        left_words.union(&right_words).count(),
    );
    if all == 0 {
        return own_text(left) == own_text(right);
    }
    shared * 100 >= usize::from(percent) * all
}

fn reported_defect_distance(left: &Finding, right: &Finding) -> Option<u32> {
    match (left.line, right.line) {
        (Some(left_line), Some(right_line)) => {
            let distance = left_line.abs_diff(right_line);
            (left.path.is_some() && left.path == right.path && distance <= SAMPLE_LINE_WINDOW)
                .then_some(distance)
        }
        _ => (left.fingerprint == right.fingerprint).then_some(0),
    }
}

/// Distance by meaning: nearby reports join unless they differ in category
/// and wording; reports up to [`MEANING_LINE_WINDOW`] lines apart, or without
/// a line, join when category and rationale match.
fn same_meaning_distance(left: &Finding, right: &Finding) -> Option<u32> {
    if left.fingerprint == right.fingerprint {
        return Some(0);
    }
    if left.path != right.path {
        return None;
    }
    let similarity = rationale_similarity(&left.rationale, &right.rationale);
    let same_category = left.category.eq_ignore_ascii_case(&right.category);
    match (left.line, right.line) {
        (Some(left_line), Some(right_line)) if left.path.is_some() => {
            let distance = left_line.abs_diff(right_line);
            let nearby = distance <= SAMPLE_LINE_WINDOW
                && (same_category || similarity >= DIFFERENT_MEANING);
            let alike =
                distance <= MEANING_LINE_WINDOW && same_category && similarity >= SAME_MEANING;
            (nearby || alike).then_some(distance)
        }
        _ => (same_category && similarity >= SAME_MEANING).then_some(MEANING_LINE_WINDOW),
    }
}

/// How the findings of all reviewers of one review are combined.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FindingGrouping {
    /// Only findings with the same fingerprint are merged.
    Fingerprint,
    /// Findings that restate one defect are merged too, by the rule
    /// [`SampleGrouping::Meaning`] uses across samples: same file, and
    /// nearby lines unless category and wording both differ, or lines up to
    /// [`MEANING_LINE_WINDOW`] apart with the same category and wording.
    Meaning,
    /// Findings that name the same cause are merged: same file, same
    /// category, and at least [`SAME_SUBJECT`] shared wording between
    /// rationales of at least [`SUBJECT_MIN_WORDS`] words, wherever in the
    /// file. Nearness alone never merges: two different defects on one
    /// line stay two findings.
    #[default]
    Subject,
}

/// Combine the findings of one review as `grouping` says.
pub fn group_findings(findings: Vec<Finding>, grouping: FindingGrouping) -> Vec<Finding> {
    match grouping {
        FindingGrouping::Fingerprint => findings,
        FindingGrouping::Meaning => group_by(findings, |left, right| {
            same_meaning_distance(left, right).is_some()
        }),
        FindingGrouping::Subject => group_by(findings, same_subject),
    }
}

/// Merge the findings of one review that restate one defect, whichever
/// reviewer or sample reported them.
///
/// Restatement is transitive: findings linked through a chain of
/// restatements form one group. Each group keeps its representative (located
/// first, then most severe, then most confident, then lowest fingerprint),
/// takes the union of the reporting reviewers, evidence, rule attributions
/// and sources, stays advisory only while every member is, and records the
/// merged fingerprints in `restated_fingerprints`. A group blocks when any
/// member would: an unsampled member, or the member with the best agreement,
/// gives the group its sample agreement. The output is ordered by
/// fingerprint, like [`merge_sampled_findings`].
pub fn group_restatements(findings: Vec<Finding>) -> Vec<Finding> {
    group_findings(findings, FindingGrouping::Meaning)
}

/// Whether two findings name the same cause: the same fingerprint, or the
/// same file and category with at least [`SAME_SUBJECT`] shared wording.
fn same_subject(left: &Finding, right: &Finding) -> bool {
    left.fingerprint == right.fingerprint
        || (left.path.is_some()
            && left.path == right.path
            && left.category.eq_ignore_ascii_case(&right.category)
            && rationale_words(&left.rationale).len() >= SUBJECT_MIN_WORDS
            && rationale_words(&right.rationale).len() >= SUBJECT_MIN_WORDS
            && rationale_similarity(&left.rationale, &right.rationale) >= SAME_SUBJECT)
}

/// Give each different problem at one place an identity of its own (#225).
///
/// Findings with the same category, file and line share a fingerprint,
/// whatever they say. Those that share less than [`SAME_SUBJECT`] of their
/// wording name different problems: the first one, a carried finding before the
/// most severe, keeps the fingerprint of the place, and every other gets one
/// made from the place and its own words. Counting them instead could swap two
/// findings between reviews, and a decision about one would hide the other.
pub fn separate_problems(
    findings: Vec<Finding>,
    is_carried: impl Fn(&Finding) -> bool,
) -> Vec<Finding> {
    let mut places = std::collections::BTreeMap::<String, Vec<usize>>::new();
    for (index, finding) in findings.iter().enumerate() {
        places
            .entry(finding.fingerprint.clone())
            .or_default()
            .push(index);
    }
    let mut findings = findings;
    for (place, mut at_place) in places {
        at_place.sort_by(|left, right| {
            let (left, right) = (&findings[*left], &findings[*right]);
            is_carried(right)
                .cmp(&is_carried(left))
                .then_with(|| representative_order(left, right))
                .then_with(|| left.rationale.cmp(&right.rationale))
        });
        // The first finding of each problem, with the problem's fingerprint.
        let mut problems: Vec<(usize, String)> = Vec::new();
        for index in at_place {
            let known = problems
                .iter()
                .find(|(first, _)| same_words(&findings[*first], &findings[index]))
                .map(|(_, fingerprint)| fingerprint.clone());
            let fingerprint = known.unwrap_or_else(|| {
                let fingerprint = if problems.is_empty() {
                    place.clone()
                } else {
                    let words: Vec<_> = rationale_words(&findings[index].rationale)
                        .into_iter()
                        .collect();
                    crate::digest(format!("{place}\0{}", words.join(" ")).as_bytes())
                };
                problems.push((index, fingerprint.clone()));
                fingerprint
            });
            if fingerprint != place {
                let finding = &mut findings[index];
                finding.id = crate::finding_id(&fingerprint);
                finding.fingerprint = fingerprint;
            }
        }
    }
    findings
}

/// Whether two findings at one place say the same. Too few words to compare
/// have to be the same ones.
fn same_words(left: &Finding, right: &Finding) -> bool {
    let (left_words, right_words) = (
        rationale_words(&left.rationale),
        rationale_words(&right.rationale),
    );
    if left_words.len().min(right_words.len()) < SUBJECT_MIN_WORDS {
        return left_words == right_words;
    }
    rationale_similarity(&left.rationale, &right.rationale) >= SAME_SUBJECT
}

/// Merge the findings that `same` links, transitively; see
/// [`group_restatements`] for how a group is merged and ordered.
fn group_by(findings: Vec<Finding>, same: impl Fn(&Finding, &Finding) -> bool) -> Vec<Finding> {
    let mut parent: Vec<usize> = (0..findings.len()).collect();
    fn root(parent: &mut [usize], mut index: usize) -> usize {
        while parent[index] != index {
            parent[index] = parent[parent[index]];
            index = parent[index];
        }
        index
    }
    for left in 0..findings.len() {
        for right in left + 1..findings.len() {
            if same(&findings[left], &findings[right]) {
                let (left_root, right_root) = (root(&mut parent, left), root(&mut parent, right));
                parent[left_root.max(right_root)] = left_root.min(right_root);
            }
        }
    }
    let mut groups = std::collections::BTreeMap::<usize, Vec<Finding>>::new();
    for (index, finding) in findings.into_iter().enumerate() {
        let group = root(&mut parent, index);
        groups.entry(group).or_default().push(finding);
    }
    let mut merged: Vec<Finding> = groups.into_values().map(merge_restatements).collect();
    merged.sort_by(|left, right| left.fingerprint.cmp(&right.fingerprint));
    merged
}

fn merge_restatements(mut members: Vec<Finding>) -> Finding {
    members.sort_by(representative_order);
    let agreement = if members
        .iter()
        .any(|member| member.sample_agreement.is_none())
    {
        None
    } else {
        members
            .iter()
            .filter_map(|member| member.sample_agreement)
            .max_by_key(|agreement| (agreement.meets_quorum(), agreement.reported))
    };
    let mut representative = members.remove(0);
    for member in members {
        representative.advisory &= member.advisory;
        representative.merge_cited_lines(&member);
        if representative.suggestion.is_none() {
            representative.suggestion = member.suggestion;
        }
        representative.reviewer_ids.extend(member.reviewer_ids);
        representative.evidence_ids.extend(member.evidence_ids);
        representative
            .rule_attributions
            .extend(member.rule_attributions);
        representative.sources.extend(member.sources);
        representative
            .restated_fingerprints
            .push(member.fingerprint);
        representative
            .restated_fingerprints
            .extend(member.restated_fingerprints);
    }
    representative.sample_agreement = agreement;
    for list in [
        &mut representative.reviewer_ids,
        &mut representative.evidence_ids,
        &mut representative.sources,
        &mut representative.restated_fingerprints,
    ] {
        list.sort();
        list.dedup();
    }
    representative.rule_attributions.sort();
    representative.rule_attributions.dedup();
    representative
}

/// Words too common in review rationales to say what a defect is.
const COMMON_WORDS: &[&str] = &[
    "the", "and", "for", "this", "that", "with", "when", "which", "from", "into", "are", "was",
    "can", "may", "could", "would", "should", "will", "not", "but", "its", "has", "have", "been",
    "than", "then", "there", "here", "also", "any", "all", "only", "line", "code", "function",
];

/// A finding's own text, without the further ones joined with it.
fn own_text(text: &str) -> &str {
    text.split(ADDITIONAL_RATIONALE).next().unwrap_or(text)
}

fn rationale_words(text: &str) -> std::collections::BTreeSet<String> {
    own_text(text)
        .split(|character: char| !(character.is_alphanumeric() || character == '_'))
        .map(str::to_lowercase)
        .filter(|word| word.chars().count() >= 3 && !COMMON_WORDS.contains(&word.as_str()))
        .collect()
}

/// Word overlap of two rationales (Jaccard), from 0 to 1.
fn rationale_similarity(left: &str, right: &str) -> f64 {
    let left = rationale_words(left);
    let right = rationale_words(right);
    let union = left.union(&right).count();
    if union == 0 {
        return 0.0;
    }
    left.intersection(&right).count() as f64 / union as f64
}

/// Prefer a located report, then higher severity, then higher confidence, then fingerprint.
fn representative_order(left: &Finding, right: &Finding) -> std::cmp::Ordering {
    right
        .line
        .is_some()
        .cmp(&left.line.is_some())
        .then_with(|| severity_rank(right.severity).cmp(&severity_rank(left.severity)))
        .then_with(|| right.confidence.cmp(&left.confidence))
        .then_with(|| left.fingerprint.cmp(&right.fingerprint))
}

fn severity_rank(severity: Severity) -> u8 {
    match severity {
        Severity::Critical => 5,
        Severity::High => 4,
        Severity::Medium => 3,
        Severity::Low => 2,
        Severity::Info => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finding(fingerprint: &str, path: &str, line: Option<u32>, severity: Severity) -> Finding {
        Finding {
            rating: None,
            known: None,
            cited_lines: Vec::new(),
            restated_fingerprints: Vec::new(),
            suggestion: None,
            id: format!("find_{fingerprint}"),
            fingerprint: fingerprint.into(),
            category: "concurrency".into(),
            severity,
            confidence: Some(80),
            rationale: format!("rationale {fingerprint}"),
            path: Some(path.into()),
            line,
            provenance: "model_inference".into(),
            reviewer_ids: vec!["correctness".into()],
            evidence_ids: Vec::new(),
            rule_attributions: Vec::new(),
            sample_agreement: None,
            advisory: false,
            sources: Vec::new(),
        }
    }

    fn said(fingerprint: &str, line: u32, category: &str, rationale: &str) -> Finding {
        Finding {
            known: None,
            cited_lines: Vec::new(),
            category: category.into(),
            rationale: rationale.into(),
            ..finding(fingerprint, "src/lib.rs", Some(line), Severity::High)
        }
    }

    fn reported(rationale: &str, severity: Severity) -> Finding {
        Finding {
            rationale: rationale.into(),
            severity,
            ..finding("sha256:place", "src/lib.rs", Some(4), severity)
        }
    }

    const DECIDED: &str =
        "The retry loop never resets the delay, so a later request waits longest.";
    const REWORDED: &str =
        "The delay of the retry loop is never reset, and a later request waits long.";
    const OTHER: &str = "The response body is logged with the access token still inside it.";

    #[test]
    fn a_decision_counts_for_the_same_problem_in_other_words() {
        let decided = DecidedFinding {
            text: Some(DECIDED.into()),
            severity: Some(Severity::Medium),
        };
        // The wording decides, also when the severity moved.
        assert_eq!(
            decision_covers(&decided, &reported(REWORDED, Severity::High), 30),
            Some(DecisionMatch::SameWording)
        );
    }

    #[test]
    fn a_decision_does_not_hide_another_problem_at_its_place() {
        let decided = DecidedFinding {
            text: Some(DECIDED.into()),
            severity: Some(Severity::Medium),
        };
        assert_eq!(
            decision_covers(&decided, &reported(OTHER, Severity::Medium), 30),
            None
        );
    }

    #[test]
    fn a_decision_without_a_text_counts_for_its_severity_only_and_says_it_is_old() {
        let decided = DecidedFinding {
            text: None,
            severity: Some(Severity::Medium),
        };
        assert_eq!(
            decision_covers(&decided, &reported(OTHER, Severity::Medium), 30),
            Some(DecisionMatch::Old)
        );
        assert_eq!(
            decision_covers(&decided, &reported(OTHER, Severity::High), 30),
            None
        );
    }

    #[test]
    fn a_decision_with_nothing_left_to_read_is_reported_again() {
        let decided = DecidedFinding::default();
        assert_eq!(
            decision_covers(&decided, &reported(DECIDED, Severity::Medium), 30),
            None
        );
    }

    #[test]
    fn a_text_joined_to_the_decided_one_is_not_what_was_decided() {
        let decided = DecidedFinding {
            text: Some(format!("{DECIDED}{ADDITIONAL_RATIONALE}{OTHER}")),
            severity: None,
        };
        assert_eq!(
            decision_covers(&decided, &reported(OTHER, Severity::Medium), 30),
            None
        );
    }

    #[test]
    fn meaning_joins_one_defect_reported_on_distant_lines() {
        let samples = || {
            vec![
                vec![said(
                    "a",
                    10,
                    "concurrency",
                    "The cache map is read without holding the lock, a data race",
                )],
                vec![said(
                    "b",
                    24,
                    "concurrency",
                    "Data race: the cache map is read without the lock held",
                )],
            ]
        };
        assert_eq!(
            merge_sampled_findings(samples(), 2, 2).len(),
            2,
            "location keeps them apart"
        );
        let merged = merge_sampled_findings_by(
            samples(),
            2,
            2,
            SampleGrouping::Meaning,
            DEFAULT_SAMPLE_SAME_WORDING,
        )
        .findings;
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].sample_agreement.unwrap().reported, 2);
    }

    #[test]
    fn meaning_keeps_two_different_defects_on_adjacent_lines_apart() {
        let samples = || {
            vec![
                vec![said(
                    "a",
                    10,
                    "security",
                    "User input reaches the SQL query unescaped",
                )],
                vec![said(
                    "b",
                    11,
                    "performance",
                    "Allocates a vector on every iteration of the loop",
                )],
            ]
        };
        assert_eq!(
            merge_sampled_findings_by(samples(), 2, 2, SampleGrouping::Location, 0)
                .findings
                .len(),
            1,
            "place alone joins them"
        );
        assert_eq!(merge_sampled_findings(samples(), 2, 2).len(), 2);
        assert_eq!(
            merge_sampled_findings_by(
                samples(),
                2,
                2,
                SampleGrouping::Meaning,
                DEFAULT_SAMPLE_SAME_WORDING
            )
            .findings
            .len(),
            2
        );
    }

    #[test]
    fn meaning_does_not_join_alike_reports_beyond_its_window_or_in_other_files() {
        let far = vec![
            vec![said(
                "a",
                10,
                "concurrency",
                "The cache map is read without holding the lock",
            )],
            vec![said(
                "b",
                10 + MEANING_LINE_WINDOW + 1,
                "concurrency",
                "The cache map is read without holding the lock",
            )],
        ];
        assert_eq!(
            merge_sampled_findings_by(
                far,
                2,
                2,
                SampleGrouping::Meaning,
                DEFAULT_SAMPLE_SAME_WORDING
            )
            .findings
            .len(),
            2
        );
        let mut other = said(
            "b",
            10,
            "concurrency",
            "The cache map is read without holding the lock",
        );
        other.path = Some("src/other.rs".into());
        let files = vec![
            vec![said(
                "a",
                10,
                "concurrency",
                "The cache map is read without holding the lock",
            )],
            vec![other],
        ];
        assert_eq!(
            merge_sampled_findings_by(
                files,
                2,
                2,
                SampleGrouping::Meaning,
                DEFAULT_SAMPLE_SAME_WORDING
            )
            .findings
            .len(),
            2
        );
    }

    #[test]
    fn rationale_similarity_ignores_case_punctuation_and_common_words() {
        assert!(rationale_similarity("The Lock is NOT held.", "lock held") > 0.99);
        assert_eq!(rationale_similarity("", "lock"), 0.0);
    }

    #[test]
    fn a_single_sample_is_returned_unchanged_without_agreement() {
        let only = vec![finding("a", "src/lib.rs", Some(10), Severity::High)];
        let merged = merge_sampled_findings(vec![only.clone()], 1, 1);
        assert_eq!(merged, only);
    }

    #[test]
    fn nearby_lines_in_the_same_file_merge_across_samples() {
        let merged = merge_sampled_findings(
            vec![
                vec![finding("a", "src/lib.rs", Some(10), Severity::Medium)],
                vec![finding("b", "src/lib.rs", Some(13), Severity::High)],
                vec![finding("c", "src/lib.rs", Some(40), Severity::High)],
            ],
            3,
            2,
        );
        assert_eq!(merged.len(), 2);
        let repeated = merged.iter().find(|f| f.fingerprint == "b").unwrap();
        assert_eq!(
            repeated.sample_agreement,
            Some(SampleAgreement {
                reported: 2,
                samples: 3,
                quorum: 2
            })
        );
        assert!(repeated.sample_agreement.unwrap().meets_quorum());
        let single = merged.iter().find(|f| f.fingerprint == "c").unwrap();
        assert_eq!(single.sample_agreement.unwrap().reported, 1);
        assert!(!single.sample_agreement.unwrap().meets_quorum());
    }

    #[test]
    fn a_report_between_two_defects_joins_the_nearer_one() {
        let merged = merge_sampled_findings(
            vec![
                vec![
                    finding("z", "src/lib.rs", Some(1), Severity::High),
                    finding("a", "src/lib.rs", Some(5), Severity::High),
                ],
                vec![finding("m", "src/lib.rs", Some(2), Severity::High)],
            ],
            2,
            2,
        );
        let reported = |line| {
            merged
                .iter()
                .find(|f| f.line == Some(line))
                .map(|f| f.sample_agreement.unwrap().reported)
        };
        assert_eq!(merged.len(), 2);
        assert_eq!(reported(5), Some(1), "line 5 stays a single report");
        assert_eq!(
            reported(1).or(reported(2)),
            Some(2),
            "lines 1 and 2 merged into one finding"
        );
    }

    #[test]
    fn a_far_report_processed_first_does_not_take_a_nearer_reports_group() {
        let merged = merge_sampled_findings(
            vec![
                vec![finding("m", "src/lib.rs", Some(2), Severity::High)],
                vec![
                    finding("a", "src/lib.rs", Some(5), Severity::High),
                    finding("z", "src/lib.rs", Some(1), Severity::High),
                ],
            ],
            2,
            2,
        );
        let line5 = merged.iter().find(|f| f.line == Some(5)).unwrap();
        assert_eq!(line5.sample_agreement.unwrap().reported, 1);
        assert_eq!(merged.len(), 2);
    }

    #[test]
    fn different_files_do_not_merge() {
        let merged = merge_sampled_findings(
            vec![
                vec![finding("a", "src/lib.rs", Some(10), Severity::High)],
                vec![finding("b", "src/other.rs", Some(10), Severity::High)],
            ],
            2,
            2,
        );
        assert_eq!(merged.len(), 2);
    }

    #[test]
    fn a_group_takes_one_report_per_sample() {
        let merged = merge_sampled_findings(
            vec![
                vec![
                    finding("a", "src/lib.rs", Some(10), Severity::High),
                    finding("b", "src/lib.rs", Some(11), Severity::Low),
                ],
                vec![finding("c", "src/lib.rs", Some(10), Severity::High)],
            ],
            2,
            2,
        );
        assert_eq!(merged.len(), 2);
        let reported: Vec<u32> = merged
            .iter()
            .map(|f| f.sample_agreement.unwrap().reported)
            .collect();
        assert_eq!(reported.iter().sum::<u32>(), 3);
    }

    #[test]
    fn a_located_report_represents_a_line_less_one_with_the_same_fingerprint() {
        let merged = merge_sampled_findings(
            vec![
                vec![finding("a", "src/lib.rs", None, Severity::Critical)],
                vec![finding("a", "src/lib.rs", Some(7), Severity::Medium)],
            ],
            2,
            2,
        );
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].line, Some(7));
        assert_eq!(merged[0].sample_agreement.unwrap().reported, 2);
    }

    #[test]
    fn line_less_reports_merge_only_by_fingerprint() {
        let merged = merge_sampled_findings(
            vec![
                vec![finding("a", "src/lib.rs", None, Severity::High)],
                vec![finding("b", "src/lib.rs", None, Severity::High)],
            ],
            2,
            2,
        );
        assert_eq!(merged.len(), 2);
    }

    #[test]
    fn merging_is_independent_of_sample_order() {
        let first = vec![finding("a", "src/lib.rs", Some(10), Severity::Medium)];
        let second = vec![finding("b", "src/lib.rs", Some(12), Severity::High)];
        let forward = merge_sampled_findings(vec![first.clone(), second.clone()], 2, 2);
        let backward = merge_sampled_findings(vec![second, first], 2, 2);
        assert_eq!(forward, backward);
    }

    #[test]
    fn agreement_counts_every_configured_sample_when_one_failed() {
        let merged = merge_sampled_findings(
            vec![vec![finding("a", "src/lib.rs", Some(10), Severity::High)]],
            3,
            2,
        );
        assert_eq!(
            merged[0].sample_agreement,
            Some(SampleAgreement {
                reported: 1,
                samples: 3,
                quorum: 2
            })
        );
    }

    #[test]
    fn the_default_quorum_is_a_strict_majority() {
        assert_eq!(default_sample_quorum(1), 1);
        assert_eq!(default_sample_quorum(2), 2);
        assert_eq!(default_sample_quorum(3), 2);
        assert_eq!(default_sample_quorum(5), 3);
    }

    #[test]
    fn restatements_from_different_reviewers_merge_into_the_most_severe() {
        let mut correctness = said("a", 40, "logic", "cancelled booking reminders are deleted once per calendar reference, repeating delete calls");
        correctness.severity = Severity::Medium;
        let mut consistency = said("b", 52, "logic", "delete calls for reminders repeat once per calendar reference of the cancelled booking");
        consistency.reviewer_ids = vec!["consistency".into()];
        consistency.sample_agreement = Some(SampleAgreement {
            reported: 3,
            samples: 3,
            quorum: 3,
        });
        let other = said("c", 41, "security", "token written to the log unredacted");
        let merged = group_restatements(vec![correctness, consistency, other]);
        assert_eq!(merged.len(), 2);
        let restated = merged
            .iter()
            .find(|finding| finding.fingerprint == "b")
            .unwrap();
        assert_eq!(restated.severity, Severity::High);
        assert_eq!(restated.restated_fingerprints, vec!["a".to_string()]);
        assert_eq!(
            restated.reviewer_ids,
            vec!["consistency".to_string(), "correctness".to_string()]
        );
        // the unsampled correctness report makes the group unsampled: it blocks
        assert_eq!(restated.sample_agreement, None);
        assert!(merged
            .iter()
            .any(|finding| finding.fingerprint == "c" && finding.restated_fingerprints.is_empty()));
    }

    #[test]
    fn restatement_is_transitive_and_order_independent() {
        let findings = vec![
            said(
                "a",
                10,
                "logic",
                "retry loop never stops when the server closes the connection",
            ),
            said("b", 12, "logic", "an unrelated name"),
            said(
                "c",
                14,
                "logic",
                "the retry loop never stops after the connection closes",
            ),
        ];
        let forward = group_restatements(findings.clone());
        let mut reversed = findings;
        reversed.reverse();
        assert_eq!(forward, group_restatements(reversed));
        assert_eq!(
            forward.len(),
            1,
            "a-b and b-c are nearby with one category: one defect"
        );
        let mut absorbed = forward[0].restated_fingerprints.clone();
        absorbed.sort();
        assert_eq!(absorbed.len(), 2);
    }

    #[test]
    fn distinct_defects_and_other_files_stay_apart() {
        let mut elsewhere = said(
            "b",
            10,
            "logic",
            "retry loop never stops when the server closes the connection",
        );
        elsewhere.path = Some("src/other.rs".into());
        let findings = vec![
            said(
                "a",
                10,
                "logic",
                "retry loop never stops when the server closes the connection",
            ),
            elsewhere,
            said(
                "c",
                200,
                "logic",
                "retry loop never stops when the server closes the connection",
            ),
            said("d", 11, "security", "secret written to the log unredacted"),
        ];
        assert_eq!(group_restatements(findings.clone()).len(), 4);
        assert!(group_restatements(findings)
            .iter()
            .all(|finding| finding.restated_fingerprints.is_empty()));
    }

    #[test]
    fn a_group_stays_advisory_only_while_every_member_is() {
        let mut advisory = said(
            "a",
            10,
            "logic",
            "retry loop never stops when the server closes the connection",
        );
        advisory.advisory = true;
        let blocking = said(
            "b",
            11,
            "logic",
            "the retry loop never stops after the server closes the connection",
        );
        let merged = group_restatements(vec![advisory, blocking]);
        assert_eq!(merged.len(), 1);
        assert!(!merged[0].advisory);
    }

    #[test]
    fn a_group_takes_the_best_sample_agreement_of_its_members() {
        let mut weak = said(
            "a",
            10,
            "logic",
            "retry loop never stops when the server closes the connection",
        );
        weak.sample_agreement = Some(SampleAgreement {
            reported: 1,
            samples: 3,
            quorum: 2,
        });
        let mut strong = said(
            "b",
            11,
            "logic",
            "the retry loop never stops after the server closes the connection",
        );
        strong.severity = Severity::Low;
        strong.sample_agreement = Some(SampleAgreement {
            reported: 2,
            samples: 3,
            quorum: 2,
        });
        let merged = group_restatements(vec![weak, strong]);
        assert_eq!(merged[0].fingerprint, "a");
        assert!(merged[0].meets_sample_quorum());
    }

    #[test]
    fn findings_that_name_the_same_cause_merge_by_default_wherever_they_sit() {
        assert_eq!(FindingGrouping::default(), FindingGrouping::Subject);
        let merged = group_findings(
            vec![
                said(
                    "a",
                    12,
                    "security",
                    "The access token is written to the debug log in plain text whenever the upload request fails",
                ),
                said(
                    "b",
                    240,
                    "security",
                    "Plain text access token written to the debug log after a failed upload request is retried",
                ),
            ],
            FindingGrouping::default(),
        );
        assert_eq!(merged.len(), 1, "{merged:?}");
        assert_eq!(merged[0].restated_fingerprints.len(), 1);
    }

    #[test]
    fn the_same_subject_needs_the_same_file_and_category() {
        let other_file = Finding {
            path: Some("src/other.rs".into()),
            ..said(
                "b",
                12,
                "security",
                "The access token is written to the debug log in plain text whenever the upload request fails",
            )
        };
        for second in [
            other_file,
            said(
                "c",
                30,
                "reliability",
                "The access token is written to the debug log in plain text whenever the upload request fails",
            ),
        ] {
            let merged = group_findings(
                vec![
                    said(
                        "a",
                        12,
                        "security",
                        "The access token is written to the debug log in plain text whenever the upload request fails",
                    ),
                    second,
                ],
                FindingGrouping::Subject,
            );
            assert_eq!(merged.len(), 2, "{merged:?}");
        }
    }

    #[test]
    fn two_different_defects_stay_apart_even_on_one_line_or_side_by_side() {
        for (line, category) in [(12, "concurrency"), (12, "security"), (14, "concurrency")] {
            let merged = group_findings(
                vec![
                    said(
                        "a",
                        12,
                        "concurrency",
                        "The cache lock is released before the shared counter is updated, so concurrent writers lose increments",
                    ),
                    said(
                        "b",
                        line,
                        category,
                        "The retry loop never stops when the server keeps answering with an error status, exhausting the worker pool",
                    ),
                ],
                FindingGrouping::Subject,
            );
            assert_eq!(merged.len(), 2, "line {line}, {category}: {merged:?}");
        }
    }

    /// #225: a second problem at one place disappeared under the first.
    #[test]
    fn different_problems_at_one_place_get_their_own_identity() {
        const PIPE: &str = "The log writer blocks forever when the destination is a named pipe without a reader, because the open has no cancellation";
        const LINK: &str = "An existing symbolic link at that path lets an untrusted step overwrite another file with command output and change its permissions";
        const PIPE_AGAIN: &str = "Opening the destination blocks forever when it is a named pipe without a reader; the log writer has no cancellation";
        let at = |severity, rationale: &str| Finding {
            severity,
            ..said(&"5".repeat(64), 80, "correctness", rationale)
        };
        let separate = |findings| separate_problems(findings, |_| false);
        let place = "5".repeat(64);
        let found = separate(vec![
            at(Severity::Medium, LINK),
            at(Severity::High, PIPE),
            at(Severity::Low, PIPE_AGAIN),
        ]);
        assert_eq!(found[1].fingerprint, place, "the most severe keeps it");
        assert_eq!(found[2].fingerprint, place, "the same problem, reworded");
        assert_ne!(found[0].fingerprint, place);
        assert_eq!(found[0].id, crate::finding_id(&found[0].fingerprint));

        // The same words give the same identity, in any order of the findings.
        let again = separate(vec![at(Severity::High, PIPE), at(Severity::Medium, LINK)]);
        assert_eq!(again[1].fingerprint, found[0].fingerprint);
        assert_eq!(group_findings(again, FindingGrouping::Subject).len(), 2);

        // A carried finding keeps the identity it had, also below another.
        let carried = separate_problems(
            vec![at(Severity::High, PIPE), at(Severity::Low, LINK)],
            |finding| finding.rationale == LINK,
        );
        assert_eq!(carried[1].fingerprint, place);
        assert_ne!(carried[0].fingerprint, place);

        // Few words are the same only when all are.
        let short = separate(vec![
            at(Severity::High, "The first bug drops a result."),
            at(Severity::High, "the FIRST bug drops a result"),
            at(Severity::High, "The second bug drops a result."),
        ]);
        assert_eq!(short[0].fingerprint, short[1].fingerprint);
        assert_ne!(short[0].fingerprint, short[2].fingerprint);
    }

    #[test]
    fn short_rationales_that_differ_in_one_word_stay_apart() {
        let merged = group_findings(
            vec![
                said("a", 1, "correctness", "The first bug drops a result."),
                said("b", 2, "correctness", "The second bug drops a result."),
            ],
            FindingGrouping::Subject,
        );
        assert_eq!(merged.len(), 2, "{merged:?}");
    }

    #[test]
    fn fingerprint_grouping_still_merges_nothing_else() {
        let findings = vec![
            said(
                "a",
                12,
                "security",
                "The access token is written to the debug log in plain text whenever the upload request fails",
            ),
            said(
                "b",
                240,
                "security",
                "Plain text access token written to the debug log after a failed upload request is retried",
            ),
        ];
        assert_eq!(
            group_findings(findings, FindingGrouping::Fingerprint).len(),
            2
        );
    }

    const LOCK: &str = "The cache map is read without holding the lock, a data race";
    const LEAK: &str = "Every failed request leaves its temporary file behind on disk";
    const LOCK_AGAIN: &str =
        "Two threads can race on the cache map because nobody takes the lock before the lookup";

    fn joined(texts: &[&str], grouping: SampleGrouping, same_wording: u8) -> SampledFindings {
        let samples = texts
            .iter()
            .enumerate()
            .map(|(index, text)| {
                vec![said(
                    &format!("f{index}"),
                    10 + index as u32,
                    "correctness",
                    text,
                )]
            })
            .collect::<Vec<_>>();
        let count = samples.len() as u32;
        merge_sampled_findings_by(samples, count, 2, grouping, same_wording)
    }

    /// #237: the second of two problems at one place was dropped.
    #[test]
    fn different_problems_at_one_place_stay_two_findings() {
        for grouping in [SampleGrouping::Location, SampleGrouping::Meaning] {
            let result = joined(&[LOCK, LEAK, LEAK], grouping, DEFAULT_SAMPLE_SAME_WORDING);
            let reported = |text: &str| {
                let of_text: Vec<_> = result
                    .findings
                    .iter()
                    .filter(|finding| finding.rationale == text)
                    .map(|finding| finding.sample_agreement.unwrap().reported)
                    .collect();
                assert_eq!(of_text.len(), 1, "{grouping:?} {text}");
                of_text[0]
            };
            assert_eq!((reported(LOCK), reported(LEAK)), (1, 2), "{grouping:?}");
            assert_eq!(result.kept_apart, 1, "{grouping:?}");
        }
    }

    #[test]
    fn a_shared_fingerprint_does_not_join_different_problems() {
        let samples = vec![
            vec![said("same", 10, "correctness", LOCK)],
            vec![said("same", 10, "correctness", LEAK)],
        ];
        let result = merge_sampled_findings_by(samples, 2, 2, SampleGrouping::Location, 15);
        assert_eq!((result.findings.len(), result.kept_apart), (2, 1));
    }

    #[test]
    fn a_joined_text_in_other_words_stays_readable() {
        let result = joined(&[LOCK, LOCK_AGAIN], SampleGrouping::Location, 15);
        assert_eq!((result.findings.len(), result.kept_apart), (1, 0));
        let finding = &result.findings[0];
        assert_eq!(finding.sample_agreement.unwrap().reported, 2);
        assert_eq!(
            finding.rationale,
            format!("{LOCK}{ADDITIONAL_RATIONALE}{LOCK_AGAIN}")
        );
        // The further text is for reading; it does not blur what is compared.
        assert_eq!(rationale_words(&finding.rationale), rationale_words(LOCK));
        // The same in nearly the same words is not repeated.
        let close = "The cache map is read without holding the lock: a data race here";
        let result = joined(&[LOCK, close, LOCK], SampleGrouping::Location, 15);
        assert_eq!(result.findings.len(), 1);
        assert!(!result.findings[0].rationale.contains(ADDITIONAL_RATIONALE));
    }

    #[test]
    fn the_limit_decides_and_zero_joins_by_place_alone() {
        let by_place = joined(&[LOCK, LEAK], SampleGrouping::Location, 0);
        assert_eq!((by_place.findings.len(), by_place.kept_apart), (1, 0));
        assert!(by_place.findings[0].rationale.contains(LEAK));
        let strict = joined(&[LOCK, LOCK_AGAIN], SampleGrouping::Location, 100);
        assert_eq!((strict.findings.len(), strict.kept_apart), (2, 1));
        let same = joined(&[LOCK, LOCK], SampleGrouping::Location, 100);
        assert_eq!((same.findings.len(), same.kept_apart), (1, 0));
    }

    #[test]
    fn a_place_taken_by_the_same_answer_is_not_counted_as_kept_apart() {
        for same_wording in [0, 15] {
            let samples = vec![
                vec![said("a", 10, "correctness", LOCK)],
                vec![
                    said("b", 10, "correctness", LOCK),
                    said("c", 11, "correctness", LEAK),
                ],
            ];
            let grouping = SampleGrouping::Location;
            let result = merge_sampled_findings_by(samples, 2, 2, grouping, same_wording);
            assert_eq!((result.findings.len(), result.kept_apart), (2, 0));
        }
    }

    #[test]
    fn a_text_that_names_both_problems_does_not_join_them() {
        let both = format!("{LOCK}. {LEAK}");
        for texts in [[LOCK, &both, LEAK], [&both, LOCK, LEAK]] {
            let result = joined(&texts, SampleGrouping::Location, 15);
            assert_eq!((result.findings.len(), result.kept_apart), (2, 1));
            assert!(result.findings.iter().all(|finding| finding
                .sample_agreement
                .unwrap()
                .reported
                < 3));
        }
    }

    #[test]
    fn texts_without_words_have_to_be_the_same() {
        let different = joined(&["x < 0", "y > 1"], SampleGrouping::Location, 15);
        assert_eq!((different.findings.len(), different.kept_apart), (2, 1));
        let with_more = format!("x < 0{ADDITIONAL_RATIONALE}{LEAK}");
        let same = joined(&["x < 0", &with_more], SampleGrouping::Location, 15);
        assert_eq!((same.findings.len(), same.kept_apart), (1, 0));
    }

    #[test]
    fn reports_at_different_places_are_not_counted_as_kept_apart() {
        let samples = vec![
            vec![said("a", 10, "correctness", LOCK)],
            vec![said("b", 90, "correctness", LEAK)],
        ];
        let result = merge_sampled_findings_by(samples, 2, 2, SampleGrouping::Location, 15);
        assert_eq!((result.findings.len(), result.kept_apart), (2, 0));
    }
}
