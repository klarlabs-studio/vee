use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

mod base_gate;
mod strictness;
pub use strictness::{
    strictest_folder, Mode, ModeReport, PathMode, Present, Strictness, Written, LOWERED,
    PASSED_OVER,
};
pub mod lifecycle;
pub mod packs;
pub mod paths;
pub mod ports;
pub mod sampling;
pub mod severity;
pub use lifecycle::{ActorName, FindingStatusChange, Reason, RuleApprovalStatus};
pub use packs::{PackReference, PolicyPack};
pub use sampling::{
    decision_covers, decision_covers_shown, group_findings, group_restatements,
    merge_sampled_findings, merge_sampled_findings_by, separate_problems, DecidedFinding,
    DecisionMatch, FindingGrouping, SampleAgreement, SampleGrouping, SampledFindings,
    ADDITIONAL_RATIONALE, DEFAULT_DECISION_SAME_WORDING, DEFAULT_SAMPLE_SAME_WORDING,
};

pub const SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Critical,
    High,
    Medium,
    Low,
    Info,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Critical => "critical",
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
            Self::Info => "info",
        }
    }

    /// Higher is more severe.
    pub fn rank(self) -> u8 {
        match self {
            Self::Critical => 4,
            Self::High => 3,
            Self::Medium => 2,
            Self::Low => 1,
            Self::Info => 0,
        }
    }
}

/// A minimum severity for findings in selected paths or categories
/// ([ADR 0018](../../docs/adr/0018-fixed-finding-rubric-and-severity-floors.md)).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SeverityFloor {
    /// Path globs; when set, the finding's path must match one of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
    /// Categories; when set, the finding's category must be one of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub categories: Vec<String>,
    pub minimum: Severity,
}

impl SeverityFloor {
    /// The floor's selectors, for gate reasons: `paths a/**, b/**; categories security`.
    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        if !self.paths.is_empty() {
            parts.push(format!("paths {}", self.paths.join(", ")));
        }
        if !self.categories.is_empty() {
            parts.push(format!("categories {}", self.categories.join(", ")));
        }
        parts.join("; ")
    }

    pub fn applies_to(&self, finding: &Finding) -> bool {
        let path_matches = self.paths.is_empty()
            || finding
                .path
                .as_deref()
                .is_some_and(|path| self.paths.iter().any(|pattern| glob_matches(pattern, path)));
        let category_matches = self.categories.is_empty()
            || self
                .categories
                .iter()
                .any(|category| category.eq_ignore_ascii_case(&finding.category));
        path_matches && category_matches
    }
}

const MAX_SEVERITY_FLOORS: usize = 64;
const MAX_FLOOR_SELECTORS: usize = 256;

/// Each floor selects by paths, categories or both, with bounded, non-empty patterns.
pub fn validate_severity_floors(label: &str, floors: &[SeverityFloor]) -> Result<(), String> {
    if floors.len() > MAX_SEVERITY_FLOORS {
        return Err(format!(
            "{label}.severity_floors has more than {MAX_SEVERITY_FLOORS} floors"
        ));
    }
    for floor in floors {
        if floor.paths.is_empty() && floor.categories.is_empty() {
            return Err(format!(
                "{label}.severity_floors entries must select paths or categories"
            ));
        }
        if floor.paths.len() + floor.categories.len() > MAX_FLOOR_SELECTORS
            || floor.paths.iter().chain(&floor.categories).any(|value| {
                value.trim().is_empty() || value.len() > 512 || value.chars().any(char::is_control)
            })
        {
            return Err(format!(
                "{label}.severity_floors has an empty, invalid, or too long path or category"
            ));
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GateStatus {
    Pass,
    Block,
    Incomplete,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FindingStatus {
    Open,
    Verified,
    Refuted,
    Resolved,
    Waived,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum FindingFeedbackLabel {
    Confirmed,
    FalsePositive,
    Actionable,
    NotActionable,
    /// The finding repeats another one, named by `duplicate_of` (#165). It
    /// counts as neither accepted nor rejected.
    Duplicate,
    /// The finding is true, but not worth a change (#165).
    NotWorthChanging,
}

impl FindingFeedbackLabel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Confirmed => "confirmed",
            Self::FalsePositive => "false_positive",
            Self::Actionable => "actionable",
            Self::NotActionable => "not_actionable",
            Self::Duplicate => "duplicate",
            Self::NotWorthChanging => "not_worth_changing",
        }
    }
}

/// Who gave a label, as they declared it (#165). Self-declared: it keeps
/// people's and agents' labels apart, it proves nothing about who gave it.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum FeedbackSource {
    /// A person; every label from before #165 is one.
    #[default]
    Person,
    /// An agent, named by the record's `reviewer`.
    Agent,
}

impl FeedbackSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Person => "person",
            Self::Agent => "agent",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct FindingFeedback {
    pub schema_version: u32,
    pub feedback_id: String,
    pub finding_id: String,
    pub snapshot_id: String,
    pub label: FindingFeedbackLabel,
    pub reason: String,
    /// The person's or the agent's name.
    pub reviewer: String,
    /// Whether a person or an agent gave the label, as declared (#165).
    #[serde(default)]
    pub source: FeedbackSource,
    /// The finding a `duplicate` label says this one repeats (#165).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duplicate_of: Option<String>,
    pub created_at: String,
}

/// A label to store (#165).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewFindingFeedback {
    pub finding_id: String,
    pub snapshot_id: String,
    pub label: FindingFeedbackLabel,
    pub reason: Reason,
    pub reviewer: ActorName,
    pub source: FeedbackSource,
    pub duplicate_of: Option<String>,
}

impl FindingFeedback {
    /// Whether a person gave this label. Everything that learns or decides
    /// from labels counts only these unless asked otherwise (#165).
    pub fn by_person(&self) -> bool {
        self.source == FeedbackSource::Person
    }

    /// Whether quorum, rule mining and the category history learn from this
    /// label: a person's, saying the finding was right or wrong. A duplicate
    /// and "true, but not worth a change" say neither (#165).
    pub fn counts_for_learning(&self) -> bool {
        self.by_person()
            && !matches!(
                self.label,
                FindingFeedbackLabel::Duplicate | FindingFeedbackLabel::NotWorthChanging
            )
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuleApproval {
    pub schema_version: u32,
    pub approval_id: String,
    #[serde(default = "default_rule_approval_version")]
    pub version: u32,
    pub candidate_id: String,
    pub evidence_digest: String,
    #[serde(default)]
    pub source_feedback_ids: Vec<String>,
    #[serde(default)]
    pub activated_at_unix: Option<i64>,
    pub category: String,
    pub feedback_label: FindingFeedbackLabel,
    pub scope: String,
    pub instruction: String,
    pub approver: String,
    pub approval_reason: String,
    #[serde(default)]
    pub supersedes_approval_id: Option<String>,
    #[serde(default)]
    pub expires_at_unix: Option<i64>,
    pub created_at: String,
    /// Derived from `events` and expiry when loaded; see [`RuleApproval::status_at`].
    #[serde(default)]
    pub status: RuleApprovalStatus,
    pub events: Vec<RuleApprovalEvent>,
}

fn default_rule_approval_version() -> u32 {
    1
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuleApprovalEvent {
    pub event_id: String,
    pub event: String,
    pub actor: String,
    pub reason: String,
    pub created_at: String,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VerificationStatus {
    Passed,
    Failed,
    TimedOut,
    Incomplete,
}

/// Durable webhook claim result. An expired or released claim may be retried;
/// a completed delivery is never claimed again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WebhookClaim {
    Acquired { lease_token: String },
    InProgress,
    AlreadyProcessed,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct VerificationProfile {
    pub executable: String,
    /// Declared network behavior of the configured check. `local` is an
    /// operator assertion; it does not provide OS-level network isolation.
    #[serde(default)]
    pub egress: ProviderEgress,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env_allowlist: Vec<String>,
    #[serde(default = "default_timeout")]
    pub timeout_seconds: u64,
    #[serde(default = "default_verification_output_limit")]
    pub output_limit_bytes: usize,
    /// Treat this profile as a trusted static analyzer whose stdout is SARIF 2.1.0.
    /// Results on changed lines whose level is listed in `block_levels` block the gate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sarif: Option<SarifAnalyzerConfig>,
}

/// Gate policy for a SARIF-producing verification profile.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SarifAnalyzerConfig {
    /// SARIF result levels that block the gate when reported on a changed line.
    /// An empty list makes the analyzer advisory.
    #[serde(default)]
    pub block_levels: Vec<SarifLevel>,
}

/// SARIF 2.1.0 result level.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case")]
pub enum SarifLevel {
    Error,
    Warning,
    Note,
    None,
}

/// One analyzer result located on a changed line of the verified snapshot.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AnalyzerFinding {
    /// `analyzer:<profile>:<fingerprint prefix>`; appears in gate `blocking_findings`.
    pub id: String,
    /// Digest of profile, rule, path, and the trimmed source line; stable across line shifts.
    pub fingerprint: String,
    pub rule_id: String,
    pub level: SarifLevel,
    pub path: String,
    pub line: u64,
    pub message: String,
}

/// Results of one SARIF analyzer run, restricted to the run's snapshot changes.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AnalyzerReport {
    pub schema_version: u32,
    pub run_id: String,
    pub profile_id: String,
    pub snapshot_id: String,
    /// Tool names and versions from the SARIF `driver` objects.
    pub tools: Vec<String>,
    /// False when the run produced no valid SARIF; the gate then treats the
    /// analyzer as incomplete.
    pub parsed: bool,
    pub problem: Option<String>,
    pub findings: Vec<AnalyzerFinding>,
    pub results_total: usize,
    /// Results the tool itself marked as suppressed (SARIF `suppressions` with an
    /// accepted or unspecified status); they never block.
    pub results_suppressed: usize,
    /// Results outside the snapshot's changed lines (pre-existing issues).
    pub results_outside_changes: usize,
    pub limitations: Vec<String>,
}

/// Resolve configured environment variable names from the invoking process.
/// Values stay out of repository configuration and persisted config digests.
pub fn resolve_environment_allowlist<F>(
    names: &[String],
    mut lookup: F,
) -> Result<Vec<(String, String)>, String>
where
    F: FnMut(&str) -> Option<String>,
{
    let mut seen = std::collections::BTreeSet::new();
    let mut resolved = Vec::new();
    for name in names {
        if name.is_empty() || name.contains('=') || name.contains('\0') {
            return Err("environment allowlist contains an invalid variable name".into());
        }
        if !seen.insert(name) {
            return Err(format!("environment allowlist repeats variable {name}"));
        }
        if let Some(value) = lookup(name) {
            resolved.push((name.clone(), value));
        }
    }
    Ok(resolved)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct VerificationRun {
    pub schema_version: u32,
    pub run_id: String,
    pub snapshot_id: String,
    pub profile_id: String,
    #[serde(default)]
    pub finding_id: Option<String>,
    /// Package or test targets selected from the snapshot's impact assessment.
    #[serde(default)]
    pub targets: Vec<String>,
    pub command_digest: String,
    pub status: VerificationStatus,
    pub exit_code: Option<i32>,
    pub stdout_digest: String,
    pub stderr_digest: String,
    #[serde(default)]
    pub stdout_artifact: Option<ArtifactReference>,
    #[serde(default)]
    pub stderr_artifact: Option<ArtifactReference>,
}

/// Bounded metadata view used by local analytics without loading stored logs.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct VerificationSummary {
    pub run_id: String,
    pub snapshot_id: String,
    pub profile_id: String,
    pub status: String,
    pub created_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ArtifactReference {
    pub digest: String,
    pub path: String,
    pub size_bytes: u64,
}

#[derive(Clone, Debug)]
pub struct VerificationExecution {
    pub run: VerificationRun,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

fn default_verification_output_limit() -> usize {
    1_048_576
}

impl FindingStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Verified => "verified",
            Self::Refuted => "refuted",
            Self::Resolved => "resolved",
            Self::Waived => "waived",
        }
    }

    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "open" => Ok(Self::Open),
            "verified" => Ok(Self::Verified),
            "refuted" => Ok(Self::Refuted),
            "resolved" => Ok(Self::Resolved),
            "waived" => Ok(Self::Waived),
            other => Err(format!("invalid finding status {other}")),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct FindingRecord {
    pub finding: Finding,
    #[serde(default)]
    pub assessments: Vec<Finding>,
    pub status: FindingStatus,
    pub status_reason: Option<String>,
    pub occurrence_count: u64,
    pub first_seen: String,
    pub last_seen: String,
    pub occurrences: Vec<FindingOccurrence>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReviewSummary {
    pub review_id: String,
    pub snapshot_id: String,
    pub status: String,
    pub created_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct FindingOccurrence {
    pub review_id: String,
    pub snapshot_id: String,
    pub observed_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Finding {
    pub id: String,
    pub fingerprint: String,
    pub category: String,
    pub severity: Severity,
    pub confidence: Option<u8>,
    pub rationale: String,
    pub path: Option<String>,
    pub line: Option<u32>,
    pub provenance: String,
    /// How the severity came about (ADR 0085). Not part of the finding's
    /// identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rating: Option<severity::Rating>,
    /// Reviewer IDs that independently reported this finding in the current review.
    #[serde(default)]
    pub reviewer_ids: Vec<String>,
    #[serde(default)]
    pub evidence_ids: Vec<String>,
    /// Human-approved rule candidates explicitly attributed by a reviewer.
    /// These links are claims from model output, constrained to approvals supplied to that run.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rule_attributions: Vec<RuleAttribution>,
    /// Agreement across a sampled reviewer's runs; absent for unsampled reviewers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_agreement: Option<SampleAgreement>,
    /// Reported only by advisory reviewers: shown, but never blocks the gate.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub advisory: bool,
    /// A reviewer's replacement for the finding's lines, published as a
    /// suggestion a person can commit. Not part of the finding's identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<FindingSuggestion>,
    /// Web pages the reviewer cited for this finding (ADR 0054). Not part of
    /// the finding's identity.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<String>,
    /// Fingerprints of other findings of the same review that restated this
    /// one and were merged into it (`review.finding_grouping`: `subject`, the
    /// default, or `meaning`).
    /// Not part of the finding's identity.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub restated_fingerprints: Vec<String>,
    /// The reviewer's claim that the finding is already known (#169), such
    /// as a limit the pull request's text names. A claim from model output
    /// about untrusted text: it may move a finding of medium or lower that
    /// does not block to its own list, and never anything else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known: Option<KnownFinding>,
    /// Code outside the finding's own line that its reviewer says it rests
    /// on, as Vee checked it (#212). Not part of the finding's identity.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cited_lines: Vec<CitedLine>,
}

/// The most lines a finding may cite, and the most characters kept of each.
pub const MAX_CITED_LINES: usize = 10;
pub const MAX_CITED_LINE_CHARS: usize = 500;

/// The version of a file a cited line is in.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CitedVersion {
    /// With the change.
    #[default]
    After,
    /// Without it, such as a line the change removes.
    Before,
}

/// A line of code a finding rests on, and what Vee found when it looked.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct CitedLine {
    pub path: String,
    pub quote: String,
    #[serde(default)]
    pub version: CitedVersion,
    /// Why the citation does not support the finding; absent when it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<CitationProblem>,
}

/// Why a cited line does not support a finding.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CitationProblem {
    /// The cited version of the file has no such line, or there is no such
    /// file.
    NotInVersion,
    /// The line may exist, but the reviewer was not shown it.
    NotShown,
    /// The reviewer was shown nothing of the finding's own file, so it cannot
    /// know what is on the line it names.
    FileNotShown,
}

/// Why a reviewer says a finding is already known (#169).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum KnownFinding {
    /// The pull request's title or description names this as a limit.
    StatedLimit {
        /// The words of the pull request's text that name it, quoted.
        quote: String,
    },
    /// The base branch has the same defect: the change did not bring it.
    /// Vee keeps this claim only when `quote` is a line of substance in the
    /// base version of the finding's file. It never changes the gate.
    InBase {
        /// The line of the base version that has the same defect.
        quote: String,
    },
}

/// Replace lines `line..=end_line` of the finding's file with `replacement`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FindingSuggestion {
    pub end_line: u32,
    /// The new text of those lines, without a trailing newline; empty deletes them.
    pub replacement: String,
}

/// The most lines a suggestion may replace or contain.
pub const MAX_SUGGESTION_LINES: u32 = 30;
/// The most bytes a suggestion's replacement may hold.
pub const MAX_SUGGESTION_BYTES: usize = 4096;

impl FindingSuggestion {
    /// A reviewer's suggestion for a finding at `line`, or `None` when it
    /// cannot be published safely: a range that ends before it starts or is
    /// too long, oversized or binary text, or text holding Vee's own markers.
    pub fn accepted(line: u32, end_line: Option<u32>, replacement: &str) -> Option<Self> {
        let end_line = end_line.unwrap_or(line);
        let replacement = replacement
            .strip_suffix('\n')
            .unwrap_or(replacement)
            .replace("\r\n", "\n");
        let forged_marker = ["vee:fingerprint", "vee:idempotency", "vee:moved"]
            .iter()
            .any(|marker| replacement.contains(marker));
        let usable = end_line >= line
            && end_line - line < MAX_SUGGESTION_LINES
            && replacement.len() <= MAX_SUGGESTION_BYTES
            && replacement.lines().count() <= MAX_SUGGESTION_LINES as usize
            && !replacement.contains('\0')
            && !replacement.contains('\r')
            && !forged_marker;
        usable.then_some(Self {
            end_line,
            replacement,
        })
    }
}

impl Finding {
    /// The cited line that keeps this finding from blocking the gate, or `None`
    /// when it may block (#212).
    ///
    /// A finding whose own file was not shown never blocks. Otherwise one cited
    /// line that holds is enough: a wrong citation beside a right one does not
    /// take the weight off a finding, since Vee cannot tell which of them it
    /// rests on.
    pub fn unsupported_citation(&self) -> Option<&CitedLine> {
        let unseen = self
            .cited_lines
            .iter()
            .find(|cited| cited.problem == Some(CitationProblem::FileNotShown));
        if unseen.is_some() || self.cited_lines.iter().any(|cited| cited.problem.is_none()) {
            return unseen;
        }
        self.cited_lines.first()
    }

    /// Merge what another report of the same defect cites: one report whose
    /// citations hold is enough for the finding to stand.
    pub fn merge_cited_lines(&mut self, other: &Finding) {
        if self.unsupported_citation().is_some() && other.unsupported_citation().is_none() {
            self.cited_lines.clone_from(&other.cited_lines);
        }
    }

    /// Whether enough of a sampled reviewer's runs reported this finding for it to block.
    /// Unsampled findings always qualify.
    pub fn meets_sample_quorum(&self) -> bool {
        self.sample_agreement
            .is_none_or(|agreement| agreement.meets_quorum())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct RuleAttribution {
    /// Stable identity of the human-approved rule candidate.
    pub rule_id: String,
    /// Exact active approval version supplied to the reviewer.
    pub approval_id: String,
    /// Reviewer whose output reported this attribution; assigned by Vee.
    pub reviewer_id: String,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceKind {
    Source,
    StaticAnalysis,
    Test,
    ModelInference,
    DependencyPath,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceClassification {
    Observed,
    Inferred,
    Unknown,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceVerification {
    Unverified,
    Supported,
    Reproduced,
    Refuted,
    Inconclusive,
}

/// How many lines a finding may sit from the changed line its source
/// evidence anchors to (ADR 0075). The gate reads no source evidence span
/// wider than this as evidence of a finding's line.
pub const CHANGED_LINE_ANCHOR_WINDOW: u32 = 3;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Evidence {
    pub id: String,
    pub kind: EvidenceKind,
    pub provenance: String,
    pub source_path: String,
    pub start_line: Option<u32>,
    pub end_line: Option<u32>,
    pub content_digest: String,
    pub classification: EvidenceClassification,
    pub verification: EvidenceVerification,
}

/// Untrusted finding fields accepted from a reviewer provider. Identity, lifecycle,
/// and provenance are assigned by Vee after parsing this transport contract.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProviderFinding {
    pub category: String,
    pub severity: Severity,
    pub confidence: Option<u8>,
    pub rationale: String,
    pub path: Option<String>,
    pub line: Option<u32>,
    #[serde(default)]
    pub rule_attributions: Vec<ProviderRuleAttribution>,
    #[serde(default)]
    pub suggestion: Option<ProviderSuggestion>,
    /// Web pages the finding relies on (ADR 0054); filtered on normalization.
    #[serde(default)]
    pub sources: Vec<String>,
    /// The reviewer's claim that the finding is already known (#169).
    #[serde(default)]
    pub known: Option<KnownFinding>,
    /// Code elsewhere the finding rests on (#212); Vee checks every line.
    #[serde(default)]
    pub cited_lines: Vec<ProviderCitedLine>,
    /// Answers to the closed questions of ADR 0085. Kept raw: bad answers
    /// never invalidate the findings.
    #[serde(default)]
    pub facts: serde_json::Value,
}

/// Untrusted citation from a reviewer.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProviderCitedLine {
    pub path: String,
    pub quote: String,
    #[serde(default)]
    pub version: Option<CitedVersion>,
}

/// Untrusted replacement text from a reviewer for the finding's lines.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProviderSuggestion {
    #[serde(default)]
    pub end_line: Option<u32>,
    pub replacement: String,
}

/// Untrusted provider claim; the application accepts it only if the exact pair
/// was in the active, in-scope guidance supplied for this review.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProviderRuleAttribution {
    pub rule_id: String,
    pub approval_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProviderFindingsOutput {
    pub schema_version: u32,
    pub findings: Vec<ProviderFinding>,
    /// The reviewer's answers about findings carried from an earlier review
    /// (ADR 0079, #188), asked only when a request lists carried findings.
    /// Kept raw: `parse_carried_verdicts` reads them entry by entry, so a bad
    /// answer to this side question never invalidates the findings.
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    pub carried_verdicts: serde_json::Value,
}

/// A reviewer's answer about one finding an earlier review carried: still
/// there at the new head, fixed, or unsure. Untrusted model output: Vee
/// drops a carried finding only on `fixed` with a quote it verifies itself.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CarriedVerdict {
    pub finding_id: String,
    pub verdict: CarriedVerdictKind,
    /// For `fixed`: a line of the new head's changed lines that fixes it,
    /// copied exactly.
    #[serde(default)]
    pub quote: Option<String>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CarriedVerdictKind {
    Present,
    Fixed,
    Unsure,
}

/// The valid carried verdicts of provider output, read entry by entry: an
/// entry that is not a valid verdict counts as no answer, and output that
/// does not parse has none.
pub fn parse_carried_verdicts(bytes: &[u8]) -> Vec<CarriedVerdict> {
    let Ok(output) = serde_json::from_slice::<ProviderFindingsOutput>(bytes) else {
        return Vec::new();
    };
    output
        .carried_verdicts
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| serde_json::from_value(entry.clone()).ok())
                .collect()
        })
        .unwrap_or_default()
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct GateDecision {
    pub schema_version: u32,
    pub decision_id: String,
    pub snapshot_id: String,
    #[serde(default)]
    pub effective_config_digest: String,
    pub policy_digest: String,
    pub status: GateStatus,
    pub blocking_findings: Vec<String>,
    pub verification_run_ids: Vec<String>,
    pub evidence_digest: String,
    pub reasons: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay_inputs: Option<GateReplayInputs>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct GateReplayInputs {
    pub schema_version: u32,
    pub policy: Policy,
    pub reviewer_policies: std::collections::BTreeMap<String, ReviewerPolicy>,
    pub complete: bool,
    pub verification_runs: Vec<VerificationRun>,
    pub waivers: Vec<Waiver>,
    /// The wording, in percent, a waiver had to share with its finding. Absent
    /// in decisions from before, which matched by identity alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiver_same_wording: Option<u8>,
    #[serde(default)]
    pub evidence: Vec<Evidence>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub analyzer_reports: Vec<AnalyzerReport>,
    pub evaluation_time_unix: i64,
}

/// A waiver applies only to one finding fingerprint in one immutable snapshot and expires.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Waiver {
    pub schema_version: u32,
    pub id: String,
    pub finding_fingerprint: String,
    pub snapshot_id: String,
    pub reason: String,
    pub author: String,
    pub provenance: String,
    pub created_at_unix: i64,
    pub expires_at_unix: i64,
    /// What the waived finding said; absent in waivers from before it was
    /// stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finding_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finding_severity: Option<Severity>,
}

#[derive(Clone, Copy, Debug)]
pub struct WaiverEvaluation<'a> {
    pub records: &'a [Waiver],
    pub evaluation_time_unix: i64,
    /// The wording, in percent, a waiver has to share with a finding of its
    /// identity. `None` matches by identity alone, to replay a decision that
    /// was made that way.
    pub same_wording: Option<u8>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Policy {
    pub block_severities: Vec<Severity>,
    pub minimum_confidence: u8,
    pub required_review_complete: bool,
    pub required_verifications: Vec<String>,
    /// Required verification profiles that are SARIF analyzers, with the result
    /// levels that block. Omitted when empty so earlier decisions replay unchanged.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub analyzer_block_levels: std::collections::BTreeMap<String, Vec<SarifLevel>>,
    /// Minimum severities by path or category. Omitted when empty so earlier
    /// decisions replay unchanged.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub severity_floors: Vec<SeverityFloor>,
    /// Stricter modes for some paths. Omitted when empty, as above.
    #[serde(default, skip_serializing_if = "Strictness::is_empty")]
    pub strictness: Strictness,
}

impl Policy {
    /// The severity the gate evaluates: the reported severity, raised to the
    /// highest matching floor. Floors never lower a severity.
    pub fn effective_severity(&self, finding: &Finding) -> Severity {
        self.raising_floor(finding)
            .map_or(finding.severity, |floor| floor.minimum)
    }

    /// Whether severity, confidence and agreement let a finding block, by this
    /// policy or that of a reviewer that reported it. Whether the code it
    /// rests on holds is asked apart, so that Vee can name the findings that do
    /// not block for that reason alone (#212).
    fn would_block(
        &self,
        reviewer_policies: &std::collections::BTreeMap<String, ReviewerPolicy>,
        finding: &Finding,
    ) -> bool {
        let confidence = finding.confidence.unwrap_or(0);
        !finding.advisory
            && finding.meets_sample_quorum()
            && (self.blocks_at(&self.block_severities, finding)
                && confidence >= self.minimum_confidence
                || self.folder_would_block(finding, confidence)
                || finding.reviewer_ids.iter().any(|reviewer_id| {
                    reviewer_policies.get(reviewer_id).is_some_and(|reviewer| {
                        self.blocks_at(&reviewer.block_severities, finding)
                            && confidence >= reviewer.minimum_confidence
                    })
                }))
    }

    fn folder_would_block(&self, finding: &Finding, confidence: u8) -> bool {
        self.strictness
            .mode_of(finding.path.as_deref())
            .is_some_and(|mode| {
                self.blocks_at(&mode.severities(), finding)
                    && confidence >= Mode::confidence(self.minimum_confidence)
            })
    }

    /// The findings that would block, but rest on code that is not there or
    /// that their reviewer was not shown.
    pub fn held_by_citations<'a>(
        &'a self,
        reviewer_policies: &'a std::collections::BTreeMap<String, ReviewerPolicy>,
        findings: &'a [Finding],
    ) -> impl Iterator<Item = &'a Finding> {
        findings.iter().filter(move |finding| {
            finding.unsupported_citation().is_some() && self.would_block(reviewer_policies, finding)
        })
    }

    /// Whether `severities` blocks this finding: some severity from the reported
    /// one up to the effective one is in the list. Raising a severity therefore
    /// never moves a finding out of a list with gaps, such as `[high]` alone.
    pub fn blocks_at(&self, severities: &[Severity], finding: &Finding) -> bool {
        let (low, high) = (
            finding.severity.rank(),
            self.effective_severity(finding).rank(),
        );
        severities
            .iter()
            .any(|severity| (low..=high).contains(&severity.rank()))
    }

    /// The first floor with the highest minimum above the reported severity.
    pub fn raising_floor(&self, finding: &Finding) -> Option<&SeverityFloor> {
        self.severity_floors
            .iter()
            .filter(|floor| {
                floor.minimum.rank() > finding.severity.rank() && floor.applies_to(finding)
            })
            .fold(None, |best: Option<&SeverityFloor>, floor| match best {
                Some(current) if current.minimum.rank() >= floor.minimum.rank() => Some(current),
                _ => Some(floor),
            })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReviewerPolicy {
    pub block_severities: Vec<Severity>,
    pub minimum_confidence: u8,
}

#[derive(Clone, Copy, Debug)]
pub struct GateDigests<'a> {
    pub effective_config_digest: &'a str,
    pub policy_digest: &'a str,
}

#[derive(Clone, Copy, Debug)]
pub struct GateEvidence<'a> {
    pub verification_runs: &'a [VerificationRun],
    pub source_evidence: &'a [Evidence],
    /// Reports derived from SARIF analyzer runs on this snapshot.
    pub analyzer_reports: &'a [AnalyzerReport],
}

#[derive(Clone, Copy, Debug)]
pub struct GateEvaluationOptions<'a> {
    pub waiver_evaluation: WaiverEvaluation<'a>,
    pub reviewer_policies: &'a std::collections::BTreeMap<String, ReviewerPolicy>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SnapshotFile {
    pub path: String,
    pub mode: u32,
    pub content_digest: String,
    pub status: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChangeSet {
    pub schema_version: u32,
    pub base_oid: Option<String>,
    pub head_oid: Option<String>,
    pub scope: String,
    pub files: Vec<SnapshotFile>,
    #[serde(default)]
    pub warnings: Vec<String>,
    pub digest: String,
}

impl ChangeSet {
    pub fn from_entries(
        base_oid: Option<String>,
        head_oid: Option<String>,
        scope: impl Into<String>,
        mut files: Vec<SnapshotFile>,
    ) -> Self {
        files.sort_by(|a, b| a.path.cmp(&b.path));
        let base_oid = base_oid.filter(|oid| !oid.is_empty());
        let head_oid = head_oid.filter(|oid| !oid.is_empty());
        let scope = scope.into();
        let canonical = serde_json::to_vec(&(
            SCHEMA_VERSION,
            base_oid.as_deref(),
            head_oid.as_deref(),
            scope.as_str(),
            &files,
        ))
        .expect("serializing snapshot manifest");
        let lfs_pointer_count = files
            .iter()
            .filter(|file| file.status == "lfs_pointer")
            .count();
        Self {
            schema_version: SCHEMA_VERSION,
            base_oid,
            head_oid,
            scope,
            files,
            warnings: if lfs_pointer_count == 0 {
                Vec::new()
            } else {
                vec![format!(
                    "{lfs_pointer_count} Git LFS pointer(s) were captured as pointer files; object contents were not fetched"
                )]
            },
            digest: digest(&canonical),
        }
    }
}

/// Identify the canonical Git LFS pointer header without fetching its object.
pub fn is_lfs_pointer(content: &[u8]) -> bool {
    content.starts_with(b"version https://git-lfs.github.com/spec/v1\n")
}

pub fn digest(bytes: &[u8]) -> String {
    format!("sha256:{}", hex(&Sha256::digest(bytes)))
}

/// Whether `value` is `sha256:` followed by 64 lowercase hex digits.
pub fn is_sha256_digest(value: &str) -> bool {
    value
        .strip_prefix("sha256:")
        .is_some_and(|hex| hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

/// The ID a finding is shown with, from its fingerprint.
pub(crate) fn finding_id(fingerprint: &str) -> String {
    format!("find_{}", &fingerprint[7..19])
}

pub fn fingerprint(category: &str, path: Option<&str>, anchor: &str) -> String {
    let key = format!(
        "{}\0{}\0{}",
        category.trim().to_lowercase(),
        path.unwrap_or("").replace('\\', "/"),
        anchor.trim()
    );
    digest(key.as_bytes())
}

/// Normalize untrusted provider output into model-inference findings.
/// Providers cannot self-assert static or reproduced evidence and cannot choose identity hashes.
/// Most sources one finding keeps, and the longest source kept (ADR 0054).
pub const MAX_FINDING_SOURCES: usize = 5;
pub const MAX_SOURCE_CHARS: usize = 2_048;

/// A finding's cited sources: distinct `https` URLs, in order, at most
/// [`MAX_FINDING_SOURCES`]. Anything else is dropped.
fn cited_sources(sources: Vec<String>) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    for source in sources {
        let source = source.trim();
        let valid = source.chars().count() <= MAX_SOURCE_CHARS
            && url::Url::parse(source)
                .is_ok_and(|url| url.scheme() == "https" && url.host_str().is_some());
        if valid && !kept.iter().any(|existing| existing == source) {
            kept.push(source.to_owned());
        }
        if kept.len() == MAX_FINDING_SOURCES {
            break;
        }
    }
    kept
}

pub fn normalize_provider_findings(
    findings: Vec<Finding>,
    repository_root: &Path,
) -> Result<Vec<Finding>, String> {
    normalize_provider_findings_with_anchor(findings, repository_root, |_| Ok(None))
}

/// Normalize findings while resolving optional code anchors from the immutable source snapshot.
/// The domain owns identity construction; adapters supply only captured source context.
pub fn normalize_provider_findings_with_anchor<F>(
    findings: Vec<Finding>,
    repository_root: &Path,
    mut resolve_anchor: F,
) -> Result<Vec<Finding>, String>
where
    F: FnMut(&Finding) -> Result<Option<String>, String>,
{
    use std::path::Component;
    let mut normalized = Vec::with_capacity(findings.len());
    for mut finding in findings {
        finding.sources = cited_sources(std::mem::take(&mut finding.sources));
        if finding.category.trim().is_empty() || finding.rationale.trim().is_empty() {
            return Err("provider finding must include category and rationale".into());
        }
        if finding
            .confidence
            .is_some_and(|confidence| confidence > 100)
        {
            return Err("provider finding confidence must be 0..=100".into());
        }
        if let Some(raw) = finding.path.take() {
            // Models sometimes cite `dir/../other/file`. Resolve `.` and `..`
            // lexically; a path that climbs above the root, or is absolute,
            // escapes the repository. One that resolves to the root itself
            // (`.`, `dir/..`) names no file, so the finding stays unanchored.
            let mut parts: Vec<String> = Vec::new();
            for component in Path::new(raw.as_str()).components() {
                match component {
                    Component::Normal(part) => parts.push(part.to_string_lossy().into_owned()),
                    Component::CurDir => {}
                    Component::ParentDir if parts.pop().is_some() => {}
                    Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                        return Err(format!("provider finding path escapes repository: {raw}"));
                    }
                }
            }
            if !parts.is_empty() {
                let path = parts.join("/").replace('\\', "/");
                let absolute = repository_root.join(path.as_str());
                if let Ok(canonical_root) = crate::paths::canonicalize(repository_root) {
                    if let Ok(canonical_parent) =
                        crate::paths::canonicalize(absolute.parent().unwrap_or(repository_root))
                    {
                        if !canonical_parent.starts_with(canonical_root) {
                            return Err(format!(
                                "provider finding path escapes repository through symlink: {path}"
                            ));
                        }
                    }
                }
                finding.path = Some(path);
            }
        }
        if finding.line == Some(0) {
            return Err("provider finding line must be positive".into());
        }
        // A suggestion replaces lines of the finding's file, so it needs both.
        if finding.path.is_none() || finding.line.is_none() {
            finding.suggestion = None;
        }
        let anchor = resolve_anchor(&finding)?.unwrap_or_else(|| finding.rationale.clone());
        let stable_fingerprint = fingerprint(&finding.category, finding.path.as_deref(), &anchor);
        finding.fingerprint = stable_fingerprint.clone();
        finding.id = finding_id(&stable_fingerprint);
        finding.provenance = "model_inference".into();
        normalized.push(finding);
    }
    normalized.sort_by(|a, b| a.fingerprint.cmp(&b.fingerprint));
    Ok(normalized)
}

/// The severity of a provider finding: decided from its facts, or the
/// reviewer's own without usable ones.
fn rated(
    reviewers: Severity,
    path: Option<&str>,
    answers: serde_json::Value,
) -> (Severity, severity::Rating) {
    match severity::SeverityFacts::from_provider(answers) {
        Some(facts) => {
            let decided = severity::decide_severity(&facts, path);
            let rating = severity::Rating::Facts {
                facts,
                lowered: decided.lowered,
            };
            (decided.severity, rating)
        }
        None => (reviewers, severity::Rating::Reviewer),
    }
}

pub fn parse_provider_findings(
    bytes: &[u8],
    repository_root: &Path,
) -> Result<Vec<Finding>, String> {
    parse_provider_findings_with_anchor(bytes, repository_root, |_| Ok(None))
}

pub fn parse_provider_findings_with_anchor<F>(
    bytes: &[u8],
    repository_root: &Path,
    resolve_anchor: F,
) -> Result<Vec<Finding>, String>
where
    F: FnMut(&Finding) -> Result<Option<String>, String>,
{
    let output: ProviderFindingsOutput = serde_json::from_slice(bytes)
        .map_err(|error| format!("provider output does not match findings schema v1: {error}"))?;
    if output.schema_version != 1 {
        return Err(format!(
            "unsupported provider findings schema version {}",
            output.schema_version
        ));
    }
    let findings = output
        .findings
        .into_iter()
        .map(|finding| {
            let (severity, rating) =
                rated(finding.severity, finding.path.as_deref(), finding.facts);
            Finding {
                rating: Some(rating),
                known: finding.known,
                cited_lines: finding
                    .cited_lines
                    .into_iter()
                    .filter(|cited| !cited.quote.trim().is_empty())
                    .take(MAX_CITED_LINES)
                    .map(|cited| CitedLine {
                        path: cited.path,
                        quote: cited.quote.chars().take(MAX_CITED_LINE_CHARS).collect(),
                        version: cited.version.unwrap_or_default(),
                        problem: None,
                    })
                    .collect(),
                restated_fingerprints: Vec::new(),
                id: String::new(),
                fingerprint: String::new(),
                category: finding.category,
                severity,
                confidence: finding.confidence,
                rationale: finding.rationale,
                path: finding.path,
                line: finding.line,
                provenance: "model_inference".into(),
                reviewer_ids: Vec::new(),
                evidence_ids: Vec::new(),
                rule_attributions: finding
                    .rule_attributions
                    .into_iter()
                    .map(|attribution| RuleAttribution {
                        rule_id: attribution.rule_id,
                        approval_id: attribution.approval_id,
                        reviewer_id: String::new(),
                    })
                    .collect(),
                sample_agreement: None,
                advisory: false,
                suggestion: match (finding.line, finding.suggestion) {
                    (Some(line), Some(suggestion)) if line > 0 => FindingSuggestion::accepted(
                        line,
                        suggestion.end_line,
                        &suggestion.replacement,
                    ),
                    _ => None,
                },
                sources: finding.sources,
            }
        })
        .collect();
    normalize_provider_findings_with_anchor(findings, repository_root, resolve_anchor)
}

/// The gate reason for a review whose required reviewers did not complete.
pub const INCOMPLETE_REVIEW_REASON: &str = "required review did not complete";
/// The start of the gate reason for required verification profiles that
/// have not run on the snapshot; the profile IDs follow, comma-separated.
pub const MISSING_VERIFICATION_REASON: &str =
    "required verification profiles incomplete for snapshot: ";

pub fn evaluate_gate(
    snapshot_id: &str,
    effective_config_digest: &str,
    policy_digest: &str,
    findings: &[Finding],
    policy: &Policy,
    complete: bool,
    evidence: GateEvidence<'_>,
) -> GateDecision {
    evaluate_gate_with_waivers(
        snapshot_id,
        GateDigests {
            effective_config_digest,
            policy_digest,
        },
        findings,
        policy,
        complete,
        evidence,
        WaiverEvaluation {
            records: &[],
            evaluation_time_unix: 0,
            same_wording: None,
        },
    )
}

pub fn evaluate_gate_with_waivers(
    snapshot_id: &str,
    digests: GateDigests<'_>,
    findings: &[Finding],
    policy: &Policy,
    complete: bool,
    evidence: GateEvidence<'_>,
    waiver_evaluation: WaiverEvaluation<'_>,
) -> GateDecision {
    evaluate_gate_with_waivers_and_reviewer_policies(
        snapshot_id,
        digests,
        findings,
        policy,
        complete,
        evidence,
        GateEvaluationOptions {
            waiver_evaluation,
            reviewer_policies: &std::collections::BTreeMap::new(),
        },
    )
}

pub fn evaluate_gate_with_waivers_and_reviewer_policies(
    snapshot_id: &str,
    digests: GateDigests<'_>,
    findings: &[Finding],
    policy: &Policy,
    complete: bool,
    gate_evidence: GateEvidence<'_>,
    options: GateEvaluationOptions<'_>,
) -> GateDecision {
    let GateEvaluationOptions {
        waiver_evaluation,
        reviewer_policies,
    } = options;
    let GateDigests {
        effective_config_digest,
        policy_digest,
    } = digests;
    let GateEvidence {
        verification_runs,
        source_evidence: evidence,
        analyzer_reports,
    } = gate_evidence;
    // Only reports for runs of required analyzer profiles on this snapshot count.
    let analyzer_reports: Vec<&AnalyzerReport> = analyzer_reports
        .iter()
        .filter(|report| {
            report.snapshot_id == snapshot_id
                && policy
                    .analyzer_block_levels
                    .contains_key(&report.profile_id)
                && verification_runs
                    .iter()
                    .any(|run| run.run_id == report.run_id && run.profile_id == report.profile_id)
        })
        .collect();
    // Whether a waiver was made about this finding, and not only about one
    // at its place (#237).
    let covers = |waiver: &Waiver, finding: &Finding| -> Option<DecisionMatch> {
        if finding.fingerprint != waiver.finding_fingerprint {
            return None;
        }
        match waiver_evaluation.same_wording {
            None => Some(DecisionMatch::SameWording),
            Some(percent) => decision_covers(
                &DecidedFinding {
                    text: waiver.finding_text.clone(),
                    severity: waiver.finding_severity,
                },
                finding,
                percent,
            ),
        }
    };
    // An analyzer's finding is a tool's rule at a line, not a model's wording,
    // and stays matched by identity.
    let analyzed = |waiver: &Waiver| {
        analyzer_reports
            .iter()
            .flat_map(|report| &report.findings)
            .find(|finding| finding.fingerprint == waiver.finding_fingerprint)
    };
    let mut applied_waivers: Vec<_> = waiver_evaluation
        .records
        .iter()
        .filter(|waiver| {
            waiver.schema_version == 1
                && waiver.snapshot_id == snapshot_id
                && waiver.created_at_unix <= waiver_evaluation.evaluation_time_unix
                && waiver.expires_at_unix > waiver_evaluation.evaluation_time_unix
                && (findings
                    .iter()
                    .any(|finding| covers(waiver, finding).is_some())
                    || analyzed(waiver).is_some())
        })
        .collect();
    applied_waivers.sort_by(|a, b| a.id.cmp(&b.id));
    let waived = |finding: &Finding| {
        applied_waivers
            .iter()
            .any(|waiver| covers(waiver, finding).is_some())
    };
    let waived_analyzer_findings: std::collections::BTreeSet<_> = applied_waivers
        .iter()
        .map(|waiver| waiver.finding_fingerprint.as_str())
        .collect();
    let meets_blocking_policy = |f: &Finding| {
        f.unsupported_citation().is_none() && policy.would_block(reviewer_policies, f)
    };
    let unlocated_blockers: Vec<String> = findings
        .iter()
        .filter(|finding| {
            meets_blocking_policy(finding)
                && (finding.path.is_none() || finding.line.is_none())
                && !waived(finding)
        })
        .map(|finding| finding.id.clone())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let unobserved_blockers: Vec<String> = findings
        .iter()
        .filter(|finding| {
            meets_blocking_policy(finding)
                && finding
                    .path
                    .as_ref()
                    .zip(finding.line)
                    .is_some_and(|(path, line)| {
                        !finding.evidence_ids.iter().any(|evidence_id| {
                            evidence.iter().any(|item| {
                                item.id == *evidence_id
                                    && item.kind == EvidenceKind::Source
                                    && item.classification == EvidenceClassification::Observed
                                    && item.source_path == *path
                                    && item.start_line.is_some_and(|start| {
                                        let end = item.end_line.unwrap_or(start);
                                        start <= line
                                            && line <= end
                                            && end - start <= CHANGED_LINE_ANCHOR_WINDOW
                                    })
                            })
                        })
                    })
                && !waived(finding)
        })
        .map(|finding| finding.id.clone())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let blocked: Vec<String> = findings
        .iter()
        .filter(|f| {
            meets_blocking_policy(f)
                && f.path.is_some()
                && f.line.is_some()
                && !unobserved_blockers.contains(&f.id)
                && !waived(f)
        })
        .map(|f| f.id.clone())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut verification_run_ids = Vec::new();
    let mut missing_verifications = Vec::new();
    for profile_id in &policy.required_verifications {
        match verification_runs.iter().find(|run| {
            run.finding_id.is_none()
                && run.targets.is_empty()
                && run.profile_id == *profile_id
                && run.snapshot_id == snapshot_id
        }) {
            Some(run) => {
                verification_run_ids.push(run.run_id.clone());
                let complete = if policy.analyzer_block_levels.contains_key(profile_id) {
                    // Analyzers commonly exit non-zero when they report results; the
                    // run is complete when it finished and produced valid SARIF.
                    matches!(
                        run.status,
                        VerificationStatus::Passed | VerificationStatus::Failed
                    ) && analyzer_reports
                        .iter()
                        .any(|report| report.run_id == run.run_id && report.parsed)
                } else {
                    run.status == VerificationStatus::Passed
                };
                if !complete {
                    missing_verifications.push(profile_id.clone());
                }
            }
            None => missing_verifications.push(profile_id.clone()),
        }
    }
    verification_run_ids.sort();
    missing_verifications.sort();
    let analyzer_blocked: Vec<String> = analyzer_reports
        .iter()
        .filter(|report| verification_run_ids.contains(&report.run_id))
        .flat_map(|report| {
            let levels = &policy.analyzer_block_levels[&report.profile_id];
            report
                .findings
                .iter()
                .filter(move |finding| levels.contains(&finding.level))
        })
        .filter(|finding| !waived_analyzer_findings.contains(finding.fingerprint.as_str()))
        .map(|finding| finding.id.clone())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    // Analyzer reports join the evidence digest only when present, so decisions
    // without analyzers keep their earlier identities.
    let evidence_digest = if analyzer_reports.is_empty() {
        digest(
            &serde_json::to_vec(&(verification_run_ids.as_slice(), &applied_waivers, evidence))
                .expect("serializing gate evidence records"),
        )
    } else {
        digest(
            &serde_json::to_vec(&(
                verification_run_ids.as_slice(),
                &applied_waivers,
                evidence,
                &analyzer_reports,
            ))
            .expect("serializing gate evidence records"),
        )
    };
    let verification_complete = missing_verifications.is_empty();
    let verification_reason = (!verification_complete).then(|| {
        format!(
            "{MISSING_VERIFICATION_REASON}{}",
            missing_verifications.join(", ")
        )
    });
    let (status, mut reasons) = if !complete && policy.required_review_complete {
        // Every incomplete cause, so the next step for each is clear (#168).
        (
            GateStatus::Incomplete,
            std::iter::once(INCOMPLETE_REVIEW_REASON.to_string())
                .chain(verification_reason)
                .collect(),
        )
    } else if let Some(reason) = verification_reason {
        (GateStatus::Incomplete, vec![reason])
    } else if !unlocated_blockers.is_empty() {
        (
            GateStatus::Incomplete,
            vec![format!(
                "blocking-policy findings lack a source path or line: {}",
                unlocated_blockers.join(", ")
            )],
        )
    } else if !unobserved_blockers.is_empty() {
        (
            GateStatus::Incomplete,
            vec![format!(
                "blocking-policy findings lack source evidence on a changed line: {}",
                unobserved_blockers.join(", ")
            )],
        )
    } else if !blocked.is_empty() || !analyzer_blocked.is_empty() {
        let mut reasons = Vec::new();
        if !blocked.is_empty() {
            reasons.push("unwaived findings meet blocking policy".to_string());
        }
        if !analyzer_blocked.is_empty() {
            reasons.push(format!(
                "trusted analyzers reported blocking results on changed lines: {}",
                analyzer_blocked.join(", ")
            ));
        }
        (GateStatus::Block, reasons)
    } else if !complete {
        (
            GateStatus::Incomplete,
            vec!["review did not complete".to_string()],
        )
    } else {
        (GateStatus::Pass, Vec::new())
    };
    // What a reader of a mode's gate needs besides (ADR 0089).
    let countable: Vec<&Finding> = findings
        .iter()
        .filter(|finding| {
            !finding.advisory
                && finding.meets_sample_quorum()
                && finding.unsupported_citation().is_none()
                && !waived(finding)
        })
        .collect();
    let notes = policy.mode_notes(status, blocked.len(), &countable, reviewer_policies);
    if status == GateStatus::Block {
        let mut reviewer_reasons = std::collections::BTreeSet::new();
        let mut floor_reasons = std::collections::BTreeSet::new();
        for finding in findings
            .iter()
            .filter(|finding| blocked.contains(&finding.id))
        {
            let severity = policy.effective_severity(finding);
            if let Some(floor) = policy.raising_floor(finding) {
                floor_reasons.insert(format!(
                    "severity floor ({}) raised finding {} from {} to {}",
                    floor.describe(),
                    finding.id,
                    finding.severity.as_str(),
                    severity.as_str()
                ));
            }
            for reviewer_id in &finding.reviewer_ids {
                if reviewer_policies
                    .get(reviewer_id)
                    .is_some_and(|reviewer_policy| {
                        policy.blocks_at(&reviewer_policy.block_severities, finding)
                            && finding.confidence.unwrap_or(0) >= reviewer_policy.minimum_confidence
                    })
                {
                    reviewer_reasons.insert(format!(
                        "reviewer {reviewer_id} policy blocked finding {}",
                        finding.id
                    ));
                }
            }
        }
        reasons.extend(floor_reasons);
        reasons.extend(reviewer_reasons);
    }
    reasons.extend(notes);
    for waiver in &applied_waivers {
        let finding = findings
            .iter()
            .find_map(|finding| Some((finding.id.as_str(), covers(waiver, finding)?)))
            .or_else(|| {
                analyzed(waiver).map(|finding| (finding.id.as_str(), DecisionMatch::SameWording))
            });
        if let Some((finding_id, matched)) = finding {
            let (old, why) = match matched {
                DecisionMatch::Old => ("old ", " (made before its finding's text was stored)"),
                DecisionMatch::SameWording => ("", ""),
            };
            reasons.push(format!(
                "{old}waiver {} applied to finding {} until {}{why}",
                waiver.id, finding_id, waiver.expires_at_unix
            ));
        }
    }
    let held: std::collections::BTreeSet<&str> = policy
        .held_by_citations(reviewer_policies, findings)
        .filter(|finding| !waived(finding))
        .map(|finding| finding.id.as_str())
        .collect();
    if !held.is_empty() {
        reasons.push(format!(
            "{}: {}",
            held_by_citations_reason(held.len()),
            held.into_iter().collect::<Vec<_>>().join(", ")
        ));
    }
    let status_name = match status {
        GateStatus::Pass => "pass",
        GateStatus::Block => "block",
        GateStatus::Incomplete => "incomplete",
    };
    let blocked: Vec<String> = blocked.into_iter().chain(analyzer_blocked).collect();
    let decision_id = digest(
        &serde_json::to_vec(&(
            snapshot_id,
            effective_config_digest,
            policy_digest,
            status_name,
            &blocked,
            &verification_run_ids,
            &evidence_digest,
            &reasons,
        ))
        .expect("serializing gate decision identity"),
    );
    GateDecision {
        schema_version: SCHEMA_VERSION,
        decision_id,
        snapshot_id: snapshot_id.to_string(),
        effective_config_digest: effective_config_digest.to_string(),
        policy_digest: policy_digest.to_string(),
        status,
        blocking_findings: blocked,
        verification_run_ids,
        evidence_digest,
        reasons,
        replay_inputs: Some(GateReplayInputs {
            schema_version: 1,
            policy: policy.clone(),
            reviewer_policies: reviewer_policies.clone(),
            complete,
            verification_runs: verification_runs.to_vec(),
            waivers: waiver_evaluation.records.to_vec(),
            evidence: evidence.to_vec(),
            analyzer_reports: analyzer_reports.into_iter().cloned().collect(),
            evaluation_time_unix: waiver_evaluation.evaluation_time_unix,
            waiver_same_wording: waiver_evaluation.same_wording,
        }),
    }
}

/// How many findings do not block because of what they cite, in one phrase for
/// the gate and the summary.
pub fn held_by_citations_reason(count: usize) -> String {
    if count == 1 {
        "1 finding does not block, because the code it rests on does not hold".into()
    } else {
        format!("{count} findings do not block, because the code they rest on does not hold")
    }
}

pub fn stale_gate_decision(
    snapshot_id: &str,
    effective_config_digest: &str,
    policy_digest: &str,
) -> GateDecision {
    let evidence_digest = digest(b"[]");
    let reasons =
        vec!["review is stale: source snapshot or effective configuration changed".into()];
    let decision_id = digest(
        &serde_json::to_vec(&(
            snapshot_id,
            effective_config_digest,
            policy_digest,
            "incomplete",
            &Vec::<String>::new(),
            &Vec::<String>::new(),
            &evidence_digest,
            &reasons,
        ))
        .expect("serializing stale gate decision identity"),
    );
    GateDecision {
        schema_version: SCHEMA_VERSION,
        decision_id,
        snapshot_id: snapshot_id.into(),
        effective_config_digest: effective_config_digest.into(),
        policy_digest: policy_digest.into(),
        status: GateStatus::Incomplete,
        blocking_findings: Vec::new(),
        verification_run_ids: Vec::new(),
        evidence_digest,
        reasons,
        replay_inputs: None,
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A relative program in the trusted configuration would still be the
    /// checkout's file. An MCP server started that way is not used, and no
    /// reviewer is given it.
    #[test]
    fn an_mcp_server_with_a_relative_command_is_not_used() {
        let yaml = "version: 1\nproviders:\n  p: { kind: claude_cli, executable: claude }\nmcp_servers:\n  docs: { command: docs-server, tools: [search] }\n  local: { command: ./tools/server, tools: [read] }\nreviewers:\n  r: { provider: p, instructions_file: r.md, mcp_servers: [docs, local] }\n";
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(".vee.yaml");
        std::fs::write(&path, yaml).unwrap();
        std::fs::write(directory.path().join("r.md"), "Review.\n").unwrap();
        let load = |trusted_yaml: &str| {
            RepositoryConfig::load_with_trust(
                &path,
                directory.path(),
                None,
                false,
                Some(TrustedSource {
                    source: "refs/heads/main at 1234567",
                    yaml: Some(trusted_yaml),
                    missing: None,
                    packs: &[],
                }),
            )
        };
        let config = load(yaml).unwrap();
        assert_eq!(config.mcp_servers.keys().collect::<Vec<_>>(), ["docs"]);
        assert_eq!(config.reviewers["r"].mcp_servers, ["docs"]);
        assert_eq!(config.trust.untrusted, ["mcp_servers.local.command"]);

        // A trusted configuration that does not parse trusts nothing.
        let error = load("version: [").unwrap_err();
        assert!(error.contains("refs/heads/main at 1234567"), "{error}");
    }

    /// A change under review must not decide which findings are joined away
    /// or which earlier decisions hide one (#237).
    #[test]
    fn the_wording_limits_come_from_the_trusted_configuration() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(".vee.yaml");
        std::fs::write(
            &path,
            "version: 1\nreview:\n  sample_same_wording: 100\n  decision_same_wording: 0\n",
        )
        .unwrap();
        let config = RepositoryConfig::load_with_trust(
            &path,
            directory.path(),
            None,
            false,
            Some(TrustedSource {
                source: "refs/heads/main at 1234567",
                yaml: Some("version: 1\nreview:\n  decision_same_wording: 40\n"),
                missing: None,
                packs: &[],
            }),
        )
        .unwrap();
        assert_eq!(config.review.sample_same_wording(), 15);
        assert_eq!(config.review.decision_same_wording(), 40);
        assert_eq!(
            config.trust.untrusted,
            ["review.decision_same_wording", "review.sample_same_wording"]
        );
    }

    #[test]
    fn environment_allowlist_resolves_only_named_host_values() {
        let values = |name: &str| match name {
            "VEE_TEST_TOKEN" => Some("secret-value".to_owned()),
            _ => None,
        };
        assert_eq!(
            resolve_environment_allowlist(
                &["VEE_TEST_TOKEN".into(), "OPTIONAL_MISSING".into()],
                values,
            )
            .unwrap(),
            vec![("VEE_TEST_TOKEN".into(), "secret-value".into())]
        );
        assert!(resolve_environment_allowlist(&["BAD=NAME".into()], |_| None).is_err());
    }

    fn finding(id: &str, severity: Severity, confidence: Option<u8>) -> Finding {
        Finding {
            rating: None,
            known: None,
            cited_lines: Vec::new(),
            restated_fingerprints: Vec::new(),
            suggestion: None,
            id: id.into(),
            fingerprint: id.into(),
            category: "correctness".into(),
            severity,
            confidence,
            rationale: String::new(),
            path: Some("src/lib.rs".into()),
            line: Some(1),
            provenance: "model_inference".into(),
            reviewer_ids: Vec::new(),
            evidence_ids: Vec::new(),
            rule_attributions: Vec::new(),
            sample_agreement: None,
            advisory: false,
            sources: Vec::new(),
        }
    }

    fn cited(problem: Option<CitationProblem>) -> CitedLine {
        CitedLine {
            path: "src/other.rs".into(),
            quote: "call()".into(),
            version: CitedVersion::After,
            problem,
        }
    }

    /// The gate counts and names what does not block only because of its
    /// citations: not what a human waived, and not what would not block anyway.
    #[test]
    fn the_gate_names_the_findings_that_only_their_citations_hold_back() {
        let policy = Policy {
            block_severities: vec![Severity::High],
            minimum_confidence: 80,
            required_review_complete: true,
            required_verifications: vec![],
            analyzer_block_levels: Default::default(),
            severity_floors: Vec::new(),
            strictness: Default::default(),
        };
        let reviewer_policies = std::collections::BTreeMap::from([(
            "strict".to_owned(),
            ReviewerPolicy {
                block_severities: vec![Severity::Medium],
                minimum_confidence: 80,
            },
        )]);
        let mut wrong = finding("wrong", Severity::High, Some(95));
        wrong.cited_lines = vec![cited(Some(CitationProblem::NotInVersion))];
        let mut unseen = finding("unseen", Severity::High, Some(95));
        unseen.cited_lines = vec![cited(None), cited(Some(CitationProblem::FileNotShown))];
        let mut by_its_reviewer = finding("by-its-reviewer", Severity::Medium, Some(95));
        by_its_reviewer.reviewer_ids = vec!["strict".into()];
        by_its_reviewer.cited_lines = wrong.cited_lines.clone();
        let mut minor = finding("minor", Severity::Low, Some(95));
        minor.cited_lines = wrong.cited_lines.clone();
        let mut unsure = finding("unsure", Severity::High, Some(10));
        unsure.cited_lines = wrong.cited_lines.clone();
        let mut waived = finding("waived", Severity::High, Some(95));
        waived.cited_lines = wrong.cited_lines.clone();
        let waiver = Waiver {
            schema_version: 1,
            id: "waiver-1".into(),
            finding_fingerprint: "waived".into(),
            snapshot_id: "snapshot".into(),
            reason: "known".into(),
            author: "a maintainer".into(),
            provenance: "human".into(),
            created_at_unix: 0,
            expires_at_unix: 100,
            finding_text: None,
            finding_severity: None,
        };
        let reasons = |findings: &[Finding]| {
            let decision = evaluate_gate_with_waivers_and_reviewer_policies(
                "snapshot",
                GateDigests {
                    effective_config_digest: "config",
                    policy_digest: "policy",
                },
                findings,
                &policy,
                true,
                GateEvidence {
                    verification_runs: &[],
                    source_evidence: &[],
                    analyzer_reports: &[],
                },
                GateEvaluationOptions {
                    waiver_evaluation: WaiverEvaluation {
                        records: std::slice::from_ref(&waiver),
                        evaluation_time_unix: 1,
                        same_wording: None,
                    },
                    reviewer_policies: &reviewer_policies,
                },
            );
            assert_eq!(decision.status, GateStatus::Pass, "{:?}", decision.reasons);
            assert!(decision.blocking_findings.is_empty());
            decision
                .reasons
                .into_iter()
                .filter(|reason| reason.contains("does not hold"))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            reasons(&[
                wrong.clone(),
                unseen,
                by_its_reviewer,
                minor.clone(),
                unsure,
                waived,
            ]),
            ["3 findings do not block, because the code they rest on does not hold: by-its-reviewer, unseen, wrong"]
        );
        assert_eq!(
            reasons(&[wrong]),
            ["1 finding does not block, because the code it rests on does not hold: wrong"]
        );
        assert!(reasons(&[minor]).is_empty());
    }

    /// Of two reports of one defect, the one that may block decides, whichever
    /// comes first.
    #[test]
    fn a_report_whose_citations_hold_is_enough_for_a_merged_finding() {
        let wrong = vec![cited(Some(CitationProblem::NotShown))];
        let right = vec![cited(None)];
        for (first, second, kept) in [
            (&wrong, &right, &right),
            (&right, &wrong, &right),
            (&wrong, &wrong, &wrong),
        ] {
            let mut merged = finding("merged", Severity::High, Some(95));
            merged.cited_lines.clone_from(first);
            let mut other = merged.clone();
            other.cited_lines.clone_from(second);
            merged.merge_cited_lines(&other);
            assert_eq!(&merged.cited_lines, kept);
        }
        // A report that cites nothing may block, so its silence wins as well.
        let mut merged = finding("merged", Severity::High, Some(95));
        merged.cited_lines = wrong;
        merged.merge_cited_lines(&finding("merged", Severity::High, Some(95)));
        assert!(merged.cited_lines.is_empty());
    }

    /// A reviewer's citations are untrusted: empty ones go, long ones are cut,
    /// and it cannot say itself that one holds.
    #[test]
    fn cited_lines_of_a_reviewer_are_bounded() {
        let mut lines = vec![serde_json::json!({"path": "a.rs", "quote": "  "})];
        lines.push(serde_json::json!({
            "path": "a.rs", "quote": "x".repeat(MAX_CITED_LINE_CHARS + 1), "version": "before",
        }));
        lines.extend(
            (0..MAX_CITED_LINES)
                .map(|n| serde_json::json!({"path": "a.rs", "quote": format!("line {n}")})),
        );
        let output = |lines: &[serde_json::Value]| {
            serde_json::json!({"schema_version": 1, "findings": [{
                "category": "correctness", "severity": "high", "confidence": 90,
                "rationale": "it breaks", "path": "src/lib.rs", "line": 1, "cited_lines": lines,
            }]})
            .to_string()
            .into_bytes()
        };
        let findings = parse_provider_findings(&output(&lines), Path::new("/")).unwrap();
        let kept = &findings[0].cited_lines;
        assert_eq!(kept.len(), MAX_CITED_LINES);
        assert_eq!(kept[0].quote.len(), MAX_CITED_LINE_CHARS);
        assert_eq!(kept[0].version, CitedVersion::Before);
        assert_eq!(
            (kept[1].quote.as_str(), kept[1].version),
            ("line 0", CitedVersion::After)
        );

        let claimed = serde_json::json!({"path": "a.rs", "quote": "x", "problem": null});
        assert!(parse_provider_findings(&output(&[claimed]), Path::new("/")).is_err());
    }

    fn observed_test_evidence(findings: &mut [Finding]) -> Vec<Evidence> {
        findings
            .iter_mut()
            .filter_map(|finding| {
                let path = finding.path.clone()?;
                let line = finding.line?;
                let id = format!("evidence-{}", finding.id);
                finding.evidence_ids = vec![id.clone()];
                Some(Evidence {
                    id,
                    kind: EvidenceKind::Source,
                    provenance: "source_snapshot_fixture".into(),
                    source_path: path,
                    start_line: Some(line),
                    end_line: Some(line),
                    content_digest: "sha256:fixture".into(),
                    classification: EvidenceClassification::Observed,
                    verification: EvidenceVerification::Unverified,
                })
            })
            .collect()
    }

    fn analyzer_run(run_id: &str, profile_id: &str, snapshot_id: &str) -> VerificationRun {
        VerificationRun {
            schema_version: 1,
            run_id: run_id.into(),
            snapshot_id: snapshot_id.into(),
            profile_id: profile_id.into(),
            finding_id: None,
            targets: vec![],
            command_digest: "sha256:command".into(),
            status: VerificationStatus::Failed,
            exit_code: Some(1),
            stdout_digest: "sha256:out".into(),
            stderr_digest: "sha256:err".into(),
            stdout_artifact: None,
            stderr_artifact: None,
        }
    }

    fn analyzer_report(run: &VerificationRun, level: SarifLevel) -> AnalyzerReport {
        AnalyzerReport {
            schema_version: 1,
            run_id: run.run_id.clone(),
            profile_id: run.profile_id.clone(),
            snapshot_id: run.snapshot_id.clone(),
            tools: vec!["lint 1".into()],
            parsed: true,
            problem: None,
            findings: vec![AnalyzerFinding {
                id: format!("analyzer:{}:000000000000", run.profile_id),
                fingerprint: format!("sha256:{}", run.profile_id),
                rule_id: "R1".into(),
                level,
                path: "src/lib.rs".into(),
                line: 2,
                message: "defect".into(),
            }],
            results_total: 1,
            results_suppressed: 0,
            results_outside_changes: 0,
            limitations: vec![],
        }
    }

    #[test]
    fn analyzer_results_block_only_for_required_profiles_on_the_gated_snapshot() {
        let policy = Policy {
            block_severities: vec![],
            minimum_confidence: 0,
            required_review_complete: true,
            required_verifications: vec!["lint".into()],
            analyzer_block_levels: [("lint".to_owned(), vec![SarifLevel::Error])].into(),
            severity_floors: Vec::new(),
            strictness: Default::default(),
        };
        let gate = |runs: &[VerificationRun], reports: &[AnalyzerReport]| {
            evaluate_gate(
                "snapshot",
                "config",
                "policy",
                &[],
                &policy,
                true,
                GateEvidence {
                    verification_runs: runs,
                    source_evidence: &[],
                    analyzer_reports: reports,
                },
            )
        };
        let lint = analyzer_run("run-lint", "lint", "snapshot");
        let blocked = gate(
            std::slice::from_ref(&lint),
            &[analyzer_report(&lint, SarifLevel::Error)],
        );
        assert_eq!(blocked.status, GateStatus::Block);
        assert_eq!(
            blocked.blocking_findings,
            vec!["analyzer:lint:000000000000"]
        );

        // A non-blocking level passes; the analyzer still counts as complete.
        let advisory = gate(
            std::slice::from_ref(&lint),
            &[analyzer_report(&lint, SarifLevel::Warning)],
        );
        assert_eq!(advisory.status, GateStatus::Pass);

        // Reports for other profiles or other snapshots are not trusted evidence.
        let other = analyzer_run("run-other", "other", "snapshot");
        let stale = analyzer_run("run-lint", "lint", "older-snapshot");
        let ignored = gate(
            std::slice::from_ref(&lint),
            &[
                AnalyzerReport {
                    findings: vec![],
                    ..analyzer_report(&lint, SarifLevel::Error)
                },
                analyzer_report(&other, SarifLevel::Error),
                analyzer_report(&stale, SarifLevel::Error),
            ],
        );
        assert_eq!(ignored.status, GateStatus::Pass);

        // Without a parsed report the required analyzer is incomplete, not passing.
        let missing = gate(std::slice::from_ref(&lint), &[]);
        assert_eq!(missing.status, GateStatus::Incomplete);
        let unparsed = gate(
            std::slice::from_ref(&lint),
            &[AnalyzerReport {
                parsed: false,
                ..analyzer_report(&lint, SarifLevel::Error)
            }],
        );
        assert_eq!(unparsed.status, GateStatus::Incomplete);

        // The decision replays from its recorded inputs alone.
        let inputs = blocked.replay_inputs.clone().unwrap();
        let replayed = evaluate_gate(
            "snapshot",
            "config",
            "policy",
            &[],
            &inputs.policy,
            inputs.complete,
            GateEvidence {
                verification_runs: &inputs.verification_runs,
                source_evidence: &inputs.evidence,
                analyzer_reports: &inputs.analyzer_reports,
            },
        );
        assert_eq!(replayed.decision_id, blocked.decision_id);
    }

    #[test]
    fn gate_blocks_only_configured_severity_at_confidence_threshold() {
        let policy = Policy {
            block_severities: vec![Severity::High],
            minimum_confidence: 80,
            required_review_complete: true,
            required_verifications: vec![],
            analyzer_block_levels: Default::default(),
            severity_floors: Vec::new(),
            strictness: Default::default(),
        };
        let mut findings = vec![
            finding("low-confidence", Severity::High, Some(79)),
            finding("high", Severity::High, Some(80)),
            finding("medium", Severity::Medium, Some(99)),
        ];
        let evidence = observed_test_evidence(&mut findings);
        let decision = evaluate_gate(
            "snapshot",
            "config",
            "policy",
            &findings,
            &policy,
            true,
            GateEvidence {
                verification_runs: &[],
                source_evidence: &evidence,
                analyzer_reports: &[],
            },
        );
        assert_eq!(decision.status, GateStatus::Block);
        assert_eq!(decision.blocking_findings, vec!["high"]);
    }

    fn floor(paths: &[&str], categories: &[&str], minimum: Severity) -> SeverityFloor {
        SeverityFloor {
            paths: paths.iter().map(|path| path.to_string()).collect(),
            categories: categories.iter().map(|value| value.to_string()).collect(),
            minimum,
        }
    }

    #[test]
    fn severity_floors_raise_matching_findings_until_they_block_and_say_why() {
        let policy = Policy {
            block_severities: vec![Severity::Critical, Severity::High],
            minimum_confidence: 80,
            required_review_complete: true,
            required_verifications: vec![],
            analyzer_block_levels: Default::default(),
            severity_floors: vec![
                floor(&["payments/**"], &[], Severity::High),
                floor(&[], &["security"], Severity::Critical),
            ],
            strictness: Default::default(),
        };
        let mut in_payments = finding("in-payments", Severity::Low, Some(90));
        in_payments.path = Some("payments/charge.rs".into());
        let elsewhere = finding("elsewhere", Severity::Medium, Some(90));
        let mut security = finding("security", Severity::Low, Some(90));
        security.category = "Security".into();
        let mut findings = vec![in_payments, elsewhere, security];
        let evidence = observed_test_evidence(&mut findings);
        let decision = evaluate_gate(
            "snapshot",
            "config",
            "policy",
            &findings,
            &policy,
            true,
            GateEvidence {
                verification_runs: &[],
                source_evidence: &evidence,
                analyzer_reports: &[],
            },
        );
        assert_eq!(decision.status, GateStatus::Block);
        assert_eq!(decision.blocking_findings, vec!["in-payments", "security"]);
        assert!(decision.reasons.contains(
            &"severity floor (paths payments/**) raised finding in-payments from low to high"
                .to_string()
        ));
        assert!(decision.reasons.contains(
            &"severity floor (categories security) raised finding security from low to critical"
                .to_string()
        ));
        assert_eq!(policy.effective_severity(&findings[1]), Severity::Medium);
    }

    #[test]
    fn severity_floors_never_lower_a_severity_and_path_floors_skip_unlocated_findings() {
        let policy = Policy {
            block_severities: vec![Severity::High],
            minimum_confidence: 0,
            required_review_complete: true,
            required_verifications: vec![],
            analyzer_block_levels: Default::default(),
            severity_floors: vec![floor(&["**"], &[], Severity::Medium)],
            strictness: Default::default(),
        };
        let critical = finding("critical", Severity::Critical, Some(90));
        assert_eq!(policy.effective_severity(&critical), Severity::Critical);
        let mut unlocated = finding("unlocated", Severity::Low, Some(90));
        unlocated.path = None;
        assert_eq!(policy.effective_severity(&unlocated), Severity::Low);
    }

    #[test]
    fn a_floor_never_stops_a_finding_that_would_block_from_blocking() {
        // `[high]` alone: a floor that raises a high finding to critical must
        // not move it out of the blocking set.
        let policy = Policy {
            block_severities: vec![Severity::High],
            minimum_confidence: 0,
            required_review_complete: true,
            required_verifications: vec![],
            analyzer_block_levels: Default::default(),
            severity_floors: vec![floor(&[], &["security"], Severity::Critical)],
            strictness: Default::default(),
        };
        let mut high = finding("high-security", Severity::High, Some(90));
        high.category = "security".into();
        let mut low = finding("low-security", Severity::Low, Some(90));
        low.category = "security".into();
        let mut findings = vec![high, low];
        let evidence = observed_test_evidence(&mut findings);
        let decision = evaluate_gate(
            "snapshot",
            "config",
            "policy",
            &findings,
            &policy,
            true,
            GateEvidence {
                verification_runs: &[],
                source_evidence: &evidence,
                analyzer_reports: &[],
            },
        );
        // Both pass through `high` on the way to `critical`, so both block.
        assert_eq!(decision.status, GateStatus::Block);
        assert_eq!(
            decision.blocking_findings,
            vec!["high-security", "low-security"]
        );
    }

    #[test]
    fn empty_severity_floors_keep_recorded_policies_unchanged() {
        let policy = Policy {
            block_severities: vec![Severity::High],
            minimum_confidence: 80,
            required_review_complete: true,
            required_verifications: vec![],
            analyzer_block_levels: Default::default(),
            severity_floors: vec![],
            strictness: Default::default(),
        };
        let recorded = serde_json::to_value(&policy).unwrap();
        assert!(recorded.get("severity_floors").is_none());
        let replayed: Policy = serde_json::from_value(recorded).unwrap();
        assert_eq!(replayed, policy);
    }

    #[test]
    fn severity_floors_need_a_selector_and_valid_patterns() {
        assert!(
            validate_severity_floors("policy", &[floor(&["src/**"], &[], Severity::High)]).is_ok()
        );
        assert!(
            validate_severity_floors("policy", &[floor(&[], &[], Severity::High)])
                .unwrap_err()
                .contains("paths or categories")
        );
        assert!(
            validate_severity_floors("policy", &[floor(&[" "], &[], Severity::High)])
                .unwrap_err()
                .contains("empty, invalid, or too long")
        );
        assert!(
            validate_severity_floors("policy", &[floor(&[], &[""], Severity::High)])
                .unwrap_err()
                .contains("empty, invalid, or too long")
        );
    }

    #[test]
    fn gate_blocks_a_sampled_finding_only_at_its_quorum() {
        let policy = Policy {
            block_severities: vec![Severity::High],
            minimum_confidence: 80,
            required_review_complete: true,
            required_verifications: vec![],
            analyzer_block_levels: Default::default(),
            severity_floors: Vec::new(),
            strictness: Default::default(),
        };
        let agreement = |reported| {
            Some(SampleAgreement {
                reported,
                samples: 3,
                quorum: 2,
            })
        };
        let mut minority = finding("minority", Severity::High, Some(95));
        minority.sample_agreement = agreement(1);
        let mut majority = finding("majority", Severity::High, Some(95));
        majority.sample_agreement = agreement(2);
        let mut unlocated_minority = finding("unlocated-minority", Severity::High, Some(95));
        unlocated_minority.sample_agreement = agreement(1);
        unlocated_minority.line = None;
        let mut findings = vec![minority, majority, unlocated_minority];
        let evidence = observed_test_evidence(&mut findings);
        let decision = evaluate_gate(
            "snapshot",
            "config",
            "policy",
            &findings,
            &policy,
            true,
            GateEvidence {
                verification_runs: &[],
                source_evidence: &evidence,
                analyzer_reports: &[],
            },
        );
        assert_eq!(decision.status, GateStatus::Block);
        assert_eq!(decision.blocking_findings, vec!["majority"]);
        assert!(
            decision
                .reasons
                .iter()
                .all(|reason| !reason.contains("lack a source path")),
            "an advisory minority finding without a line does not make the gate incomplete: {:?}",
            decision.reasons
        );
    }

    /// The reviewer reads the untrusted diff, so its claim that the base has
    /// the defect too never changes the gate: a blocking finding blocks
    /// whatever the claim says (#169, part 4).
    #[test]
    fn an_in_base_claim_never_changes_the_gate() {
        let policy = Policy {
            block_severities: vec![Severity::Critical, Severity::High, Severity::Medium],
            minimum_confidence: 0,
            required_review_complete: true,
            required_verifications: vec![],
            analyzer_block_levels: Default::default(),
            severity_floors: Vec::new(),
            strictness: Default::default(),
        };
        let in_base = |id: &str, severity| {
            let mut finding = finding(id, severity, Some(90));
            finding.known = Some(KnownFinding::InBase {
                quote: "let x = items[0];".into(),
            });
            finding
        };
        let mut findings = vec![
            in_base("medium-in-base", Severity::Medium),
            in_base("high-in-base", Severity::High),
            finding("medium-new", Severity::Medium, Some(90)),
        ];
        let evidence = observed_test_evidence(&mut findings);
        let decision = evaluate_gate(
            "snapshot",
            "config",
            "policy",
            &findings,
            &policy,
            true,
            GateEvidence {
                verification_runs: &[],
                source_evidence: &evidence,
                analyzer_reports: &[],
            },
        );
        let blocking: Vec<&str> = decision
            .blocking_findings
            .iter()
            .map(String::as_str)
            .collect();
        assert!(
            blocking.iter().any(|id| id.contains("medium-in-base")),
            "{blocking:?}"
        );
        assert!(
            blocking.iter().any(|id| id.contains("high-in-base")),
            "{blocking:?}"
        );
        assert!(
            blocking.iter().any(|id| id.contains("medium-new")),
            "{blocking:?}"
        );
    }

    #[test]
    fn gate_never_blocks_on_an_advisory_finding() {
        let policy = Policy {
            block_severities: vec![Severity::High],
            minimum_confidence: 80,
            required_review_complete: true,
            required_verifications: vec![],
            analyzer_block_levels: Default::default(),
            severity_floors: Vec::new(),
            strictness: Default::default(),
        };
        let mut advisory = finding("advisory", Severity::Critical, Some(99));
        advisory.advisory = true;
        let mut unlocated_advisory = finding("unlocated-advisory", Severity::Critical, Some(99));
        unlocated_advisory.advisory = true;
        unlocated_advisory.line = None;
        let mut findings = vec![advisory, unlocated_advisory];
        let evidence = observed_test_evidence(&mut findings);
        let decision = evaluate_gate(
            "snapshot",
            "config",
            "policy",
            &findings,
            &policy,
            true,
            GateEvidence {
                verification_runs: &[],
                source_evidence: &evidence,
                analyzer_reports: &[],
            },
        );
        assert_eq!(decision.status, GateStatus::Pass, "{:?}", decision.reasons);
        assert!(decision.blocking_findings.is_empty());
    }

    /// An incomplete review that also lacks a required verification names
    /// both causes, so the next step for each is clear (#168).
    #[test]
    fn an_incomplete_gate_names_every_cause() {
        let policy = Policy {
            block_severities: vec![Severity::High],
            minimum_confidence: 80,
            required_review_complete: true,
            required_verifications: vec!["security".into()],
            analyzer_block_levels: Default::default(),
            severity_floors: Vec::new(),
            strictness: Default::default(),
        };
        let decision = evaluate_gate(
            "snapshot",
            "config",
            "policy",
            &[],
            &policy,
            false,
            GateEvidence {
                verification_runs: &[],
                source_evidence: &[],
                analyzer_reports: &[],
            },
        );
        assert_eq!(decision.status, GateStatus::Incomplete);
        assert_eq!(
            decision.reasons,
            [
                "required review did not complete",
                "required verification profiles incomplete for snapshot: security",
            ]
        );
    }

    #[test]
    fn gate_marks_unlocated_blocking_finding_incomplete() {
        let policy = Policy {
            block_severities: vec![Severity::High],
            minimum_confidence: 80,
            required_review_complete: true,
            required_verifications: vec![],
            analyzer_block_levels: Default::default(),
            severity_floors: Vec::new(),
            strictness: Default::default(),
        };
        let mut unlocated = finding("unlocated", Severity::High, Some(95));
        unlocated.path = None;
        unlocated.line = None;
        let decision = evaluate_gate(
            "snapshot",
            "config",
            "policy",
            &[unlocated],
            &policy,
            true,
            GateEvidence {
                verification_runs: &[],
                source_evidence: &[],
                analyzer_reports: &[],
            },
        );
        assert_eq!(decision.status, GateStatus::Incomplete);
        assert!(decision.blocking_findings.is_empty());
        assert!(decision.reasons[0].contains("lack a source path or line"));
    }

    #[test]
    fn evidence_bound_gate_requires_observed_source_on_the_finding_line() {
        let policy = Policy {
            block_severities: vec![Severity::High],
            minimum_confidence: 80,
            required_review_complete: true,
            required_verifications: vec![],
            analyzer_block_levels: Default::default(),
            severity_floors: Vec::new(),
            strictness: Default::default(),
        };
        let mut finding = finding("changed-line", Severity::High, Some(95));
        finding.evidence_ids = vec!["source-evidence".into()];
        let evidence = Evidence {
            id: "source-evidence".into(),
            kind: EvidenceKind::Source,
            provenance: "source_snapshot".into(),
            source_path: "src/lib.rs".into(),
            start_line: Some(1),
            end_line: Some(1),
            content_digest: "sha256:file".into(),
            classification: EvidenceClassification::Unknown,
            verification: EvidenceVerification::Unverified,
        };
        let reviewer_policies = std::collections::BTreeMap::new();
        let evaluate = |evidence: &[Evidence]| {
            evaluate_gate_with_waivers_and_reviewer_policies(
                "snapshot",
                GateDigests {
                    effective_config_digest: "config",
                    policy_digest: "policy",
                },
                &[finding.clone()],
                &policy,
                true,
                GateEvidence {
                    verification_runs: &[],
                    source_evidence: evidence,
                    analyzer_reports: &[],
                },
                GateEvaluationOptions {
                    waiver_evaluation: WaiverEvaluation {
                        records: &[],
                        evaluation_time_unix: 0,
                        same_wording: None,
                    },
                    reviewer_policies: &reviewer_policies,
                },
            )
        };
        let unknown = evaluate(std::slice::from_ref(&evidence));
        assert_eq!(unknown.status, GateStatus::Incomplete);
        assert!(unknown.reasons[0].contains("changed line"));

        let observed = Evidence {
            classification: EvidenceClassification::Observed,
            ..evidence
        };
        let blocked = evaluate(std::slice::from_ref(&observed));
        assert_eq!(blocked.status, GateStatus::Block);
        assert_eq!(blocked.blocking_findings, ["changed-line"]);
        assert_eq!(blocked.replay_inputs.unwrap().evidence.len(), 1);

        // Evidence anchored to a nearby changed line spans the finding's
        // line and that line (ADR 0075); a span that misses it does not count.
        let spanning = Evidence {
            start_line: Some(1),
            end_line: Some(2),
            ..observed.clone()
        };
        assert_eq!(evaluate(&[spanning]).status, GateStatus::Block);
        let elsewhere = Evidence {
            start_line: Some(2),
            end_line: Some(3),
            ..observed
        };
        let missed = evaluate(&[elsewhere]);
        assert_eq!(missed.status, GateStatus::Incomplete);
        assert!(missed.reasons[0].contains("changed line"));
    }

    /// A finding below the changed line it anchors to has evidence that
    /// starts above the finding's line (ADR 0075). The gate reads the whole
    /// span, but no wider than the anchor window.
    #[test]
    fn evidence_bound_gate_reads_a_span_that_starts_before_the_finding_line() {
        let policy = Policy {
            block_severities: vec![Severity::High],
            minimum_confidence: 80,
            required_review_complete: true,
            required_verifications: vec![],
            analyzer_block_levels: Default::default(),
            severity_floors: Vec::new(),
            strictness: Default::default(),
        };
        let mut below = finding("below-changed-line", Severity::High, Some(95));
        below.line = Some(13);
        below.evidence_ids = vec!["source-evidence".into()];
        let reviewer_policies = std::collections::BTreeMap::new();
        let evaluate = |start_line: u32, end_line: u32| {
            let evidence = Evidence {
                id: "source-evidence".into(),
                kind: EvidenceKind::Source,
                provenance: "source_snapshot".into(),
                source_path: "src/lib.rs".into(),
                start_line: Some(start_line),
                end_line: Some(end_line),
                content_digest: "sha256:file".into(),
                classification: EvidenceClassification::Observed,
                verification: EvidenceVerification::Unverified,
            };
            evaluate_gate_with_waivers_and_reviewer_policies(
                "snapshot",
                GateDigests {
                    effective_config_digest: "config",
                    policy_digest: "policy",
                },
                std::slice::from_ref(&below),
                &policy,
                true,
                GateEvidence {
                    verification_runs: &[],
                    source_evidence: std::slice::from_ref(&evidence),
                    analyzer_reports: &[],
                },
                GateEvaluationOptions {
                    waiver_evaluation: WaiverEvaluation {
                        records: &[],
                        evaluation_time_unix: 0,
                        same_wording: None,
                    },
                    reviewer_policies: &reviewer_policies,
                },
            )
            .status
        };
        // Anchored one line up, and at the edge of the window.
        assert_eq!(evaluate(12, 13), GateStatus::Block);
        assert_eq!(
            evaluate(13 - CHANGED_LINE_ANCHOR_WINDOW, 13),
            GateStatus::Block
        );
        // Ends before the finding's line.
        assert_eq!(evaluate(10, 12), GateStatus::Incomplete);
        // Wider than any anchor could make it: not evidence of this line.
        assert_eq!(
            evaluate(12 - CHANGED_LINE_ANCHOR_WINDOW, 13),
            GateStatus::Incomplete
        );
        assert_eq!(evaluate(1, 100), GateStatus::Incomplete);
    }

    #[test]
    fn reviewer_policy_blocks_findings_only_when_reported_by_that_reviewer() {
        let mut security = finding("security-finding", Severity::Critical, Some(55));
        security.reviewer_ids = vec!["security".into()];
        let mut correctness = finding("correctness-finding", Severity::Critical, Some(55));
        correctness.reviewer_ids = vec!["correctness".into()];
        let policy = Policy {
            block_severities: vec![],
            minimum_confidence: 90,
            required_review_complete: true,
            required_verifications: vec![],
            analyzer_block_levels: Default::default(),
            severity_floors: Vec::new(),
            strictness: Default::default(),
        };
        let reviewer_policies = std::collections::BTreeMap::from([(
            "security".into(),
            ReviewerPolicy {
                block_severities: vec![Severity::Critical],
                minimum_confidence: 50,
            },
        )]);
        let mut findings = [security, correctness];
        let evidence = observed_test_evidence(&mut findings);
        let decision = evaluate_gate_with_waivers_and_reviewer_policies(
            "snapshot",
            GateDigests {
                effective_config_digest: "config",
                policy_digest: "policy",
            },
            &findings,
            &policy,
            true,
            GateEvidence {
                verification_runs: &[],
                source_evidence: &evidence,
                analyzer_reports: &[],
            },
            GateEvaluationOptions {
                waiver_evaluation: WaiverEvaluation {
                    records: &[],
                    evaluation_time_unix: 0,
                    same_wording: None,
                },
                reviewer_policies: &reviewer_policies,
            },
        );
        assert_eq!(decision.status, GateStatus::Block);
        assert_eq!(decision.blocking_findings, ["security-finding"]);
        assert!(decision
            .reasons
            .iter()
            .any(|reason| reason == "reviewer security policy blocked finding security-finding"));
    }

    #[test]
    fn gate_deduplicates_repeated_reports_for_the_same_finding() {
        let policy = Policy {
            block_severities: vec![Severity::High],
            minimum_confidence: 80,
            required_review_complete: true,
            required_verifications: vec![],
            analyzer_block_levels: Default::default(),
            severity_floors: Vec::new(),
            strictness: Default::default(),
        };
        let duplicate = finding("same-finding", Severity::High, Some(99));
        let mut findings = [duplicate.clone(), duplicate];
        let evidence = observed_test_evidence(&mut findings);
        let decision = evaluate_gate(
            "snapshot",
            "config",
            "policy",
            &findings,
            &policy,
            true,
            GateEvidence {
                verification_runs: &[],
                source_evidence: &evidence,
                analyzer_reports: &[],
            },
        );
        assert_eq!(decision.status, GateStatus::Block);
        assert_eq!(decision.blocking_findings, vec!["same-finding"]);
    }

    #[test]
    fn gate_decision_identity_binds_effective_configuration_digest() {
        let policy = Policy {
            block_severities: vec![],
            minimum_confidence: 0,
            required_review_complete: true,
            required_verifications: vec![],
            analyzer_block_levels: Default::default(),
            severity_floors: Vec::new(),
            strictness: Default::default(),
        };
        let first = evaluate_gate(
            "snapshot",
            "config-a",
            "policy",
            &[],
            &policy,
            true,
            GateEvidence {
                verification_runs: &[],
                source_evidence: &[],
                analyzer_reports: &[],
            },
        );
        let second = evaluate_gate(
            "snapshot",
            "config-b",
            "policy",
            &[],
            &policy,
            true,
            GateEvidence {
                verification_runs: &[],
                source_evidence: &[],
                analyzer_reports: &[],
            },
        );
        assert_eq!(first.effective_config_digest, "config-a");
        assert_ne!(first.decision_id, second.decision_id);
        let stale_first = stale_gate_decision("snapshot", "config-a", "policy");
        let stale_second = stale_gate_decision("snapshot", "config-b", "policy");
        assert_ne!(stale_first.decision_id, stale_second.decision_id);
    }

    fn gate_with_waiver(
        rationale: &str,
        severity: Severity,
        stored: (Option<&str>, Option<Severity>),
        same_wording: Option<u8>,
    ) -> GateDecision {
        let policy = Policy {
            block_severities: vec![Severity::High, Severity::Critical],
            minimum_confidence: 0,
            required_review_complete: true,
            required_verifications: vec![],
            analyzer_block_levels: Default::default(),
            severity_floors: Vec::new(),
            strictness: Default::default(),
        };
        let mut findings = [Finding {
            rationale: rationale.into(),
            ..finding("finding-a", severity, Some(90))
        }];
        let evidence = observed_test_evidence(&mut findings);
        let waiver = Waiver {
            schema_version: 1,
            id: "waiver-1".into(),
            finding_fingerprint: "finding-a".into(),
            snapshot_id: "snapshot-a".into(),
            reason: "Accepted temporary risk".into(),
            author: "maintainer".into(),
            provenance: "local_cli".into(),
            created_at_unix: 10,
            expires_at_unix: 20,
            finding_text: stored.0.map(Into::into),
            finding_severity: stored.1,
        };
        evaluate_gate_with_waivers(
            "snapshot-a",
            GateDigests {
                effective_config_digest: "config",
                policy_digest: "policy",
            },
            &findings,
            &policy,
            true,
            GateEvidence {
                verification_runs: &[],
                source_evidence: &evidence,
                analyzer_reports: &[],
            },
            WaiverEvaluation {
                records: std::slice::from_ref(&waiver),
                evaluation_time_unix: 15,
                same_wording,
            },
        )
    }

    const WAIVED: &str = "The retry loop never resets the delay, so a later request waits longest.";
    const ANOTHER: &str = "The response body is logged with the access token still inside it.";

    #[test]
    fn a_waiver_does_not_hide_another_problem_at_its_place() {
        let stored = (Some(WAIVED), Some(Severity::High));
        let kept = gate_with_waiver(WAIVED, Severity::High, stored, Some(30));
        assert_eq!(kept.status, GateStatus::Pass);
        let other = gate_with_waiver(ANOTHER, Severity::High, stored, Some(30));
        assert_eq!(other.status, GateStatus::Block);
        assert!(!other
            .reasons
            .iter()
            .any(|reason| reason.contains("applied")));
    }

    #[test]
    fn a_waiver_without_a_text_says_that_it_is_old() {
        let stored = (None, Some(Severity::High));
        let old = gate_with_waiver(ANOTHER, Severity::High, stored, Some(30));
        assert_eq!(old.status, GateStatus::Pass);
        assert!(old.reasons[0].contains("old waiver"), "{:?}", old.reasons);
        let moved = gate_with_waiver(ANOTHER, Severity::Critical, stored, Some(30));
        assert_eq!(moved.status, GateStatus::Block);
        let nothing = gate_with_waiver(ANOTHER, Severity::High, (None, None), Some(30));
        assert_eq!(nothing.status, GateStatus::Block);
    }

    #[test]
    fn a_decision_recorded_before_the_wording_was_compared_replays_by_identity() {
        let replayed = gate_with_waiver(ANOTHER, Severity::High, (None, None), None);
        assert_eq!(replayed.status, GateStatus::Pass);
        let inputs = replayed.replay_inputs.expect("inputs");
        assert_eq!(inputs.waiver_same_wording, None);
        let recorded = serde_json::to_value(&inputs).expect("serializable");
        assert!(recorded.get("waiver_same_wording").is_none());
        assert!(recorded["waivers"][0].get("finding_text").is_none());
    }

    #[test]
    fn waiver_only_suppresses_matching_fingerprint_and_snapshot_until_expiry() {
        let policy = Policy {
            block_severities: vec![Severity::High],
            minimum_confidence: 0,
            required_review_complete: true,
            required_verifications: vec![],
            analyzer_block_levels: Default::default(),
            severity_floors: Vec::new(),
            strictness: Default::default(),
        };
        let mut findings = [finding("finding-a", Severity::High, Some(90))];
        let evidence = observed_test_evidence(&mut findings);
        let waiver = Waiver {
            schema_version: 1,
            id: "waiver-1".into(),
            finding_fingerprint: "finding-a".into(),
            snapshot_id: "snapshot-a".into(),
            reason: "Accepted temporary risk".into(),
            author: "maintainer".into(),
            provenance: "local_cli".into(),
            created_at_unix: 10,
            expires_at_unix: 20,
            finding_text: None,
            finding_severity: None,
        };
        let active = evaluate_gate_with_waivers(
            "snapshot-a",
            GateDigests {
                effective_config_digest: "config",
                policy_digest: "policy",
            },
            &findings,
            &policy,
            true,
            GateEvidence {
                verification_runs: &[],
                source_evidence: &evidence,
                analyzer_reports: &[],
            },
            WaiverEvaluation {
                records: std::slice::from_ref(&waiver),
                evaluation_time_unix: 15,
                same_wording: None,
            },
        );
        assert_eq!(active.status, GateStatus::Pass);
        assert!(active.blocking_findings.is_empty());
        assert!(active.reasons[0].contains("waiver waiver-1 applied"));

        let mut amended_waiver = waiver.clone();
        amended_waiver.reason = "Different recorded rationale".into();
        let amended = evaluate_gate_with_waivers(
            "snapshot-a",
            GateDigests {
                effective_config_digest: "config",
                policy_digest: "policy",
            },
            &findings,
            &policy,
            true,
            GateEvidence {
                verification_runs: &[],
                source_evidence: &evidence,
                analyzer_reports: &[],
            },
            WaiverEvaluation {
                records: std::slice::from_ref(&amended_waiver),
                evaluation_time_unix: 15,
                same_wording: None,
            },
        );
        assert_ne!(active.evidence_digest, amended.evidence_digest);

        let expired = evaluate_gate_with_waivers(
            "snapshot-a",
            GateDigests {
                effective_config_digest: "config",
                policy_digest: "policy",
            },
            &findings,
            &policy,
            true,
            GateEvidence {
                verification_runs: &[],
                source_evidence: &evidence,
                analyzer_reports: &[],
            },
            WaiverEvaluation {
                records: std::slice::from_ref(&waiver),
                evaluation_time_unix: 20,
                same_wording: None,
            },
        );
        assert_eq!(expired.status, GateStatus::Block);
        assert_eq!(expired.blocking_findings, vec!["finding-a"]);

        let other_snapshot = evaluate_gate_with_waivers(
            "snapshot-b",
            GateDigests {
                effective_config_digest: "config",
                policy_digest: "policy",
            },
            &findings,
            &policy,
            true,
            GateEvidence {
                verification_runs: &[],
                source_evidence: &evidence,
                analyzer_reports: &[],
            },
            WaiverEvaluation {
                records: std::slice::from_ref(&waiver),
                evaluation_time_unix: 15,
                same_wording: None,
            },
        );
        assert_eq!(other_snapshot.status, GateStatus::Block);
    }

    #[test]
    fn incomplete_required_analysis_never_passes() {
        let policy = Policy {
            block_severities: vec![],
            minimum_confidence: 0,
            required_review_complete: true,
            required_verifications: vec![],
            analyzer_block_levels: Default::default(),
            severity_floors: Vec::new(),
            strictness: Default::default(),
        };
        let decision = evaluate_gate(
            "snapshot",
            "config",
            "policy",
            &[],
            &policy,
            false,
            GateEvidence {
                verification_runs: &[],
                source_evidence: &[],
                analyzer_reports: &[],
            },
        );
        assert_eq!(decision.status, GateStatus::Incomplete);
    }

    #[test]
    fn allowed_optional_incomplete_review_does_not_hide_blocking_findings() {
        let policy = Policy {
            block_severities: vec![Severity::High],
            minimum_confidence: 0,
            required_review_complete: false,
            required_verifications: vec![],
            analyzer_block_levels: Default::default(),
            severity_floors: Vec::new(),
            strictness: Default::default(),
        };
        let mut findings = [finding("high", Severity::High, Some(90))];
        let evidence = observed_test_evidence(&mut findings);
        let decision = evaluate_gate(
            "snapshot",
            "config",
            "policy",
            &findings,
            &policy,
            false,
            GateEvidence {
                verification_runs: &[],
                source_evidence: &evidence,
                analyzer_reports: &[],
            },
        );
        assert_eq!(decision.status, GateStatus::Block);
        assert_eq!(decision.blocking_findings, vec!["high"]);
    }

    #[test]
    fn impact_targeted_verification_cannot_satisfy_snapshot_wide_gate_requirement() {
        let policy = Policy {
            block_severities: vec![],
            minimum_confidence: 0,
            required_review_complete: true,
            required_verifications: vec!["unit".into()],
            analyzer_block_levels: Default::default(),
            severity_floors: Vec::new(),
            strictness: Default::default(),
        };
        let mut targeted = passed_run_for_test();
        targeted.targets = vec!["./pkg".into()];
        let decision = evaluate_gate(
            "snapshot-1",
            "config",
            "policy",
            &[],
            &policy,
            true,
            GateEvidence {
                verification_runs: &[targeted],
                source_evidence: &[],
                analyzer_reports: &[],
            },
        );
        assert_eq!(decision.status, GateStatus::Incomplete);
        assert!(decision.verification_run_ids.is_empty());
        assert!(decision.reasons[0].contains("unit"));
    }

    fn passed_run_for_test() -> VerificationRun {
        VerificationRun {
            schema_version: 1,
            run_id: "run-1".into(),
            snapshot_id: "snapshot-1".into(),
            profile_id: "unit".into(),
            finding_id: None,
            targets: Vec::new(),
            command_digest: digest(b"unit-command"),
            status: VerificationStatus::Passed,
            exit_code: Some(0),
            stdout_digest: digest(b""),
            stderr_digest: digest(b""),
            stdout_artifact: None,
            stderr_artifact: None,
        }
    }

    #[test]
    fn fingerprint_normalizes_category_and_path_separators() {
        assert_eq!(
            fingerprint(" Correctness ", Some("src\\lib.rs"), " x "),
            fingerprint("correctness", Some("src/lib.rs"), "x")
        );
    }

    #[test]
    fn provider_findings_cannot_forge_provenance_or_identity() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.rs"), "fn a() {}\n").unwrap();
        let mut candidate = finding("model-id", Severity::High, Some(90));
        candidate.rationale = "unsafe operation".into();
        candidate.fingerprint = "provider-chosen".into();
        candidate.provenance = "reproduced_by_test".into();
        candidate.path = Some("a.rs".into());
        let output = normalize_provider_findings(vec![candidate], dir.path()).unwrap();
        assert_eq!(output[0].provenance, "model_inference");
        assert_ne!(output[0].fingerprint, "provider-chosen");
        assert!(output[0].id.starts_with("find_"));
    }

    #[test]
    fn provider_findings_keep_only_https_sources() {
        let dir = tempfile::tempdir().unwrap();
        let mut candidate = finding("id", Severity::High, Some(80));
        candidate.rationale = "uses a deprecated API".into();
        candidate.sources = vec![
            "https://docs.example.com/api#deprecated".into(),
            "http://insecure.example.com/".into(),
            "javascript:alert(1)".into(),
            format!("https://example.com/{}", "a".repeat(MAX_SOURCE_CHARS)),
            "https://docs.example.com/api#deprecated".into(),
            "https://a.example/".into(),
            "https://b.example/".into(),
            "https://c.example/".into(),
            "https://d.example/".into(),
            "https://e.example/".into(),
        ];
        let output = normalize_provider_findings(vec![candidate], dir.path()).unwrap();
        assert_eq!(
            output[0].sources,
            [
                "https://docs.example.com/api#deprecated",
                "https://a.example/",
                "https://b.example/",
                "https://c.example/",
                "https://d.example/",
            ]
        );
    }

    #[test]
    fn provider_findings_reject_invalid_confidence_and_paths() {
        let dir = tempfile::tempdir().unwrap();
        let mut candidate = finding("id", Severity::High, Some(101));
        candidate.rationale = "unsafe operation".into();
        assert!(normalize_provider_findings(vec![candidate.clone()], dir.path()).is_err());
        candidate.confidence = Some(80);
        candidate.path = Some("../outside.rs".into());
        assert!(normalize_provider_findings(vec![candidate], dir.path()).is_err());
    }

    #[test]
    fn provider_finding_paths_resolve_parent_steps_inside_the_repository() {
        let dir = tempfile::tempdir().unwrap();
        let mut candidate = finding("id", Severity::High, Some(80));
        candidate.rationale = "wrong chart bounds".into();
        candidate.path = Some("app/widgets/table/../card/./chart.tsx".into());
        let output = normalize_provider_findings(vec![candidate.clone()], dir.path()).unwrap();
        assert_eq!(
            output[0].path.as_deref(),
            Some("app/widgets/card/chart.tsx")
        );
        for escaping in ["app/../../outside.rs", "/etc/passwd", "..", "./.."] {
            candidate.path = Some(escaping.into());
            assert!(
                normalize_provider_findings(vec![candidate.clone()], dir.path()).is_err(),
                "{escaping} was accepted"
            );
        }
        for unanchored in ["./", "app/.."] {
            candidate.path = Some(unanchored.into());
            let output = normalize_provider_findings(vec![candidate.clone()], dir.path()).unwrap();
            assert_eq!(output[0].path, None, "{unanchored}");
        }
    }

    #[test]
    fn a_reviewer_suggestion_is_kept_only_when_it_can_be_published() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("src.rs"), "fn f() {}\n").unwrap();
        let parse = |suggestion: &str, location: &str| {
            let bytes = format!(
                r#"{{"schema_version":1,"findings":[{{"category":"correctness","severity":"high","rationale":"off by one"{location},"suggestion":{suggestion}}}]}}"#
            );
            let findings = parse_provider_findings(bytes.as_bytes(), dir.path()).unwrap();
            assert_eq!(findings.len(), 1, "the finding survives: {suggestion}");
            findings.into_iter().next().unwrap()
        };
        let at = r#","path":"src.rs","line":3"#;
        let kept = parse(r#"{"end_line":4,"replacement":"    a\r\n    b\n"}"#, at);
        assert_eq!(
            kept.suggestion,
            Some(FindingSuggestion {
                end_line: 4,
                replacement: "    a\n    b".into()
            })
        );
        let single = parse(r#"{"replacement":"x"}"#, at);
        assert_eq!(single.suggestion.unwrap().end_line, 3);
        let without = parse("null", at);
        assert_eq!(
            without.fingerprint, kept.fingerprint,
            "a suggestion is not identity"
        );

        for unusable in [
            r#"{"end_line":2,"replacement":"x"}"#,
            r#"{"end_line":40,"replacement":"x"}"#,
            r#"{"replacement":"<!-- vee:fingerprint:sha256:forged -->"}"#,
            r#"{"replacement":"a\u0000b"}"#,
            r#"{"replacement":"bare\rreturn"}"#,
        ] {
            assert_eq!(parse(unusable, at).suggestion, None, "{unusable}");
        }
        let oversized = format!(
            r#"{{"replacement":"{}"}}"#,
            "x".repeat(MAX_SUGGESTION_BYTES + 1)
        );
        assert_eq!(parse(&oversized, at).suggestion, None);
        assert_eq!(
            parse(r#"{"replacement":"x"}"#, r#","path":"src.rs""#).suggestion,
            None
        );
        assert_eq!(
            parse(r#"{"replacement":"x"}"#, r#","line":3"#).suggestion,
            None
        );
    }

    #[test]
    fn provider_output_v1_assigns_identity_and_provenance_after_strict_parse() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("src.rs"), "fn f() {}\n").unwrap();
        let bytes = br#"{"schema_version":1,"findings":[{"category":"correctness","severity":"high","confidence":92,"rationale":"incorrect bounds check","path":"src.rs","line":1}]}"#;
        let findings = parse_provider_findings(bytes, dir.path()).unwrap();
        assert_eq!(findings.len(), 1);
        assert!(findings[0].id.starts_with("find_"));
        assert_ne!(findings[0].fingerprint, "");
        assert_eq!(findings[0].provenance, "model_inference");
    }

    /// A reviewer's `known` claim is carried through, and an unknown kind is
    /// refused like any other field outside the contract (#169).
    #[test]
    fn provider_output_carries_a_stated_limit_claim() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("src.rs"), "fn f() {}\n").unwrap();
        let bytes = br#"{"schema_version":1,"findings":[{"category":"correctness","severity":"medium","confidence":80,"rationale":"panics on one item","path":"src.rs","line":1,"known":{"kind":"stated_limit","quote":"a one-item slice panics"}},{"category":"correctness","severity":"low","confidence":80,"rationale":"other","path":"src.rs","line":1,"known":null}]}"#;
        let findings = parse_provider_findings(bytes, dir.path()).unwrap();
        assert!(findings.iter().any(|finding| finding.known
            == Some(KnownFinding::StatedLimit {
                quote: "a one-item slice panics".into()
            })));
        assert!(findings.iter().any(|finding| finding.known.is_none()));
        let unknown = br#"{"schema_version":1,"findings":[{"category":"correctness","severity":"low","confidence":80,"rationale":"x","path":"src.rs","line":1,"known":{"kind":"waived","quote":"anything at all"}}]}"#;
        assert!(parse_provider_findings(unknown, dir.path()).is_err());
    }

    /// Answers about carried findings parse apart from the findings, and an
    /// unknown verdict is no answer (#188).
    #[test]
    fn carried_verdicts_parse_apart_from_the_findings() {
        let bytes = br#"{"schema_version":1,"findings":[],"carried_verdicts":[{"finding_id":"find_1","verdict":"fixed","quote":"x = 1;"},{"finding_id":"find_2","verdict":"unsure"}]}"#;
        let verdicts = parse_carried_verdicts(bytes);
        assert_eq!(verdicts.len(), 2);
        assert_eq!(verdicts[0].verdict, CarriedVerdictKind::Fixed);
        assert_eq!(verdicts[1].quote, None);
        assert!(parse_carried_verdicts(br#"{"schema_version":1,"findings":[]}"#).is_empty());
        assert!(parse_carried_verdicts(br#"{"schema_version":1,"findings":[],"carried_verdicts":[{"finding_id":"a","verdict":"gone"}]}"#).is_empty());
    }

    /// A bad answer to the side question about carried findings costs only
    /// that answer: the findings are kept, and a bad entry counts as no
    /// answer (#188).
    #[test]
    fn a_bad_carried_verdict_costs_only_itself() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("src.rs"), "fn f() {}\n").unwrap();
        let bytes = br#"{"schema_version":1,"findings":[{"category":"correctness","severity":"high","confidence":92,"rationale":"incorrect bounds check","path":"src.rs","line":1}],"carried_verdicts":[{"finding_id":"find_1","verdict":"gone"},{"finding_id":"find_2","verdict":"fixed","quote":"let x = 1;","why":"extra"},"not an object",{"finding_id":"find_3","verdict":"fixed","quote":"let y = 2;"}]}"#;
        let findings = parse_provider_findings(bytes, dir.path()).unwrap();
        assert_eq!(findings.len(), 1);
        let verdicts = parse_carried_verdicts(bytes);
        assert_eq!(verdicts.len(), 1, "{verdicts:?}");
        assert_eq!(verdicts[0].finding_id, "find_3");
        let not_a_list = br#"{"schema_version":1,"findings":[],"carried_verdicts":"fixed"}"#;
        assert!(parse_provider_findings(not_a_list, dir.path())
            .unwrap()
            .is_empty());
        assert!(parse_carried_verdicts(not_a_list).is_empty());
    }

    #[test]
    fn provider_normalization_preserves_same_fingerprint_reports_for_policy() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("src.rs"), "fn f() { unsafe {} }\n").unwrap();
        let bytes = br#"{"schema_version":1,"findings":[{"category":"correctness","severity":"critical","confidence":40,"rationale":"unsafe operation","path":"src.rs","line":1},{"category":"correctness","severity":"high","confidence":95,"rationale":"unsafe operation","path":"src.rs","line":1}]}"#;
        let findings = parse_provider_findings(bytes, dir.path()).unwrap();
        assert_eq!(findings.len(), 2);
        assert_eq!(findings[0].fingerprint, findings[1].fingerprint);
        assert_eq!(findings[0].id, findings[1].id);
    }

    #[test]
    fn provider_output_v1_rejects_unknown_fields_and_versions() {
        let dir = tempfile::tempdir().unwrap();
        let unknown = br#"{"schema_version":1,"findings":[{"id":"forged","category":"correctness","severity":"high","confidence":90,"rationale":"bug"}]}"#;
        assert!(parse_provider_findings(unknown, dir.path()).is_err());
        let version = br#"{"schema_version":2,"findings":[]}"#;
        assert!(parse_provider_findings(version, dir.path())
            .unwrap_err()
            .contains("unsupported provider findings schema version"));
        let malformed = br#"{"schema_version":1,"findings":[{"category":"correctness","severity":"urgent","confidence":90,"rationale":"bug"}]}"#;
        assert!(parse_provider_findings(malformed, dir.path()).is_err());
    }

    #[test]
    fn snapshot_digest_changes_with_file_contents() {
        assert_ne!(digest(b"file.rs\0one"), digest(b"file.rs\0two"));
    }

    #[test]
    fn snapshot_identity_binds_base_head_and_scope() {
        let entry = SnapshotFile {
            path: "a.rs".into(),
            mode: 0o644,
            content_digest: digest(b"code"),
            status: "present".into(),
        };
        let from_head = ChangeSet::from_entries(
            Some("base-a".into()),
            Some("head".into()),
            "working_tree",
            vec![entry.clone()],
        );
        let from_other_base = ChangeSet::from_entries(
            Some("base-b".into()),
            Some("head".into()),
            "working_tree",
            vec![entry.clone()],
        );
        let staged = ChangeSet::from_entries(
            Some("base-a".into()),
            Some("head".into()),
            "staged",
            vec![entry],
        );
        assert_ne!(from_head.digest, from_other_base.digest);
        assert_ne!(from_head.digest, staged.digest);
    }

    #[test]
    fn config_rejects_unknown_provider_and_bad_confidence() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".vee.yaml");
        std::fs::write(&file, "version: 1\nreviewers:\n  correctness:\n    provider: missing\n    instructions_file: reviewer.md\n    enabled: true\n").unwrap();
        assert!(RepositoryConfig::load(&file)
            .unwrap_err()
            .contains("unknown provider"));
        std::fs::write(&file, "version: 1\npolicy:\n  minimum_confidence: 101\n").unwrap();
        assert!(RepositoryConfig::load(&file)
            .unwrap_err()
            .contains("0..=100"));
        std::fs::write(
            &file,
            "version: 1\npolicy:\n  severity_floors:\n    - paths: [\"payments/**\"]\n      minimum: high\n",
        )
        .unwrap();
        let floored = RepositoryConfig::load(&file).unwrap();
        assert_eq!(floored.policy.severity_floors[0].minimum, Severity::High);
        std::fs::write(
            &file,
            "version: 1\npolicy:\n  severity_floors:\n    - minimum: high\n",
        )
        .unwrap();
        assert!(RepositoryConfig::load(&file)
            .unwrap_err()
            .contains("must select paths or categories"));
        std::fs::write(
            &file,
            "version: 1\npolicy:\n  severity_floors:\n    - categories: [security]\n      minimum: urgent\n",
        )
        .unwrap();
        assert!(RepositoryConfig::load(&file).is_err());
        std::fs::write(&file, "version: 1\nreview:\n  max_concurrency: 33\n").unwrap();
        assert!(RepositoryConfig::load(&file)
            .unwrap_err()
            .contains("max_concurrency must be in 1..=32"));
        std::fs::write(
            &file,
            "version: 1\nreview:\n  max_context_file_bytes: 4194305\n",
        )
        .unwrap();
        assert!(RepositoryConfig::load(&file)
            .unwrap_err()
            .contains("max_context_file_bytes must be in 1..=4194304"));
        std::fs::write(
            &file,
            "version: 1\npolicy:\n  required_verifications: [missing]\n",
        )
        .unwrap();
        assert!(RepositoryConfig::load(&file)
            .unwrap_err()
            .contains("unknown verification profile"));
        std::fs::write(
            &file,
            "version: 1\npolicy:\n  block_severities: [catastrophic]\n",
        )
        .unwrap();
        assert!(RepositoryConfig::load(&file)
            .unwrap_err()
            .contains("unknown blocking severity"));
        std::fs::write(&file, "version: 1\npolicy:\n  on_incomplete: ignore\n").unwrap();
        assert!(RepositoryConfig::load(&file)
            .unwrap_err()
            .contains("on_incomplete"));
        std::fs::write(
            &file,
            "version: 1\npolicy_profiles:\n  strict:\n    on_unreviewed: alow\n",
        )
        .unwrap();
        let error = RepositoryConfig::load(&file).unwrap_err();
        assert!(
            error.contains("policy profile strict on_unreviewed"),
            "{error}"
        );
        std::fs::write(&file, "version: 1\npolicy:\n  minimum_confidence: 80\n").unwrap();
        let config = RepositoryConfig::load(&file).unwrap();
        assert_eq!(config.policy.on_unreviewed, "block");
        assert!(
            serde_json::to_value(&config.policy)
                .unwrap()
                .get("on_unreviewed")
                .is_none(),
            "the default on_unreviewed leaves existing configuration digests unchanged"
        );
        std::fs::write(&file, "version: 1\npolicy:\n  on_unreviewed: allow\n").unwrap();
        let config = RepositoryConfig::load(&file).unwrap();
        assert_eq!(
            serde_json::to_value(&config.policy).unwrap()["on_unreviewed"],
            "allow"
        );
        std::fs::write(
            &file,
            "version: 1\npolicy:\n  required_reviewers: [missing]\n",
        )
        .unwrap();
        assert!(RepositoryConfig::load(&file)
            .unwrap_err()
            .contains("unknown reviewer"));
        std::fs::write(
            &file,
            "version: 1\nproviders:\n  p:\n    kind: api\n    executable: x\n",
        )
        .unwrap();
        assert!(RepositoryConfig::load(&file).unwrap_err().contains("api"));
    }

    #[test]
    fn reviewer_specific_policy_is_validated_and_bound_to_configuration() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".vee.yaml");
        std::fs::write(
            &file,
            "version: 1\nproviders:\n  p: { kind: cli, executable: provider }\nreviewers:\n  security:\n    provider: p\n    instructions_file: security.md\n    policy:\n      block_severities: [critical]\n      minimum_confidence: 35\n",
        )
        .unwrap();
        let valid = RepositoryConfig::load(&file).unwrap();
        assert_eq!(
            valid.reviewers["security"].policy.minimum_confidence,
            Some(35)
        );
        let valid_digest = digest(&serde_json::to_vec(&valid).unwrap());
        std::fs::write(
            &file,
            "version: 1\nproviders:\n  p: { kind: cli, executable: provider }\nreviewers:\n  security:\n    provider: p\n    instructions_file: security.md\n    policy:\n      block_severities: [critical]\n      minimum_confidence: 36\n",
        )
        .unwrap();
        let changed = RepositoryConfig::load(&file).unwrap();
        assert_ne!(valid_digest, digest(&serde_json::to_vec(&changed).unwrap()));
        std::fs::write(
            &file,
            "version: 1\nproviders:\n  p: { kind: cli, executable: provider }\nreviewers:\n  security:\n    provider: p\n    instructions_file: security.md\n    policy:\n      block_severities: [catastrophic]\n",
        )
        .unwrap();
        assert!(RepositoryConfig::load(&file)
            .unwrap_err()
            .contains("unknown blocking severity"));
    }

    #[test]
    fn user_provider_defaults_are_merged_before_validation_and_the_users_provider_wins() {
        let dir = tempfile::tempdir().unwrap();
        let repository = dir.path().join(".vee.yaml");
        let user = dir.path().join("user.yaml");
        std::fs::write(
            &repository,
            "version: 1\nreviewers:\n  correctness:\n    provider: codex\n    instructions_file: reviewer.md\n",
        )
        .unwrap();
        std::fs::write(
            &user,
            "version: 1\nproviders:\n  codex: { kind: cli, executable: codex-user }\n  extra: { kind: cli, executable: extra-user }\n",
        )
        .unwrap();

        let config =
            RepositoryConfig::load_with_provider_defaults(&repository, Some(&user)).unwrap();
        assert_eq!(config.providers["codex"].executable, "codex-user");
        assert_eq!(config.providers["extra"].executable, "extra-user");

        std::fs::write(
            &repository,
            "version: 1\nproviders:\n  codex: { kind: cli, executable: codex-repo }\nreviewers:\n  correctness:\n    provider: codex\n    instructions_file: reviewer.md\n",
        )
        .unwrap();
        let config =
            RepositoryConfig::load_with_provider_defaults(&repository, Some(&user)).unwrap();
        // The operator's own provider wins over the repository's (alpha.8).
        assert_eq!(config.providers["codex"].executable, "codex-user");
        assert_eq!(config.providers["extra"].executable, "extra-user");

        std::fs::write(&user, "version: 2\nproviders: {}\n").unwrap();
        assert!(
            RepositoryConfig::load_with_provider_defaults(&repository, Some(&user))
                .unwrap_err()
                .contains("unsupported user config version 2")
        );
    }

    #[test]
    fn a_machine_effort_applies_only_to_reviewers_that_set_no_effort_or_samples() {
        let dir = tempfile::tempdir().unwrap();
        let repository = dir.path().join(".vee.yaml");
        let user = dir.path().join("user.yaml");
        std::fs::write(
            &repository,
            "version: 1\nproviders:\n  p: { kind: cli, executable: provider }\nreviewers:\n  open:\n    provider: p\n    instructions_file: a.md\n  pinned:\n    provider: p\n    instructions_file: b.md\n    effort: low\n  sampled:\n    provider: p\n    instructions_file: c.md\n    samples: 2\n",
        )
        .unwrap();
        std::fs::write(&user, "version: 1\nreview:\n  effort: medium\n").unwrap();
        let config =
            RepositoryConfig::load_with_provider_defaults(&repository, Some(&user)).unwrap();
        assert_eq!(config.reviewers["open"].effort, Some(ReviewEffort::Medium));
        assert_eq!(config.reviewers["pinned"].effort, Some(ReviewEffort::Low));
        assert_eq!(config.reviewers["sampled"].effort, None);
        assert_eq!(config.reviewers["sampled"].samples, Some(2));

        std::fs::write(&user, "version: 1\nreview:\n  effort: extreme\n").unwrap();
        assert!(RepositoryConfig::load_with_provider_defaults(&repository, Some(&user)).is_err());
    }

    #[test]
    fn a_selected_policy_profile_keeps_the_pack_policy_and_its_floors() {
        let mut config: RepositoryConfig = serde_yaml::from_str(
            "version: 1\npolicy_profiles:\n  fast:\n    block_severities: []\n    minimum_confidence: 90\n",
        )
        .unwrap();
        let pack: PolicyConfig = serde_yaml::from_str(
            "block_severities: [critical]\nminimum_confidence: 50\nseverity_floors:\n  - paths: [\"payments/**\"]\n    minimum: high\n",
        )
        .unwrap();
        config.add_pack_policy(&pack);
        config.select_policy_profile(Some("fast")).unwrap();
        assert_eq!(config.policy.block_severities, ["critical"]);
        assert_eq!(config.policy.minimum_confidence, 50);
        assert_eq!(config.policy.severity_floors, pack.severity_floors);
    }

    #[test]
    fn named_policy_profiles_select_deterministic_policy_and_reject_unknown_names() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".vee.yaml");
        std::fs::write(
            &file,
            r#"
version: 1
providers:
  p: { kind: cli, executable: fake }
reviewers:
  correctness: { provider: p, instructions_file: reviewer.md }
policy:
  required_reviewers: [correctness]
policy_profiles:
  strict:
    required_reviewers: [correctness]
    block_severities: [critical, high, medium]
    minimum_confidence: 65
    on_incomplete: block
"#,
        )
        .unwrap();
        let mut config = RepositoryConfig::load(&file).unwrap();
        config.select_policy_profile(Some("strict")).unwrap();
        assert_eq!(config.policy.minimum_confidence, 65);
        assert_eq!(
            config.policy.block_severities,
            ["critical", "high", "medium"]
        );
        assert_eq!(config.active_policy_profile.as_deref(), Some("strict"));
        assert!(config.select_policy_profile(Some("missing")).is_err());
    }

    #[test]
    fn config_rejects_unknown_fields_at_root_and_nested_levels() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".vee.yaml");
        for invalid in [
            "version: 1\npolciy: {}\n",
            "version: 1\npolicy:\n  minumum_confidence: 80\n",
            "version: 1\nreviewers:\n  correctness:\n    provider: p\n    instructions_file: reviewer.md\n    incldue: [\"src/**\"]\nproviders:\n  p: { kind: cli, executable: codex }\n",
            "version: 1\nproviders:\n  p:\n    kind: cli\n    executable: codex\n    timeuot_seconds: 5\n",
            "version: 1\nproviders:\n  p:\n    kind: cli\n    executable: codex\n    pricing:\n      model-a:\n        input_usd_per_million: -1\n        output_usd_per_million: 2\n",
            "version: 1\nproviders:\n  p:\n    kind: cli\n    executable: codex\n    env: { API_TOKEN: plaintext-secret }\n",
        ] {
            std::fs::write(&file, invalid).unwrap();
            assert!(
                RepositoryConfig::load(&file).is_err(),
                "accepted invalid config: {invalid}"
            );
        }
    }

    #[test]
    fn repository_hosting_config_names_only_hosting_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".vee.yaml");
        for allowed in [
            "GH_TOKEN",
            "GITLAB_TOKEN",
            "AZURE_DEVOPS_EXT_PAT",
            "VEE_REVIEW_TOKEN",
        ] {
            std::fs::write(
                &file,
                format!("version: 1\nhosting: {{ token_env: {allowed} }}\n"),
            )
            .unwrap();
            assert!(RepositoryConfig::load(&file).is_ok(), "{allowed}");
        }
        for (field, name) in [
            ("token_env", "AWS_SECRET_ACCESS_KEY"),
            ("token_env", "OPENAI_API_KEY"),
            ("webhook_secret_env", "USER"),
        ] {
            std::fs::write(
                &file,
                format!("version: 1\nhosting: {{ {field}: {name} }}\n"),
            )
            .unwrap();
            let error = RepositoryConfig::load(&file).unwrap_err();
            assert!(
                error.contains("hosting credential"),
                "{field} {name}: {error}"
            );
        }
    }

    /// The design reviewer the best-results guide gives is a valid
    /// configuration, so the guide cannot drift from what Vee accepts.
    #[test]
    fn the_guides_design_reviewer_recipe_loads() {
        // A Windows checkout may turn the guide's line endings into CRLF.
        let guide = include_str!("../../../docs/guides/best-results.md").replace("\r\n", "\n");
        let section = guide
            .split("## Check a UI change against its design")
            .nth(1)
            .expect("the guide has the design reviewer section");
        let yaml = section
            .split("```yaml\n")
            .nth(1)
            .and_then(|rest| rest.split("```").next())
            .expect("the section has a YAML block");
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("design.md"), "Compare.\n").unwrap();
        let file = dir.path().join(".vee.yaml");
        std::fs::write(
            &file,
            format!(
                "version: 1\nproviders:\n  default: {{ kind: cli, executable: provider }}\ndocumentation: {{ figma: {{}} }}\n{}",
                yaml.replace(".vee/reviewers/design.md", "design.md")
            ),
        )
        .unwrap();
        let config = RepositoryConfig::load(&file).unwrap();
        let design = &config.reviewers["design"];
        assert!(design.advisory);
        assert!(config.documentation.unwrap().figma.is_some());
    }

    #[test]
    fn reviewer_mcp_servers_are_defined_listed_and_for_claude_code_only() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("r.md"), "Review.\n").unwrap();
        let file = dir.path().join(".vee.yaml");
        let load = |kind: &str, rest: &str| {
            std::fs::write(
                &file,
                format!("version: 1\nproviders:\n  p: {{ kind: {kind}, executable: tool }}\nreviewers:\n  r: {{ provider: p, instructions_file: r.md, mcp_servers: [docs] }}\n{rest}"),
            )
            .unwrap();
            RepositoryConfig::load(&file)
        };
        let server = "mcp_servers:\n  docs: { command: docs-mcp, args: [--read-only], env_allowlist: [DOCS_TOKEN], tools: [search_docs, get_page] }\n";
        let config = load("claude_cli", server).unwrap();
        assert_eq!(
            config.mcp_servers["docs"].tools,
            ["search_docs", "get_page"]
        );
        assert_eq!(config.reviewers["r"].mcp_servers, ["docs"]);
        for (kind, rest, expected) in [
            ("codex_cli", server, "claude_cli provider"),
            ("claude_cli", "", "does not define"),
            (
                "claude_cli",
                "mcp_servers:\n  docs: { command: x, tools: ['*'] }\n",
                "without wildcards",
            ),
            (
                "claude_cli",
                "mcp_servers:\n  docs: { command: x, tools: [] }\n",
                "without wildcards",
            ),
            (
                "claude_cli",
                "mcp_servers:\n  vee_snapshot: { command: x, tools: [a] }\n",
                "lowercase identifier",
            ),
            (
                "claude_cli",
                "mcp_servers:\n  docs: { command: x, tools: [a], env_allowlist: ['A=B'] }\n",
                "env_allowlist",
            ),
        ] {
            let error = load(kind, rest).unwrap_err();
            assert!(error.contains(expected), "{rest}: {error}");
        }
    }

    #[test]
    fn requiring_self_review_needs_the_checkbox() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".vee.yaml");
        let load = |yaml: &str| {
            std::fs::write(&file, format!("version: 1\n{yaml}")).unwrap();
            RepositoryConfig::load(&file)
        };
        let config = load("self_review: true\napproval:\n  require_self_review: true\n").unwrap();
        assert!(config.self_review && config.approval.require_self_review);
        assert!(load("approval:\n  require_self_review: true\n")
            .unwrap_err()
            .contains("self_review: true"));
    }

    #[test]
    fn approval_seats_name_paths_a_count_and_who_counts() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".vee.yaml");
        let load = |seats: &str| {
            std::fs::write(&file, format!("version: 1\napproval:\n  seats: {seats}\n")).unwrap();
            RepositoryConfig::load(&file)
        };
        let config = load(
            "[{ paths: ['src/payments/**'], approvals: 2, from: ['@acme/payments', '@ana'] }, { paths: ['**'], approvals: 1 }]",
        )
        .unwrap();
        assert_eq!(config.approval.seats.len(), 2);
        assert_eq!(config.approval.seats[0].approvals, 2);
        for (seats, expected) in [
            ("[{ paths: [], approvals: 1 }]", "paths"),
            ("[{ paths: ['**'], approvals: 0 }]", "approvals"),
            ("[{ paths: ['**'], approvals: 11 }]", "approvals"),
            ("[{ paths: ['**'], approvals: 1, from: [ana] }]", "@user"),
            (
                "[{ paths: ['**'], approvals: 1, from: ['@a/b/c'] }]",
                "@user",
            ),
            (
                "[{ paths: ['**'], approvals: 1, other: 1 }]",
                "unknown field",
            ),
        ] {
            let error = load(seats).unwrap_err();
            assert!(error.contains(expected), "{seats}: {error}");
        }
    }

    #[test]
    fn rule_mining_names_a_configured_reviewer_and_bounded_instructions() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("r.md"), "Review.\n").unwrap();
        let file = dir.path().join(".vee.yaml");
        let load = |mining: &str| {
            std::fs::write(
                &file,
                format!("version: 1\nproviders:\n  p: {{ kind: cli, executable: provider }}\nreviewers:\n  correctness: {{ provider: p, instructions_file: r.md }}\nrule_mining: {mining}\n"),
            )
            .unwrap();
            RepositoryConfig::load(&file)
        };
        let config =
            load("{ instructions: 'Only error handling.', reviewer: correctness }").unwrap();
        assert_eq!(
            config.rule_mining.unwrap().instructions,
            "Only error handling."
        );
        assert!(load("{ reviewer: missing }")
            .unwrap_err()
            .contains("not a configured reviewer"));
        assert!(
            load(&format!("{{ instructions: '{}' }}", "x".repeat(4_001)))
                .unwrap_err()
                .contains("at most")
        );
        assert!(load("{ other: 1 }").is_err());
    }

    #[test]
    fn documentation_names_only_documentation_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".vee.yaml");
        let load = |documentation: &str| {
            std::fs::write(
                &file,
                format!("version: 1\ndocumentation: {documentation}\n"),
            )
            .unwrap();
            RepositoryConfig::load(&file)
        };
        assert!(load(
            "{ confluence: { host: acme.atlassian.net, user_env: CONFLUENCE_EMAIL }, notion: {} }"
        )
        .is_ok());
        assert!(load("{ notion: { token_env: VEE_NOTION } }").is_ok());
        assert!(load("{ figma: {} }").is_ok());
        assert!(load("{ figma: { token_env: FIGMA_TOKEN } }").is_ok());
        for (documentation, expected) in [
            (
                "{ confluence: { host: acme.atlassian.net, token_env: AWS_SECRET_ACCESS_KEY } }",
                "documentation credential",
            ),
            (
                "{ confluence: { host: acme.atlassian.net, user_env: HOME } }",
                "documentation credential",
            ),
            (
                "{ notion: { token_env: GH_TOKEN } }",
                "documentation credential",
            ),
            (
                "{ figma: { token_env: OPENAI_API_KEY } }",
                "documentation credential",
            ),
            ("{ confluence: { host: \"evil/x\" } }", "host name"),
            (
                "{ confluence: { host: a.example, api_base: \"http://a.example/\" } }",
                "HTTPS",
            ),
        ] {
            let error = load(documentation).unwrap_err();
            assert!(error.contains(expected), "{documentation}: {error}");
        }
    }

    #[test]
    fn work_items_name_a_tracker_and_only_tracker_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".vee.yaml");
        let load = |work_items: &str| {
            std::fs::write(&file, format!("version: 1\nwork_items: {work_items}\n")).unwrap();
            RepositoryConfig::load(&file)
        };
        assert!(load("{ provider: linear }").is_ok());
        assert!(load("{ provider: monday }").is_ok());
        assert!(load("{ provider: monday, token_env: MONDAY_API_TOKEN }").is_ok());
        assert!(load(
            "{ provider: jira, host: acme.atlassian.net, acceptance_field: customfield_10050 }"
        )
        .is_ok());
        for (work_items, expected) in [
            ("{ provider: asana }", "jira, linear or monday"),
            ("{ provider: jira }", "Jira site"),
            ("{ provider: jira, host: \"evil/x\" }", "host name"),
            (
                "{ provider: linear, token_env: AWS_SECRET_ACCESS_KEY }",
                "tracker credential",
            ),
            (
                "{ provider: jira, host: a.example, user_env: HOME }",
                "tracker credential",
            ),
            (
                "{ provider: jira, host: a.example, api_base: \"http://a.example/\" }",
                "HTTPS",
            ),
            (
                "{ provider: linear, acceptance_field: customfield_1 }",
                "Jira field",
            ),
        ] {
            let error = load(work_items).unwrap_err();
            assert!(error.contains(expected), "{work_items}: {error}");
        }
    }

    #[test]
    fn a_cli_provider_may_not_allowlist_pwd() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".vee.yaml");
        std::fs::write(
            &file,
            "version: 1\nproviders:\n  p: { kind: cli, executable: tool, env_allowlist: [HOME, PWD] }\n",
        )
        .unwrap();
        let error = RepositoryConfig::load(&file).unwrap_err();
        assert!(error.contains("remove PWD"), "{error}");
    }

    #[test]
    fn hosting_defaults_validate_provider_endpoints_and_environment_names() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".vee.yaml");
        std::fs::write(
            &file,
            "version: 1\nhosting: { provider: gitlab, host: gitlab.example, api_base: https://gitlab.example/api/v4/, token_env: GITLAB_TOKEN, webhook_secret_env: VEE_WEBHOOK_SECRET, actor_login: vee-bot }\n",
        )
        .unwrap();
        let config = RepositoryConfig::load(&file).unwrap();
        assert_eq!(config.hosting.provider.as_deref(), Some("gitlab"));
        assert_eq!(config.hosting.token_env.as_deref(), Some("GITLAB_TOKEN"));

        for invalid in [
            "version: 1\nhosting: { provider: bitbucket-cloud }\n",
            "version: 1\nhosting: { token_env: 'TOKEN;echo bad' }\n",
            "version: 1\nhosting: { api_base: http://example.com/api/ }\n",
            "version: 1\nhosting: { api_base: https://user:secret@example.com/ }\n",
        ] {
            std::fs::write(&file, invalid).unwrap();
            assert!(RepositoryConfig::load(&file).is_err(), "accepted {invalid}");
        }
    }

    #[test]
    fn offline_config_rejects_network_providers_and_codex_cannot_claim_local_egress() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".vee.yaml");
        std::fs::write(
            &file,
            "version: 1\noffline: true\nproviders:\n  hosted: { kind: codex_cli, executable: codex }\n",
        )
        .unwrap();
        assert!(RepositoryConfig::load(&file)
            .unwrap_err()
            .contains("offline mode rejects network provider hosted"));

        std::fs::write(
            &file,
            "version: 1\noffline: true\nproviders:\n  local: { kind: cli, egress: local, executable: local-reviewer }\n",
        )
        .unwrap();
        assert!(RepositoryConfig::load(&file).is_ok());

        std::fs::write(
            &file,
            "version: 1\noffline: true\nverification:\n  unit: { executable: cargo, args: [test] }\n",
        )
        .unwrap();
        assert!(RepositoryConfig::load(&file)
            .unwrap_err()
            .contains("offline mode rejects network verification profile unit"));

        std::fs::write(
            &file,
            "version: 1\noffline: true\nverification:\n  unit: { executable: cargo, egress: local, args: [test, --offline] }\n",
        )
        .unwrap();
        assert!(RepositoryConfig::load(&file).is_ok());

        std::fs::write(
            &file,
            "version: 1\nproviders:\n  hosted: { kind: codex_cli, egress: local, executable: codex }\n",
        )
        .unwrap();
        assert!(RepositoryConfig::load(&file)
            .unwrap_err()
            .contains("codex_cli cannot be declared local"));
    }

    #[test]
    fn provider_input_token_budget_is_validated_and_defaults_to_unset() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".vee.yaml");
        std::fs::write(
            &file,
            "version: 1\nproviders:\n  local: { kind: openai_compatible, egress: local, endpoint: http://127.0.0.1:11434/v1/chat/completions, model: gemma3:12b, max_input_tokens: 12000 }\n",
        )
        .unwrap();
        let config = RepositoryConfig::load(&file).unwrap();
        assert_eq!(config.providers["local"].max_input_tokens, Some(12_000));

        for tokens in ["0", "1023", "131073"] {
            std::fs::write(
                &file,
                format!(
                    "version: 1\nproviders:\n  local: {{ kind: cli, executable: reviewer, max_input_tokens: {tokens} }}\n"
                ),
            )
            .unwrap();
            assert!(
                RepositoryConfig::load(&file)
                    .unwrap_err()
                    .contains("max_input_tokens must be in 1024..=131072"),
                "accepted token budget {tokens}"
            );
        }

        std::fs::write(
            &file,
            "version: 1\nproviders:\n  local: { kind: cli, executable: reviewer }\n",
        )
        .unwrap();
        assert_eq!(
            RepositoryConfig::load(&file).unwrap().providers["local"].max_input_tokens,
            None
        );
    }

    #[test]
    fn focused_reviewer_strategy_defaults_to_whole_change_and_requires_ollama_native() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".vee.yaml");
        let providers = "providers:\n  local:\n    kind: ollama_native\n    egress: local\n    endpoint: http://127.0.0.1:11434/api/chat\n    model: gemma3:12b\n    max_input_tokens: 28000\n    context_window_tokens: 32768\n  cli: { kind: cli, executable: reviewer, egress: local }\n";
        let write = |reviewers: &str| {
            std::fs::write(
                &file,
                format!("version: 1\n{providers}reviewers:\n{reviewers}"),
            )
            .unwrap();
        };
        write("  default: { provider: local, instructions_file: r.md }\n  focused: { provider: local, instructions_file: r.md, strategy: focused }\n");
        let config = RepositoryConfig::load(&file).unwrap();
        assert_eq!(
            config.reviewers["default"].strategy,
            ReviewStrategy::WholeChange
        );
        assert_eq!(
            config.reviewers["focused"].strategy,
            ReviewStrategy::Focused
        );
        assert!(
            serde_json::to_value(&config.reviewers["default"])
                .unwrap()
                .get("strategy")
                .is_none(),
            "the default strategy leaves existing configuration digests unchanged"
        );

        write("  focused: { provider: cli, instructions_file: r.md, strategy: focused }\n");
        let error = RepositoryConfig::load(&file).unwrap_err();
        assert!(
            error.contains(
                "reviewer focused uses strategy focused, which requires an ollama_native provider"
            ),
            "{error}"
        );

        write("  focused: { provider: local, instructions_file: r.md, strategy: piecemeal }\n");
        assert!(RepositoryConfig::load(&file).is_err());
    }

    #[test]
    fn antigravity_cli_provider_is_a_network_adapter_with_fixed_arguments() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".vee.yaml");
        let write = |provider: &str| {
            std::fs::write(
                &file,
                format!("version: 1\nproviders:\n  agy: {provider}\n"),
            )
            .unwrap();
        };
        write("{ kind: antigravity_cli, egress: network, executable: agy, model: gemini-3-pro }");
        let config = RepositoryConfig::load(&file).unwrap();
        assert_eq!(config.providers["agy"].kind, ProviderKind::AntigravityCli);
        for (provider, expected) in [
            (
                "{ kind: antigravity_cli, egress: network, executable: agy, args: [--yolo] }",
                "arguments are controlled by the adapter",
            ),
            (
                "{ kind: antigravity_cli, egress: network, executable: agy, version_args: [-v] }",
                "version arguments are fixed by the adapter",
            ),
            (
                "{ kind: antigravity_cli, egress: local, executable: agy }",
                "antigravity_cli cannot be declared local",
            ),
        ] {
            write(provider);
            let error = RepositoryConfig::load(&file).unwrap_err();
            assert!(error.contains(expected), "{error}");
        }
    }

    #[test]
    fn review_effort_sets_the_number_of_samples() {
        assert_eq!(ReviewEffort::Low.samples(), 1);
        assert_eq!(ReviewEffort::Medium.samples(), 3);
        assert_eq!(ReviewEffort::High.samples(), 5);

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".vee.yaml");
        let write = |reviewers: &str| {
            std::fs::write(
                &file,
                format!("version: 1\nproviders:\n  cli: {{ kind: cli, executable: reviewer, egress: local }}\nreviewers:\n{reviewers}"),
            )
            .unwrap();
        };
        write("  medium: { provider: cli, instructions_file: r.md, effort: medium }\n  high: { provider: cli, instructions_file: r.md, effort: high, sample_quorum: 4 }\n  low: { provider: cli, instructions_file: r.md, effort: low }\n");
        let config = RepositoryConfig::load(&file).unwrap();
        assert_eq!(config.reviewers["medium"].sample_count(), 3);
        assert_eq!(config.reviewers["medium"].effective_sample_quorum(), 2);
        assert_eq!(config.reviewers["high"].sample_count(), 5);
        assert_eq!(config.reviewers["high"].effective_sample_quorum(), 4);
        assert_eq!(config.reviewers["low"].sample_count(), 1);

        for (reviewers, expected) in [
            ("  r: { provider: cli, instructions_file: r.md, effort: medium, samples: 3 }\n", "reviewer r sets both effort and samples"),
            ("  r: { provider: cli, instructions_file: r.md, effort: low, sample_quorum: 1 }\n", "reviewer r sets sample_quorum without samples"),
            ("  r: { provider: cli, instructions_file: r.md, effort: medium, sample_quorum: 4 }\n", "reviewer r sample_quorum must be 1..=3"),
            ("  r: { provider: cli, instructions_file: r.md, effort: max }\n", "unknown variant"),
            ("  r: { provider: cli, instructions_file: r.md, web_search: true }\n", "reviewer r web_search needs a claude_cli or codex_cli provider"),
        ] {
            write(reviewers);
            let error = RepositoryConfig::load(&file).unwrap_err();
            assert!(error.contains(expected), "{error}");
        }
    }

    #[test]
    fn a_review_effort_override_replaces_every_reviewers_sampling() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".vee.yaml");
        std::fs::write(
            &file,
            "version: 1\nproviders:\n  cli: { kind: cli, executable: reviewer, egress: local }\nreviewers:\n  plain: { provider: cli, instructions_file: r.md }\n  sampled: { provider: cli, instructions_file: r.md, samples: 5, sample_quorum: 5 }\n",
        )
        .unwrap();
        let mut config = RepositoryConfig::load(&file).unwrap();
        config.override_review_effort(ReviewEffort::Medium);
        for id in ["plain", "sampled"] {
            assert_eq!(config.reviewers[id].sample_count(), 3, "{id}");
            assert_eq!(config.reviewers[id].effective_sample_quorum(), 2, "{id}");
            assert_eq!(config.reviewers[id].effort, Some(ReviewEffort::Medium));
        }
        config.override_review_effort(ReviewEffort::Low);
        assert_eq!(config.reviewers["sampled"].sample_count(), 1);
    }

    #[test]
    fn a_reviewer_with_a_minimum_effort_keeps_its_sampling_or_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".vee.yaml");
        std::fs::write(
            &file,
            "version: 1\nproviders:\n  cli: { kind: cli, executable: reviewer, egress: local }\nreviewers:\n  plain: { provider: cli, instructions_file: r.md }\n  strict: { provider: cli, instructions_file: r.md, samples: 3, sample_quorum: 3, min_effort: medium }\n",
        )
        .unwrap();
        let load = || RepositoryConfig::load(&file).unwrap();
        assert_eq!(
            load().reviewers["strict"].min_effort,
            Some(ReviewEffort::Medium)
        );

        // At or above its minimum, an override leaves its own runs and agreement rule alone.
        for effort in [ReviewEffort::Medium, ReviewEffort::High] {
            let mut config = load();
            config.override_review_effort(effort);
            let strict = &config.reviewers["strict"];
            assert!(strict.enabled, "{effort:?}");
            assert_eq!(strict.sample_count(), 3, "{effort:?}");
            assert_eq!(strict.effective_sample_quorum(), 3, "{effort:?}");
            assert_eq!(config.reviewers["plain"].effort, Some(effort));
        }

        // Below it, the reviewer does not run.
        let mut config = load();
        config.override_review_effort(ReviewEffort::Low);
        assert!(!config.reviewers["strict"].enabled);
        assert!(config.reviewers["plain"].enabled);
    }

    #[test]
    fn this_machines_effort_below_a_reviewers_minimum_skips_it() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".vee.yaml");
        let user = dir.path().join("user.yaml");
        std::fs::write(
            &file,
            "version: 1\nproviders:\n  cli: { kind: cli, executable: reviewer, egress: local }\nreviewers:\n  strict: { provider: cli, instructions_file: r.md, samples: 3, sample_quorum: 3, min_effort: medium }\n",
        )
        .unwrap();
        for (effort, enabled) in [("low", false), ("medium", true), ("high", true)] {
            std::fs::write(&user, format!("version: 1\nreview:\n  effort: {effort}\n")).unwrap();
            let config = RepositoryConfig::load_with_provider_defaults(&file, Some(&user)).unwrap();
            let strict = &config.reviewers["strict"];
            assert_eq!(strict.enabled, enabled, "{effort}");
            assert_eq!(strict.sample_count(), 3, "{effort}");
        }
    }

    #[test]
    fn a_budgeted_review_sends_one_request_per_reviewer_whatever_the_configuration() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".vee.yaml");
        std::fs::write(
            &file,
            "version: 1\nproviders:\n  local: { kind: ollama_native, endpoint: 'http://127.0.0.1:11434', model: m, egress: local, context_window_tokens: 8192, max_input_tokens: 4096 }\nreviewers:\n  plain: { provider: local, instructions_file: r.md, samples: 5 }\n  kept: { provider: local, instructions_file: r.md, samples: 5, sample_quorum: 4, min_effort: low }\n  focused: { provider: local, instructions_file: r.md, strategy: focused, effort: high }\n",
        )
        .unwrap();
        let mut config = RepositoryConfig::load_with_provider_defaults(&file, None).unwrap();
        config.limit_to_one_request_per_reviewer();
        // The effort a fork review applies afterwards must not undo it.
        config.override_review_effort(ReviewEffort::Low);
        for (name, reviewer) in &config.reviewers {
            assert!(reviewer.enabled, "{name}");
            assert_eq!(reviewer.sample_count(), 1, "{name}");
            assert_eq!(reviewer.effective_sample_quorum(), 1, "{name}");
            assert!(reviewer.strategy.is_whole_change(), "{name}");
        }
    }

    #[test]
    fn an_automatic_machine_effort_waits_for_the_change_and_then_applies_like_a_fixed_one() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".vee.yaml");
        let user = dir.path().join("user.yaml");
        std::fs::write(
            &file,
            "version: 1\nproviders:\n  cli: { kind: cli, executable: reviewer, egress: local }\nreviewers:\n  plain: { provider: cli, instructions_file: r.md }\n  fixed: { provider: cli, instructions_file: r.md, samples: 5 }\n  strict: { provider: cli, instructions_file: r.md, samples: 3, sample_quorum: 3, min_effort: medium }\n",
        )
        .unwrap();
        std::fs::write(&user, "version: 1\nreview:\n  effort: auto\n").unwrap();
        let mut config = RepositoryConfig::load_with_provider_defaults(&file, Some(&user)).unwrap();
        assert!(config.machine_effort_auto);
        assert_eq!(config.reviewers["plain"].effort, None);
        assert!(config.reviewers["strict"].enabled);

        config.apply_machine_effort(ReviewEffort::Low);
        assert_eq!(config.reviewers["plain"].effort, Some(ReviewEffort::Low));
        assert_eq!(config.reviewers["fixed"].sample_count(), 5);
        assert!(!config.reviewers["strict"].enabled);
        assert_eq!(config.active_review_effort, None, "not a review override");
    }

    #[test]
    fn a_review_effort_override_decides_eligibility_over_this_machines_effort() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".vee.yaml");
        let user = dir.path().join("user.yaml");
        std::fs::write(
            &file,
            "version: 1\nproviders:\n  cli: { kind: cli, executable: reviewer, egress: local }\nreviewers:\n  plain: { provider: cli, instructions_file: r.md }\n  strict: { provider: cli, instructions_file: r.md, samples: 3, sample_quorum: 3, min_effort: medium }\n  off: { provider: cli, instructions_file: r.md, enabled: false, min_effort: medium }\n",
        )
        .unwrap();
        let load = |machine: &str| {
            std::fs::write(&user, format!("version: 1\nreview:\n  effort: {machine}\n")).unwrap();
            RepositoryConfig::load_with_provider_defaults(&file, Some(&user)).unwrap()
        };

        // A low machine default skips the reviewer; medium for this review brings it back
        // with its own runs and agreement rule. A reviewer the repository disabled stays off.
        let mut config = load("low");
        assert!(!config.reviewers["strict"].enabled);
        config.override_review_effort(ReviewEffort::Medium);
        let strict = &config.reviewers["strict"];
        assert!(strict.enabled);
        assert_eq!(strict.sample_count(), 3);
        assert_eq!(strict.effective_sample_quorum(), 3);
        assert!(!config.reviewers["off"].enabled);

        // The other direction still skips it.
        let mut config = load("medium");
        config.override_review_effort(ReviewEffort::Low);
        assert!(!config.reviewers["strict"].enabled);
        assert!(!config.reviewers["off"].enabled);
    }

    #[test]
    fn reviewer_sampling_defaults_to_one_run_and_a_majority_quorum() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".vee.yaml");
        let write = |reviewers: &str| {
            std::fs::write(
                &file,
                format!("version: 1\nproviders:\n  cli: {{ kind: cli, executable: reviewer, egress: local }}\nreviewers:\n{reviewers}"),
            )
            .unwrap();
        };
        write("  single: { provider: cli, instructions_file: r.md }\n  sampled: { provider: cli, instructions_file: r.md, samples: 3 }\n  strict: { provider: cli, instructions_file: r.md, samples: 3, sample_quorum: 3 }\n");
        let config = RepositoryConfig::load(&file).unwrap();
        assert_eq!(config.reviewers["single"].sample_count(), 1);
        assert_eq!(config.reviewers["single"].effective_sample_quorum(), 1);
        assert_eq!(config.reviewers["sampled"].sample_count(), 3);
        assert_eq!(config.reviewers["sampled"].effective_sample_quorum(), 2);
        assert_eq!(config.reviewers["strict"].effective_sample_quorum(), 3);
        let single = serde_json::to_value(&config.reviewers["single"]).unwrap();
        assert!(
            single.get("samples").is_none() && single.get("sample_quorum").is_none(),
            "an unsampled reviewer leaves existing configuration digests unchanged"
        );

        for (reviewers, expected) in [
            (
                "  r: { provider: cli, instructions_file: r.md, samples: 0 }\n",
                "reviewer r samples must be 1..=5",
            ),
            (
                "  r: { provider: cli, instructions_file: r.md, samples: 6 }\n",
                "reviewer r samples must be 1..=5",
            ),
            (
                "  r: { provider: cli, instructions_file: r.md, samples: 3, sample_quorum: 4 }\n",
                "reviewer r sample_quorum must be 1..=3",
            ),
            (
                "  r: { provider: cli, instructions_file: r.md, samples: 3, sample_quorum: 0 }\n",
                "reviewer r sample_quorum must be 1..=3",
            ),
            (
                "  r: { provider: cli, instructions_file: r.md, sample_quorum: 1 }\n",
                "reviewer r sets sample_quorum without samples",
            ),
        ] {
            write(reviewers);
            let error = RepositoryConfig::load(&file).unwrap_err();
            assert!(error.contains(expected), "{error}");
        }
    }

    #[test]
    fn ollama_native_provider_requires_loopback_and_explicit_context_budget() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".vee.yaml");
        std::fs::write(
            &file,
            "version: 1\noffline: true\nproviders:\n  local:\n    kind: ollama_native\n    egress: local\n    endpoint: http://127.0.0.1:11434/api/chat\n    model: gemma3:12b\n    max_input_tokens: 28000\n    context_window_tokens: 32768\n    max_output_tokens: 4096\n",
        )
        .unwrap();
        let config = RepositoryConfig::load(&file).unwrap();
        assert_eq!(config.providers["local"].kind, ProviderKind::OllamaNative);
        assert_eq!(config.providers["local"].max_output_tokens, Some(4096));
        assert_eq!(
            config.providers["local"].context_window_tokens,
            Some(32_768)
        );

        std::fs::write(
            &file,
            "version: 1\noffline: true\nproviders:\n  local:\n    kind: ollama_native\n    egress: local\n    endpoint: http://127.0.0.1:11434/api/chat\n    model: gemma3:12b\n    max_input_tokens: 30000\n    context_window_tokens: 32768\n",
        )
        .unwrap();
        let defaulted = RepositoryConfig::load(&file).unwrap();
        assert_eq!(defaulted.providers["local"].max_output_tokens, None);

        for invalid in [
            "version: 1\nproviders:\n  local: { kind: ollama_native, endpoint: https://127.0.0.1:11434/api/chat, model: m, max_input_tokens: 30000, context_window_tokens: 32768 }\n",
            "version: 1\nproviders:\n  local: { kind: ollama_native, egress: local, endpoint: http://example.com/api/chat, model: m, max_input_tokens: 30000, context_window_tokens: 32768 }\n",
            "version: 1\nproviders:\n  local: { kind: ollama_native, egress: local, endpoint: http://127.0.0.1:11434/api/chat, model: m, max_input_tokens: 30000 }\n",
            "version: 1\nproviders:\n  local: { kind: ollama_native, egress: local, endpoint: http://127.0.0.1:11434/api/chat, model: m, max_input_tokens: 32000, context_window_tokens: 32768 }\n",
            "version: 1\nproviders:\n  local: { kind: ollama_native, egress: local, endpoint: http://127.0.0.1:11434/api/chat, model: m, max_input_tokens: 30000, context_window_tokens: 32768, max_output_tokens: 4096 }\n",
            "version: 1\nproviders:\n  local: { kind: ollama_native, egress: local, endpoint: http://127.0.0.1:11434/api/chat, model: m, max_input_tokens: 30000, context_window_tokens: 32768, max_output_tokens: 0 }\n",
            "version: 1\nproviders:\n  local: { kind: ollama_native, egress: local, endpoint: http://127.0.0.1:11434/api/chat, model: m, max_input_tokens: 30000, context_window_tokens: 32768, max_output_tokens: 131073 }\n",
            "version: 1\nproviders:\n  local: { kind: cli, executable: reviewer, max_output_tokens: 4096 }\n",
        ] {
            std::fs::write(&file, invalid).unwrap();
            assert!(RepositoryConfig::load(&file).is_err(), "accepted {invalid}");
        }
    }

    /// Unset, `review.context` is the lean request stage 1 of #164 measured;
    /// each field falls back on its own, and unset adds nothing to the
    /// serialized configuration.
    #[test]
    fn review_context_defaults_to_a_diff_and_a_64_kib_reference_cap() {
        let unset = ReviewConfig::default();
        assert_eq!(unset.changed_files(), ChangedFilesContext::Diff);
        assert_eq!(unset.max_reference_bytes(), 65_536);
        assert_eq!(unset.references(), ReferencesContext::Whole);
        let only_whole = ReviewConfig {
            context: Some(ReviewContextConfig {
                changed_files: Some(ChangedFilesContext::Whole),
                max_reference_bytes: None,
                references: None,
            }),
            ..ReviewConfig::default()
        };
        assert_eq!(only_whole.changed_files(), ChangedFilesContext::Whole);
        assert_eq!(only_whole.max_reference_bytes(), 65_536);
        let serialized = serde_json::to_value(&unset).unwrap();
        assert!(serialized.get("context").is_none(), "{serialized}");
    }

    #[test]
    fn finding_grouping_parses_and_is_omitted_when_unset() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join(".vee.yaml");
        let load = |review: &str| {
            std::fs::write(
                &file,
                format!("version: 1\nproviders:\n  cli: {{ kind: cli, executable: reviewer }}\nreviewers:\n  r: {{ provider: cli, instructions_file: r.md }}\n{review}"),
            )
            .unwrap();
            RepositoryConfig::load(&file)
        };
        let meaning = load("review:\n  finding_grouping: meaning\n").unwrap();
        assert_eq!(
            meaning.review.finding_grouping,
            Some(FindingGrouping::Meaning)
        );
        let unset = load("").unwrap();
        assert_eq!(
            unset.review.finding_grouping.unwrap_or_default(),
            FindingGrouping::Subject
        );
        for (written, grouping) in [
            ("subject", FindingGrouping::Subject),
            ("fingerprint", FindingGrouping::Fingerprint),
        ] {
            let config = load(&format!("review:\n  finding_grouping: {written}\n")).unwrap();
            assert_eq!(config.review.finding_grouping, Some(grouping));
        }
        // unset adds nothing to the serialized config, so config digests do not change
        assert!(!serde_json::to_string(&unset.review)
            .unwrap()
            .contains("finding_grouping"));
        assert!(load("review:\n  finding_grouping: vibes\n").is_err());
    }

    #[test]
    fn sample_same_wording_takes_whole_percents_only() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join(".vee.yaml");
        let load = |review: &str| {
            std::fs::write(&file, format!("version: 1\n{review}")).unwrap();
            RepositoryConfig::load(&file)
        };
        let with = |value: &str| load(&format!("review:\n  sample_same_wording: {value}\n"));
        for percent in [0, 15, 100] {
            let config = with(&percent.to_string()).unwrap();
            assert_eq!(config.review.sample_same_wording(), percent);
        }
        for wrong in ["101", "-1", "15.5", "15%", "'15'", "true", "null", "[15]"] {
            let error = with(wrong).unwrap_err();
            assert!(
                error.contains("review.sample_same_wording must be a whole number from 0 to 100"),
                "{wrong}: {error}"
            );
        }
        let unset = load("").unwrap();
        assert_eq!(unset.review.sample_same_wording(), 15);
        assert!(!serde_json::to_string(&unset)
            .unwrap()
            .contains("sample_same_wording"));
    }

    /// Decisions have their own limit, stricter than joining: a problem hidden
    /// by another's dismissal is silent (#237).
    #[test]
    fn decision_same_wording_is_its_own_setting_with_30_by_default() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join(".vee.yaml");
        let load = |review: &str| {
            std::fs::write(&file, format!("version: 1\n{review}")).unwrap();
            RepositoryConfig::load(&file)
        };
        let unset = load("").unwrap();
        assert_eq!(
            (
                unset.review.decision_same_wording(),
                unset.review.sample_same_wording()
            ),
            (30, 15)
        );
        assert!(!serde_json::to_string(&unset)
            .unwrap()
            .contains("decision_same_wording"));
        let joined = load("review:\n  sample_same_wording: 50\n").unwrap();
        assert_eq!(joined.review.decision_same_wording(), 30);
        let set = load("review:\n  decision_same_wording: 0\n").unwrap();
        assert_eq!(set.review.decision_same_wording(), 0);
        let error = load("review:\n  decision_same_wording: 101\n").unwrap_err();
        assert!(
            error.contains("review.decision_same_wording must be a whole number from 0 to 100"),
            "{error}"
        );
    }

    #[test]
    fn sample_grouping_parses_and_defaults_to_location() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join(".vee.yaml");
        let load = |reviewer: &str| {
            std::fs::write(
                &file,
                format!("version: 1\nproviders:\n  cli: {{ kind: cli, executable: reviewer }}\nreviewers:\n  r: {reviewer}\n"),
            )
            .unwrap();
            RepositoryConfig::load(&file)
        };
        let meaning = load(
            "{ provider: cli, instructions_file: r.md, samples: 3, sample_grouping: meaning }",
        )
        .unwrap();
        assert_eq!(
            meaning.reviewers["r"].sample_grouping,
            Some(SampleGrouping::Meaning)
        );
        let unset = load("{ provider: cli, instructions_file: r.md, samples: 3 }").unwrap();
        assert_eq!(
            unset.reviewers["r"].sample_grouping.unwrap_or_default(),
            SampleGrouping::Location
        );
        assert!(!serde_json::to_string(&unset.reviewers["r"])
            .unwrap()
            .contains("sample_grouping"));
        assert!(load(
            "{ provider: cli, instructions_file: r.md, samples: 3, sample_grouping: vibes }"
        )
        .is_err());
    }

    #[test]
    fn reasoning_effort_is_only_accepted_by_providers_that_have_one() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join(".vee.yaml");
        let load = |provider: &str| {
            std::fs::write(&file, format!("version: 1\nproviders:\n  p: {provider}\n")).unwrap();
            RepositoryConfig::load(&file)
        };
        for accepted in [
            "{ kind: codex_cli, executable: codex, reasoning_effort: high }",
            "{ kind: openai_compatible, egress: network, endpoint: https://api.example.invalid/v1/chat/completions, model: m, reasoning_effort: low }",
            "{ kind: claude_cli, executable: claude, reasoning_effort: low }",
        ] {
            let loaded = load(accepted);
            assert!(loaded.is_ok(), "{accepted}: {:?}", loaded.err());
        }
        let refused = load("{ kind: gemini_cli, executable: gemini, reasoning_effort: high }");
        assert!(refused
            .err()
            .unwrap()
            .contains("reasoning_effort is only valid"));
        assert!(load("{ kind: codex_cli, executable: codex, reasoning_effort: extreme }").is_err());
    }

    #[test]
    fn forced_offline_mode_cannot_be_weakened_by_repository_configuration() {
        let directory = tempfile::tempdir().unwrap();
        let config_path = directory.path().join(".vee.yaml");
        std::fs::write(
            &config_path,
            "version: 1\noffline: false\nproviders:\n  hosted: { kind: cli, executable: reviewer, egress: network }\n",
        )
        .unwrap();

        let error =
            RepositoryConfig::load_with_provider_defaults_and_offline(&config_path, None, true)
                .unwrap_err();
        assert!(error.contains("offline mode rejects network provider hosted"));
    }

    #[test]
    fn bedrock_providers_reach_only_a_regional_bedrock_endpoint_with_aws_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".vee.yaml");
        let load = |provider: &str| {
            std::fs::write(
                &file,
                format!("version: 1\nproviders:\n  aws:\n    kind: bedrock\n{provider}"),
            )
            .unwrap();
            RepositoryConfig::load(&file)
        };
        let valid = "    endpoint: https://bedrock-runtime.eu-central-1.amazonaws.com\n    model: eu.anthropic.claude-sonnet-4-5-v1:0\n    env_allowlist: [AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY, AWS_SESSION_TOKEN]\n";
        let config = load(valid).unwrap();
        assert_eq!(config.providers["aws"].kind, ProviderKind::Bedrock);
        // The output cap reaches Bedrock as maxTokens.
        let capped = load(&format!("{valid}    max_output_tokens: 4096\n")).unwrap();
        assert_eq!(capped.providers["aws"].max_output_tokens, Some(4096));
        assert_eq!(
            bedrock_region("https://bedrock-runtime.cn-north-1.amazonaws.com.cn").as_deref(),
            Some("cn-north-1")
        );
        assert_eq!(
            bedrock_region("https://bedrock-runtime.eu-central-1.amazonaws.com").as_deref(),
            Some("eu-central-1")
        );
        assert_eq!(
            bedrock_region("https://bedrock-runtime-fips.us-gov-west-1.amazonaws.com/").as_deref(),
            Some("us-gov-west-1")
        );
        for (endpoint, why) in [
            (
                "https://evil.example.com",
                "regional Bedrock runtime endpoint",
            ),
            (
                "https://bedrock-runtime.eu-central-1.amazonaws.com.evil.com",
                "regional Bedrock runtime endpoint",
            ),
            (
                "http://bedrock-runtime.eu-central-1.amazonaws.com",
                "regional Bedrock runtime endpoint",
            ),
            (
                "https://bedrock-runtime.eu-central-1.amazonaws.com/model",
                "regional Bedrock runtime endpoint",
            ),
        ] {
            let error = load(&valid.replace(
                "https://bedrock-runtime.eu-central-1.amazonaws.com",
                endpoint,
            ))
            .unwrap_err();
            assert!(error.contains(why), "{endpoint}: {error}");
        }
        let error = load(&valid.replace("AWS_SESSION_TOKEN", "GITHUB_TOKEN")).unwrap_err();
        assert!(error.contains("AWS_ACCESS_KEY_ID"), "{error}");
        let error = load(&valid.replace(", AWS_SECRET_ACCESS_KEY", "")).unwrap_err();
        assert!(error.contains("AWS_SECRET_ACCESS_KEY"), "{error}");
        let error = load(&valid.replace("    model: eu.anthropic.claude-sonnet-4-5-v1:0\n", ""))
            .unwrap_err();
        assert!(error.contains("requires a model"), "{error}");
        let error = load(&format!("{valid}    egress: local\n")).unwrap_err();
        assert!(error.contains("network egress"), "{error}");
        let error = load(&format!("{valid}    reasoning_effort: high\n")).unwrap_err();
        assert!(error.contains("reasoning_effort"), "{error}");
    }

    #[test]
    fn a_vertex_token_reaches_only_a_vertex_openai_endpoint() {
        let parse = |text: &str| vertex_endpoint(&url::Url::parse(text).unwrap());
        assert_eq!(
            parse("https://europe-west4-aiplatform.googleapis.com/v1/projects/acme-1/locations/europe-west4/endpoints/openapi/chat/completions"),
            Some(("acme-1".into(), "europe-west4".into()))
        );
        assert_eq!(
            parse("https://aiplatform.googleapis.com/v1beta1/projects/acme/locations/global/endpoints/openapi/chat/completions"),
            Some(("acme".into(), "global".into()))
        );
        for bad in [
            "http://europe-west4-aiplatform.googleapis.com/v1/projects/a/locations/europe-west4/endpoints/openapi/chat/completions",
            "https://europe-west4-aiplatform.googleapis.com.evil.com/v1/projects/a/locations/europe-west4/endpoints/openapi/chat/completions",
            "https://evilaiplatform.googleapis.com/v1/projects/a/locations/global/endpoints/openapi/chat/completions",
            "https://us-central1-aiplatform.googleapis.com/v1/projects/a/locations/europe-west4/endpoints/openapi/chat/completions",
            "https://us-central1-aiplatform.googleapis.com/v1/projects/a/locations/us-central1/publishers/google/models/x:predict",
            "https://us-central1-aiplatform.googleapis.com/v1/projects/a/locations/us-central1/endpoints/openapi/chat/completions?x=1",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".vee.yaml");
        let load = |endpoint: &str| {
            std::fs::write(
                &file,
                format!("version: 1\nproviders:\n  vertex:\n    kind: openai_compatible\n    endpoint: {endpoint}\n    model: google/gemini-2.5-pro\n    env_allowlist: [GOOGLE_VERTEX_ACCESS_TOKEN]\n"),
            )
            .unwrap();
            RepositoryConfig::load(&file)
        };
        load("https://us-central1-aiplatform.googleapis.com/v1/projects/acme/locations/us-central1/endpoints/openapi/chat/completions").unwrap();
        assert!(load("https://api.openai.com/v1/chat/completions")
            .unwrap_err()
            .contains("only to a Vertex AI endpoint"));
    }

    /// Pins name where the operator's credentials may go, so only the
    /// operator's own configuration holds them (ADR 0074).
    #[test]
    fn only_the_user_config_can_pin_a_credential_target() {
        let pins = "pins:\n  vertex_project: team-prod\n  azure_openai_endpoint: https://team.openai.azure.com\n  vertex_project_number: '123'\n  bedrock_region: eu-central-1\n  openai_endpoint: https://llm.internal.example\n";
        let user: UserProviderConfig =
            serde_yaml::from_str(&format!("version: 1\n{pins}")).unwrap();
        assert_eq!(user.pins.vertex_project.as_deref(), Some("team-prod"));
        assert_eq!(user.pins.bedrock_region.as_deref(), Some("eu-central-1"));
        // A misspelt pin is an error, never a silently missing pin.
        let misspelt =
            serde_yaml::from_str::<UserProviderConfig>("version: 1\npins:\n  vertex: x\n")
                .unwrap_err()
                .to_string();
        assert!(misspelt.contains("unknown field `vertex`"), "{misspelt}");
        // A repository's `.vee.yaml` cannot hold pins at all.
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".vee.yaml");
        std::fs::write(&file, format!("version: 1\n{pins}")).unwrap();
        let error = RepositoryConfig::load(&file).unwrap_err();
        assert!(
            error.starts_with(&format!(
                "{}: unknown field `pins`, expected one of",
                file.display()
            )),
            "{error}"
        );
    }

    #[test]
    fn azure_credentials_reach_only_an_azure_openai_v1_endpoint() {
        let parse = |text: &str| azure_openai_endpoint(&url::Url::parse(text).unwrap());
        for (endpoint, resource) in [
            (
                "https://acme-ai.openai.azure.com/openai/v1/chat/completions",
                "acme-ai",
            ),
            (
                "https://acme.services.ai.azure.com/openai/v1/chat/completions",
                "acme",
            ),
            (
                "https://acme.cognitiveservices.azure.com/openai/v1/chat/completions",
                "acme",
            ),
        ] {
            assert_eq!(parse(endpoint).as_deref(), Some(resource), "{endpoint}");
        }
        for bad in [
            "http://acme.openai.azure.com/openai/v1/chat/completions",
            "https://acme.openai.azure.com.evil.com/openai/v1/chat/completions",
            "https://openai.azure.com/openai/v1/chat/completions",
            "https://a.b.openai.azure.com/openai/v1/chat/completions",
            "https://acme.openai.azure.com/openai/deployments/x/chat/completions",
            "https://acme.openai.azure.com/openai/v1/chat/completions?api-version=preview",
            "https://acme.openai.azure.com:8443/openai/v1/chat/completions",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".vee.yaml");
        let load = |endpoint: &str, key: &str| {
            std::fs::write(
                &file,
                format!("version: 1\nproviders:\n  azure:\n    kind: openai_compatible\n    endpoint: {endpoint}\n    model: gpt-5-deployment\n    env_allowlist: [{key}]\n"),
            )
            .unwrap();
            RepositoryConfig::load(&file)
        };
        let azure = "https://acme.openai.azure.com/openai/v1/chat/completions";
        load(azure, "AZURE_OPENAI_API_KEY").unwrap();
        load(azure, "AZURE_OPENAI_ACCESS_TOKEN").unwrap();
        assert!(load(
            "https://api.openai.com/v1/chat/completions",
            "AZURE_OPENAI_API_KEY"
        )
        .unwrap_err()
        .contains("only to an Azure OpenAI endpoint"));
        assert!(
            load(azure, "ANTHROPIC_API_KEY").is_err(),
            "other vendors' keys stay bound"
        );
    }

    #[test]
    fn openai_compatible_provider_requires_a_valid_endpoint_and_local_loopback_in_offline_mode() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".vee.yaml");
        std::fs::write(
            &file,
            "version: 1\noffline: true\nproviders:\n  local:\n    kind: openai_compatible\n    egress: local\n    endpoint: http://127.0.0.1:11434/v1/chat/completions\n    model: qwen-local\n",
        )
        .unwrap();
        let config = RepositoryConfig::load(&file).unwrap();
        assert_eq!(
            config.providers["local"].kind,
            ProviderKind::OpenAiCompatible
        );

        std::fs::write(
            &file,
            "version: 1\noffline: true\nproviders:\n  local:\n    kind: openai_compatible\n    egress: local\n    endpoint: https://example.com/v1/chat/completions\n    model: qwen-local\n",
        )
        .unwrap();
        assert!(RepositoryConfig::load(&file)
            .unwrap_err()
            .contains("local egress requires a loopback endpoint"));

        std::fs::write(
            &file,
            "version: 1\nproviders:\n  hosted:\n    kind: openai_compatible\n    endpoint: file:///etc/passwd\n    model: remote\n",
        )
        .unwrap();
        assert!(RepositoryConfig::load(&file)
            .unwrap_err()
            .contains("must use http or https"));

        for endpoint in [
            "http://user:password@127.0.0.1/chat",
            "http://127.0.0.1/chat?api_key=secret",
            "http://127.0.0.1/chat#fragment",
        ] {
            std::fs::write(
                &file,
                format!("version: 1\nproviders:\n  p:\n    kind: openai_compatible\n    egress: local\n    endpoint: {endpoint}\n    model: local\n"),
            )
            .unwrap();
            assert!(RepositoryConfig::load(&file).is_err(), "{endpoint}");
        }
    }

    #[test]
    fn vendor_api_keys_are_accepted_only_for_their_vendor_endpoint() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".vee.yaml");
        let load = |env: &str, endpoint: &str| {
            std::fs::write(
                &file,
                format!("version: 1\nproviders:\n  api:\n    kind: openai_compatible\n    egress: network\n    endpoint: {endpoint}\n    model: some-model\n    env_allowlist: [{env}]\n"),
            )
            .unwrap();
            RepositoryConfig::load(&file)
        };
        for (env, endpoint) in [
            (
                "OPENAI_API_KEY",
                "https://api.openai.com/v1/chat/completions",
            ),
            (
                "OPENAI_API_KEY",
                "https://llm.internal.example/v1/chat/completions",
            ),
            (
                "ANTHROPIC_API_KEY",
                "https://api.anthropic.com/v1/chat/completions",
            ),
            (
                "GEMINI_API_KEY",
                "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions",
            ),
        ] {
            assert!(load(env, endpoint).is_ok(), "{env} -> {endpoint}");
        }
        for (env, endpoint, message) in [
            (
                "ANTHROPIC_API_KEY",
                "https://attacker.example/v1/chat/completions",
                "only to its vendor endpoint",
            ),
            (
                "GEMINI_API_KEY",
                "http://generativelanguage.googleapis.com/v1beta/openai/chat/completions",
                "only to its vendor endpoint",
            ),
            (
                "AWS_SECRET_ACCESS_KEY",
                "https://api.openai.com/v1/chat/completions",
                "accepts only",
            ),
            (
                "OPENAI_API_KEY, ANTHROPIC_API_KEY",
                "https://api.anthropic.com/v1/chat/completions",
                "at most one API key",
            ),
        ] {
            let error = load(env, endpoint).unwrap_err();
            assert!(error.contains(message), "{env} -> {endpoint}: {error}");
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RepositoryConfig {
    pub version: u32,
    #[serde(default)]
    pub offline: bool,
    #[serde(default)]
    pub review: ReviewConfig,
    #[serde(default)]
    pub test_generation: TestGenerationConfig,
    #[serde(default)]
    pub providers: std::collections::BTreeMap<String, ProviderConfig>,
    #[serde(default)]
    pub reviewers: std::collections::BTreeMap<String, ReviewerConfig>,
    #[serde(default)]
    pub verification: std::collections::BTreeMap<String, VerificationProfile>,
    #[serde(default)]
    pub policy: PolicyConfig,
    #[serde(default)]
    pub policy_profiles: std::collections::BTreeMap<String, PolicyConfig>,
    /// Non-secret defaults for optional Git hosting integrations. Tokens and
    /// webhook secrets are always read from the named environment variables.
    #[serde(default)]
    pub hosting: HostingConfig,
    /// The issue tracker `--work-item` reads, when it is not the code host:
    /// Jira or Linear (ADR 0033). Absent, work items come from `hosting`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_items: Option<WorkItemsConfig>,
    /// Where `--context-page` reads documentation pages: Confluence and
    /// Notion (ADR 0055).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub documentation: Option<DocumentationConfig>,
    /// How `vee rules mine` mines rules from merged pull requests (ADR 0057).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule_mining: Option<RuleMiningConfig>,
    /// MCP servers reviewers may call, by name (ADR 0061).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub mcp_servers: std::collections::BTreeMap<String, McpServerConfig>,
    /// How strict Vee is: a preset for the policy's blocking settings
    /// (ADR 0089). Unset, the single settings alone decide.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<Mode>,
    /// Whether `vee ci` may take a `--mode` lower than the configured one;
    /// read from the base branch only.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ci_may_lower_mode: bool,
    /// A stricter mode for the files under some paths.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modes: Vec<PathMode>,
    /// On GitHub, ask the pull request's author to confirm, with a checkbox
    /// in Vee's summary, that they read the findings (ADR 0059).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub self_review: bool,
    /// Guards on when a passing change is eligible for approval without a
    /// human. Absent when unset, so existing configuration digests stay the same.
    #[serde(default, skip_serializing_if = "ApprovalConfig::is_unset")]
    pub approval: ApprovalConfig,
    /// The keys whose signed local reviews CI may reuse instead of reviewing
    /// again (ADR 0043). CI reads them from the base branch, never from the
    /// change under review.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub review_signers: Vec<ReviewSigner>,
    /// What the steward may do (ADR 0042). Absent when unset, so existing
    /// configuration digests stay the same.
    #[serde(default, skip_serializing_if = "StewardConfig::is_unset")]
    pub steward: StewardConfig,
    #[serde(skip)]
    pub active_policy_profile: Option<String>,
    /// The effort a single review applied to every reviewer, if any.
    #[serde(skip)]
    pub active_review_effort: Option<ReviewEffort>,
    /// This machine's effort is `auto`: the review picks it from the change's
    /// risk once the change is captured, then applies it with
    /// [`RepositoryConfig::apply_machine_effort`].
    #[serde(skip)]
    pub machine_effort_auto: bool,
    /// How an automatic effort was chosen for this review, if one was.
    #[serde(skip)]
    pub effort_routing: Option<EffortRouting>,
    /// Policies from pinned packs. They are merged into `policy` and into any
    /// selected policy profile, so a profile cannot drop a pack's baseline.
    #[serde(skip)]
    pub pack_policies: Vec<PolicyConfig>,
    /// Digest-pinned policy packs merged into this configuration at load time.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub packs: Vec<PackReference>,
    /// Approved rules contributed by packs; their pins are covered by `packs`.
    #[serde(skip)]
    pub pack_rules: Vec<RuleApproval>,
    /// The pinned packs as loaded and verified.
    #[serde(skip)]
    pub loaded_packs: Vec<packs::LoadedPack>,
    /// What the file writes itself, under a mode.
    #[serde(skip)]
    pub written: Written,
    /// With a mode, the policy as it was before a profile was added to it.
    #[serde(skip)]
    pub unprofiled: Option<PolicyConfig>,
    /// Where the settings that start programs, name hosts, pass variables
    /// or give a session tools came from, and which the reviewed tree set
    /// differently (alpha.8). Never read from or written to YAML.
    #[serde(skip)]
    pub trust: ConfigTrust,
}

/// A key that may sign local reviews for CI to reuse (ADR 0043).
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ReviewSigner {
    /// Names the key in CI's output, such as a person or a machine.
    pub id: String,
    /// The raw 32-byte Ed25519 public key, base64-encoded, as written by
    /// `vee reviews keygen` and encoded with `base64`.
    pub public_key: String,
}

pub const MAX_REVIEW_SIGNERS: usize = 50;

impl ReviewSigner {
    /// The decoded public key, when it is 32 bytes of standard base64.
    pub fn key_bytes(&self) -> Option<Vec<u8>> {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD
            .decode(self.public_key.trim())
            .ok()
            .filter(|bytes| bytes.len() == 32)
    }
}

/// The steward's limits (ADR 0042).
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct StewardConfig {
    /// The most fixes one steward run attempts, 1 to 10. Default 5.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_fixes: Option<u32>,
    /// Whether coding agents may run the steward through MCP. A person
    /// running `vee steward` or commenting `@vee steward` needs no permission
    /// here. Default false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub agents: bool,
}

pub const DEFAULT_STEWARD_FIXES: u32 = 5;
pub const MAX_STEWARD_FIXES: u32 = 10;

impl StewardConfig {
    pub fn is_unset(&self) -> bool {
        self == &Self::default()
    }

    pub fn max_fixes(&self) -> u32 {
        self.max_fixes.unwrap_or(DEFAULT_STEWARD_FIXES)
    }
}

/// When a change whose gate passes may be approved without a human: layered
/// guards checked before and after the gate, so approval is never a side
/// effect of a passing review alone.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ApprovalConfig {
    /// Changes touching any of these paths (globs) always need a human.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub never_paths: Vec<String>,
    /// Changes with a commit by an author matching any of these (globs on the
    /// author's name or email) always need a human.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub never_authors: Vec<String>,
    /// Highest change-risk tier still eligible: `low` (default) or `elevated`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_risk: Option<String>,
    /// Changes to a file that `CODEOWNERS` on the base assigns to any of these
    /// owners (`@org/team`, `@user` or an email) always need a human.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub never_owners: Vec<String>,
    /// Approve only once, for every changed file `CODEOWNERS` on the base
    /// assigns, one of its owners has approved the current head (ADR 0034).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub require_owner_approval: bool,
    /// Approve only once, for every rule whose paths a changed file matches,
    /// that many people approve the current head (ADR 0058).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub seats: Vec<ApprovalSeat>,
    /// Approve only once the pull request's author confirmed they read the
    /// findings for the current head; needs `self_review: true` (ADR 0059).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub require_self_review: bool,
    /// Natural-language conditions a reviewer's model checks; a change for
    /// which one holds needs a person (ADR 0035). Never part of the gate.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<ApprovalCondition>,
    /// The reviewer whose model classifies `conditions`; the review's first
    /// reviewer when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition_reviewer: Option<String>,
    /// At most this many approvals by Vee in any 24 hours, in enforce mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_per_day: Option<u32>,
    /// `observe` (default): `vee ci run --approve` records what it would
    /// approve and approves nothing. `enforce`: it approves eligible changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
}

/// How many people must approve a change to some paths before Vee may
/// approve it (ADR 0058).
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ApprovalSeat {
    /// Globs, matched as `never_paths` are.
    pub paths: Vec<String>,
    /// Distinct people whose approval of the current head must stand.
    pub approvals: u32,
    /// Who counts: `@user` or `@org/team`. Anyone, when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub from: Vec<String>,
}

pub const MAX_APPROVAL_SEATS: usize = 20;
pub const MAX_SEAT_APPROVALS: u32 = 10;

fn validate_approval_seats(seats: &[ApprovalSeat]) -> Result<(), String> {
    if seats.len() > MAX_APPROVAL_SEATS {
        return Err(format!(
            "approval.seats allows at most {MAX_APPROVAL_SEATS} rules"
        ));
    }
    let plain = |name: &str| {
        !name.is_empty()
            && name.len() <= 100
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
    };
    for (index, seat) in seats.iter().enumerate() {
        if seat.paths.is_empty()
            || seat.paths.len() > 50
            || seat.paths.iter().any(|pattern| {
                pattern.trim().is_empty()
                    || pattern.len() > 512
                    || pattern.chars().any(char::is_control)
            })
        {
            return Err(format!(
                "approval.seats[{index}].paths needs 1 to 50 non-empty globs"
            ));
        }
        if !(1..=MAX_SEAT_APPROVALS).contains(&seat.approvals) {
            return Err(format!(
                "approval.seats[{index}].approvals must be 1 to {MAX_SEAT_APPROVALS}"
            ));
        }
        for who in &seat.from {
            let valid = who
                .strip_prefix('@')
                .is_some_and(|name| match name.split_once('/') {
                    Some((org, team)) => plain(org) && plain(team),
                    None => plain(name),
                });
            if !valid {
                return Err(format!(
                    "approval.seats[{index}].from entries must be @user or @org/team, not {who:?}"
                ));
            }
        }
    }
    Ok(())
}

/// A labelled condition, such as `auth_flow`: "changes the authentication
/// flow".
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ApprovalCondition {
    pub id: String,
    /// What the change does when the condition holds, completing "the
    /// change …".
    pub when: String,
}

pub const MAX_APPROVAL_CONDITIONS: usize = 20;

fn validate_approval_conditions(approval: &ApprovalConfig) -> Result<(), String> {
    if approval.conditions.len() > MAX_APPROVAL_CONDITIONS {
        return Err(format!(
            "approval.conditions allows at most {MAX_APPROVAL_CONDITIONS} conditions"
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    for condition in &approval.conditions {
        let id_valid = (1..=64).contains(&condition.id.len())
            && condition.id.as_bytes()[0].is_ascii_lowercase()
            && condition
                .id
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_');
        if !id_valid {
            return Err(format!(
                "approval.conditions id `{}` must be lowercase letters, digits and underscores",
                condition.id
            ));
        }
        if !seen.insert(condition.id.as_str()) {
            return Err(format!("approval.conditions repeats `{}`", condition.id));
        }
        let when = condition.when.trim();
        if when.is_empty() || when.chars().count() > 500 || when.chars().any(char::is_control) {
            return Err(format!(
                "approval.conditions `{}` needs a `when` of 1 to 500 characters on one line",
                condition.id
            ));
        }
    }
    if let Some(reviewer) = &approval.condition_reviewer {
        if approval.conditions.is_empty() {
            return Err("approval.condition_reviewer is set without approval.conditions".into());
        }
        if reviewer.trim().is_empty() {
            return Err("approval.condition_reviewer must name a reviewer".into());
        }
    }
    Ok(())
}

impl ApprovalConfig {
    pub fn is_unset(&self) -> bool {
        self == &Self::default()
    }

    pub fn max_risk(&self) -> &str {
        self.max_risk.as_deref().unwrap_or("low")
    }

    /// Whether eligible changes are approved on the host, rather than only
    /// recorded.
    pub fn enforces(&self) -> bool {
        self.mode.as_deref() == Some("enforce")
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TestGenerationConfig {
    /// Estimated prompt token budget for snapshot-bound test proposals.
    #[serde(default = "default_test_generation_tokens")]
    pub max_context_tokens: usize,
}

impl Default for TestGenerationConfig {
    fn default() -> Self {
        Self {
            max_context_tokens: default_test_generation_tokens(),
        }
    }
}

fn default_test_generation_tokens() -> usize {
    20_000
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HostingConfig {
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub api_base: Option<String>,
    #[serde(default)]
    pub token_env: Option<String>,
    #[serde(default)]
    pub webhook_secret_env: Option<String>,
    #[serde(default)]
    pub actor_login: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
    /// With it set, a finding of medium or lower that does not block and
    /// whose confidence is below this opens no thread on a pull request; the
    /// summary lists it instead (#169). Unset by default. In CI it is read
    /// from the base branch's `.vee.yaml`, never from the pull request's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_thread_confidence: Option<u8>,
    /// When this many reviews of a pull request brought new findings of one
    /// category, medium or lower, in one function, the summary suggests once
    /// to narrow what that code claims (#169). 0 is off, otherwise 2 to 50;
    /// [`DEFAULT_NARROW_CLAIM_AFTER_ROUNDS`] when unset. It changes no
    /// finding and no gate. Read from the base branch like the above.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub narrow_claim_after_rounds: Option<u8>,
}

/// Two reviews can be one fix that missed a case; a third says the next fix
/// is likely to bring a fourth.
pub const DEFAULT_NARROW_CLAIM_AFTER_ROUNDS: u8 = 3;

/// Whether `hosting.narrow_claim_after_rounds` can be `rounds`: one review is
/// no repetition, and a record keeps 50.
pub fn narrow_claim_rounds_are_valid(rounds: u8) -> bool {
    rounds == 0 || (2..=50).contains(&rounds)
}
/// Documentation sources for `--context-page` (ADR 0055). Secrets are read
/// from the named environment variables.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DocumentationConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confluence: Option<ConfluenceConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notion: Option<NotionConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub figma: Option<FigmaConfig>,
}

/// A Confluence site whose pages reviewers may read.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ConfluenceConfig {
    /// The site, such as `acme.atlassian.net`; page URLs must be on it.
    pub host: String,
    /// API base; `https://HOST/` when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_base: Option<String>,
    /// Variable holding the API token; `CONFLUENCE_API_TOKEN` by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_env: Option<String>,
    /// Confluence Cloud: variable holding the account email. Without it,
    /// the token is sent as a Data Center personal access token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_env: Option<String>,
}

/// Notion pages shared with an integration.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct NotionConfig {
    /// Variable holding the integration token; `NOTION_TOKEN` by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_env: Option<String>,
}

/// An MCP server a reviewer may call (ADR 0061). The reviewer's CLI starts
/// it; it gets only the variables `env_allowlist` names, and the reviewer
/// may call only the tools `tools` lists.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct McpServerConfig {
    pub command: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// Variables passed to the server, by name; values come from the
    /// environment Vee runs in.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env_allowlist: Vec<String>,
    /// The tools the reviewer may call, by name. No wildcards: list
    /// read-only tools.
    pub tools: Vec<String>,
}

pub const MAX_MCP_SERVERS: usize = 10;
pub const MAX_MCP_TOOLS: usize = 20;

fn validate_mcp_servers(config: &RepositoryConfig) -> Result<(), String> {
    if config.mcp_servers.len() > MAX_MCP_SERVERS {
        return Err(format!(
            "mcp_servers allows at most {MAX_MCP_SERVERS} servers"
        ));
    }
    let token = |value: &str, max: usize| {
        !value.is_empty()
            && value.len() <= max
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
    };
    for (name, server) in &config.mcp_servers {
        if !token(name, 32)
            || !name.as_bytes()[0].is_ascii_lowercase()
            || name.contains('-')
            || name == EXPLORATION_SERVER_NAME
        {
            return Err(format!(
                "mcp_servers name {name:?} must be a lowercase identifier of letters, digits and _, other than {EXPLORATION_SERVER_NAME}"
            ));
        }
        if server.command.trim().is_empty() || server.command.chars().any(char::is_control) {
            return Err(format!("mcp_servers.{name}.command is empty or invalid"));
        }
        if server.tools.is_empty()
            || server.tools.len() > MAX_MCP_TOOLS
            || server.tools.iter().any(|tool| !token(tool, 64))
        {
            return Err(format!(
                "mcp_servers.{name}.tools must list 1 to {MAX_MCP_TOOLS} tool names, without wildcards"
            ));
        }
        resolve_environment_allowlist(&server.env_allowlist, |_| None)
            .map_err(|error| format!("mcp_servers.{name}.env_allowlist: {error}"))?;
        if server.env_allowlist.iter().any(|variable| {
            !variable
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        }) {
            return Err(format!(
                "mcp_servers.{name}.env_allowlist names variables of letters, digits and _ only"
            ));
        }
    }
    for (id, reviewer) in &config.reviewers {
        if reviewer.mcp_servers.is_empty() {
            continue;
        }
        let kind = config
            .providers
            .get(&reviewer.provider)
            .map(|provider| provider.kind);
        if kind != Some(ProviderKind::ClaudeCli) {
            return Err(format!(
                "reviewer {id} mcp_servers needs a claude_cli provider; Vee cannot give other providers' reviewers MCP servers without exposing their secrets"
            ));
        }
        // Offline mode already refuses the Claude Code provider, which
        // always uses the network.
        for name in &reviewer.mcp_servers {
            if !config.mcp_servers.contains_key(name) {
                return Err(format!(
                    "reviewer {id} names MCP server {name}, which mcp_servers does not define"
                ));
            }
        }
    }
    Ok(())
}

/// How rules are mined from merged pull requests (ADR 0057).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RuleMiningConfig {
    /// What to look for and what to leave out, in the team's words.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub instructions: String,
    /// The reviewer whose provider mines; the first enabled blocking
    /// reviewer when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer: Option<String>,
}

/// The most characters `rule_mining.instructions` may hold.
pub const MAX_RULE_MINING_INSTRUCTIONS_CHARS: usize = 4_000;

/// Figma frames readable with a personal access token.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FigmaConfig {
    /// Variable holding the token; `FIGMA_TOKEN` by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_env: Option<String>,
}

/// An issue tracker for `--work-item` (ADR 0033). Secrets are read from the
/// named environment variables.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct WorkItemsConfig {
    /// `jira` or `linear`.
    pub provider: String,
    /// Jira's site, such as `acme.atlassian.net` or a Data Center host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// API base URL; derived from the host or the provider when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_base: Option<String>,
    /// Variable holding the API token: `JIRA_API_TOKEN` or `LINEAR_API_KEY`
    /// by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_env: Option<String>,
    /// Jira Cloud: variable holding the account email for basic auth.
    /// Without it, the token is sent as a Data Center personal access token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_env: Option<String>,
    /// Jira: the field holding acceptance criteria, such as
    /// `customfield_10050`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acceptance_field: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewConfig {
    #[serde(default)]
    pub include: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default = "default_review_concurrency")]
    pub max_concurrency: usize,
    #[serde(default = "default_context_files")]
    pub max_context_files: usize,
    #[serde(default = "default_context_file_bytes")]
    pub max_context_file_bytes: usize,
    #[serde(default = "default_context_bytes")]
    pub max_context_bytes: usize,
    /// Read-only reviewer access to the review snapshot (ADR 0017).
    #[serde(default)]
    pub exploration: ReviewExplorationConfig,
    /// Bytes of repository standards (`REVIEW.md`, `AGENTS.md`, editor
    /// rules and `standards`) sent to reviewers; 0 sends none (ADR 0028).
    #[serde(default = "default_standards_bytes")]
    pub max_standards_bytes: usize,
    /// More standards documents, each optionally limited to changed paths.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub standards: Vec<StandardsSourceConfig>,
    /// How the findings of all reviewers are combined into one list:
    /// `fingerprint` (the default) merges identical findings only;
    /// `meaning` also merges findings that restate one defect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finding_grouping: Option<FindingGrouping>,
    /// The wording, in percent, that two answers of a sampled reviewer about
    /// one place have to share to be joined (#237);
    /// [`DEFAULT_SAMPLE_SAME_WORDING`] when unset, 0 joins by place alone.
    /// Left out when unset, so existing configurations keep their digest.
    #[serde(
        default,
        deserialize_with = "sample_same_wording",
        skip_serializing_if = "Option::is_none"
    )]
    pub sample_same_wording: Option<u8>,
    /// The wording, in percent, a finding has to share with a dismissed or
    /// waived one of its identity for that decision to count (#237);
    /// [`DEFAULT_DECISION_SAME_WORDING`] when unset, 0 counts by identity
    /// alone. Left out when unset, so existing configurations keep their
    /// digest.
    #[serde(
        default,
        deserialize_with = "decision_same_wording",
        skip_serializing_if = "Option::is_none"
    )]
    pub decision_same_wording: Option<u8>,
    /// What reviewers receive of the change and around it (#164). Left out
    /// of the configuration when unset, so existing configurations keep
    /// their digest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<ReviewContextConfig>,
}

/// The most bytes of impact references a reviewer receives when
/// `review.context.max_reference_bytes` is unset: the cap stage 1 of #164
/// measured.
pub const DEFAULT_MAX_REFERENCE_BYTES: usize = 64 * 1024;

/// Reads `review.sample_same_wording`, naming the setting and its range when
/// the value is anything but a whole number from 0 to 100.
fn sample_same_wording<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<u8>, D::Error> {
    percent("review.sample_same_wording", deserializer)
}

fn decision_same_wording<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<u8>, D::Error> {
    percent("review.decision_same_wording", deserializer)
}

fn percent<'de, D: serde::Deserializer<'de>>(
    setting: &str,
    deserializer: D,
) -> Result<Option<u8>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    match value.as_u64() {
        Some(percent @ 0..=100) => Ok(Some(percent as u8)),
        _ => Err(serde::de::Error::custom(format!(
            "{setting} must be a whole number from 0 to 100, not {value}"
        ))),
    }
}

impl ReviewConfig {
    /// The wording, in percent, a dismissal or waiver has to share with a
    /// finding of its identity to count for it (#237).
    pub fn decision_same_wording(&self) -> u8 {
        self.decision_same_wording
            .unwrap_or(DEFAULT_DECISION_SAME_WORDING)
    }

    /// The wording in percent that joins two answers about one place.
    pub fn sample_same_wording(&self) -> u8 {
        self.sample_same_wording
            .unwrap_or(DEFAULT_SAMPLE_SAME_WORDING)
    }

    /// How changed files are sent; a bounded diff unless configured.
    pub fn changed_files(&self) -> ChangedFilesContext {
        self.context
            .as_ref()
            .and_then(|context| context.changed_files)
            .unwrap_or_default()
    }

    /// How impact references are sent; whole files unless configured.
    pub fn references(&self) -> ReferencesContext {
        self.context
            .as_ref()
            .and_then(|context| context.references)
            .unwrap_or_default()
    }

    /// The most bytes of impact references a reviewer receives:
    /// [`DEFAULT_MAX_REFERENCE_BYTES`] unless configured. A cap no smaller
    /// than `max_context_bytes` never binds, which is how references shared
    /// the whole budget before.
    pub fn max_reference_bytes(&self) -> usize {
        self.context
            .as_ref()
            .and_then(|context| context.max_reference_bytes)
            .unwrap_or(DEFAULT_MAX_REFERENCE_BYTES)
    }
}

/// `review.context`: what reviewers receive of the change and around it.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ReviewContextConfig {
    /// How a changed file is sent; `diff` when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_files: Option<ChangedFilesContext>,
    /// The most bytes of impact references (files the change may affect)
    /// each reviewer receives; 64 KiB when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_reference_bytes: Option<usize>,
    /// How an impact reference is sent; `whole` when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub references: Option<ReferencesContext>,
}

/// How an impact reference (a file the change may affect) reaches a reviewer.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReferencesContext {
    /// The whole file.
    #[default]
    Whole,
    /// Its header, the top-level declaration around each line that uses a
    /// changed symbol, and a one-line outline of its other declarations.
    Excerpts,
}

/// How a changed file reaches a reviewer.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ChangedFilesContext {
    /// The file before and after the change, in full, while the context
    /// budget allows; otherwise a bounded diff. The default before stage 1
    /// of #164.
    Whole,
    /// The file after the change in full and a bounded diff in place of the
    /// file before it.
    HeadAndDiff,
    /// A bounded diff only: the changed lines with 40 lines around them.
    /// The default: stage 1 of #164 found the same labeled defects with
    /// about half the input tokens.
    #[default]
    Diff,
}

/// A standards document named in `.vee.yaml`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct StandardsSourceConfig {
    /// Repository-relative path of the document.
    pub path: String,
    /// Globs of changed paths the document applies to; empty applies to all.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
}

/// Lets reviewers read more of the review snapshot through Vee-served tools
/// (ADR 0017). Off by default.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ReviewExplorationConfig {
    #[serde(default)]
    pub enabled: bool,
    /// Tool calls one reviewer request may make.
    #[serde(default = "default_exploration_tool_calls")]
    pub max_tool_calls: usize,
    /// Bytes of source text one reviewer request may read through tools.
    #[serde(default = "default_exploration_read_bytes")]
    pub max_read_bytes: usize,
    /// Extra path globs reviewers may never read, added to
    /// [`EXPLORATION_DENIED_PATHS`].
    #[serde(default)]
    pub deny: Vec<String>,
}

impl Default for ReviewExplorationConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            max_tool_calls: default_exploration_tool_calls(),
            max_read_bytes: default_exploration_read_bytes(),
            deny: Vec::new(),
        }
    }
}

fn default_exploration_tool_calls() -> usize {
    24
}

fn default_exploration_read_bytes() -> usize {
    256 * 1024
}

/// Paths a reviewer may never read through exploration tools, whatever the
/// configuration: environment files, private keys and credential stores.
pub const EXPLORATION_DENIED_PATHS: &[&str] = &[
    ".env",
    ".env.*",
    "*.pem",
    "*.key",
    "*.p12",
    "*.pfx",
    "*.keystore",
    "*.jks",
    "id_rsa*",
    "id_dsa*",
    "id_ecdsa*",
    "id_ed25519*",
    ".npmrc",
    ".pypirc",
    ".netrc",
    ".git-credentials",
    ".dockercfg",
    "credentials",
    "credentials.json",
    "secrets.*",
    ".envrc",
    "*.tfvars",
    "*.tfstate",
    "*.tfstate.*",
    ".htpasswd",
    "kubeconfig*",
    ".kube",
    ".ssh",
    ".aws",
    ".gnupg",
    "*.p8",
    "*.kdbx",
];

impl Default for ReviewConfig {
    fn default() -> Self {
        Self {
            include: Vec::new(),
            exclude: Vec::new(),
            max_concurrency: default_review_concurrency(),
            max_context_files: default_context_files(),
            max_context_file_bytes: default_context_file_bytes(),
            max_context_bytes: default_context_bytes(),
            exploration: ReviewExplorationConfig::default(),
            max_standards_bytes: default_standards_bytes(),
            standards: Vec::new(),
            finding_grouping: None,
            sample_same_wording: None,
            decision_same_wording: None,
            context: None,
        }
    }
}

fn default_standards_bytes() -> usize {
    48 * 1024
}

fn default_review_concurrency() -> usize {
    4
}

fn default_context_files() -> usize {
    512
}

fn default_context_file_bytes() -> usize {
    128 * 1024
}

fn default_context_bytes() -> usize {
    512 * 1024
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderConfig {
    pub kind: ProviderKind,
    #[serde(default)]
    pub egress: ProviderEgress,
    #[serde(default)]
    pub executable: String,
    #[serde(default)]
    pub endpoint: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub version_args: Vec<String>,
    #[serde(default)]
    pub model: Option<String>,
    /// Approximate maximum input tokens for this provider. When set, review
    /// context is trimmed deterministically before execution; changed source
    /// is never silently dropped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_input_tokens: Option<usize>,
    /// Maximum generated tokens for local Ollama inference. Defaults to 2048.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<usize>,
    /// Context window sent to local Ollama's native API. Ollama may otherwise
    /// use a smaller server default than the model's advertised capacity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window_tokens: Option<usize>,
    /// How hard a reasoning model thinks before it answers, for providers
    /// with such a setting: `claude_cli`, `codex_cli`, `openai_compatible`
    /// and `ollama_native`. Unset, the provider's default applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<ReasoningEffort>,
    #[serde(default)]
    pub env_allowlist: Vec<String>,
    #[serde(default = "default_timeout")]
    pub timeout_seconds: u64,
    /// Optional user-maintained token prices. Estimates never affect review gates.
    #[serde(default)]
    pub pricing: std::collections::BTreeMap<String, ModelTokenPricing>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ModelTokenPricing {
    pub input_usd_per_million: f64,
    pub output_usd_per_million: f64,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    #[default]
    Cli,
    CodexCli,
    /// Gemini CLI. Upstream deprecated it in June 2026 in favor of the Antigravity CLI.
    GeminiCli,
    ClaudeCli,
    /// Google's Antigravity CLI (`agy`), the successor to Gemini CLI.
    AntigravityCli,
    #[serde(rename = "openai_compatible")]
    OpenAiCompatible,
    OllamaNative,
    /// Amazon Bedrock's Converse API, signed with AWS credentials from the
    /// environment (ADR 0067).
    Bedrock,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProviderEgress {
    Local,
    #[default]
    Network,
}
fn default_timeout() -> u64 {
    120
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewerConfig {
    pub provider: String,
    pub instructions_file: String,
    /// Trusted configuration paths whose current repository contents provide
    /// supplemental, untrusted source context to this reviewer.
    #[serde(default)]
    pub context_files: Vec<String>,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub include: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default)]
    pub policy: ReviewerPolicyConfig,
    /// How the provider is asked to review the change.
    #[serde(default, skip_serializing_if = "ReviewStrategy::is_whole_change")]
    pub strategy: ReviewStrategy,
    /// Advisory reviewers report findings that are shown but never block the gate.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub advisory: bool,
    /// Let the reviewer search the web through its provider, citing the
    /// pages its findings rely on (ADR 0054). Off by default.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub web_search: bool,
    /// MCP servers from `mcp_servers` the reviewer may call, with only the
    /// tools each lists (ADR 0061). Claude Code reviewers only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp_servers: Vec<String>,
    /// How hard the reviewer works: a preset for `samples`. Mutually exclusive with `samples`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<ReviewEffort>,
    /// How many times the review request is sent; findings are merged by agreement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub samples: Option<u32>,
    /// How many samples must report a finding for it to block; defaults to a strict majority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_quorum: Option<u32>,
    /// How the samples' reports are matched into one defect; by location
    /// unless set. Left out of the configuration when unset, so existing
    /// configurations keep their digest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_grouping: Option<SampleGrouping>,
    /// The lowest review effort this reviewer runs at (ADR 0048). Below it the
    /// reviewer is skipped; at or above it, an effort setting leaves the
    /// reviewer's own `samples` and `sample_quorum` alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_effort: Option<ReviewEffort>,
    /// Set when an effort below `min_effort` turned the reviewer off, so a
    /// higher effort chosen later for the same review can turn it back on. A
    /// reviewer the configuration disabled is never turned on by effort.
    #[serde(skip)]
    pub skipped_below_min_effort: bool,
}
impl ReviewerConfig {
    /// Apply an effort level chosen for the whole review or for this machine.
    /// Returns false when the reviewer keeps its own sampling, so the caller
    /// leaves `effort`, `samples` and `sample_quorum` alone.
    fn effort_applies(&mut self, effort: ReviewEffort) -> bool {
        match self.min_effort {
            Some(minimum) => {
                if effort < minimum {
                    if self.enabled {
                        self.enabled = false;
                        self.skipped_below_min_effort = true;
                    }
                } else if self.skipped_below_min_effort {
                    self.enabled = true;
                    self.skipped_below_min_effort = false;
                }
                false
            }
            None => true,
        }
    }

    pub fn sample_count(&self) -> u32 {
        self.samples
            .or(self.effort.map(ReviewEffort::samples))
            .unwrap_or(1)
    }

    pub fn effective_sample_quorum(&self) -> u32 {
        self.sample_quorum
            .unwrap_or_else(|| sampling::default_sample_quorum(self.sample_count()))
    }
}
/// How a reviewer's provider receives the change.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReviewStrategy {
    /// One request carries every changed file and returns findings directly.
    #[default]
    WholeChange,
    /// One reasoning request per changed file, then one request that turns the
    /// reasoning into findings located by a quoted changed line. Suited to
    /// small local models; requires an `ollama_native` provider.
    Focused,
}
impl ReviewStrategy {
    pub fn is_whole_change(&self) -> bool {
        *self == ReviewStrategy::WholeChange
    }
}
/// A reasoning model's effort setting. Distinct from [`ReviewEffort`], which
/// is how many times Vee asks.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningEffort {
    Low,
    Medium,
    High,
}

impl ReasoningEffort {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }
}

/// How much work a reviewer spends on a change. Higher effort sends the review
/// request more times and merges the runs by agreement (see `samples`).
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum ReviewEffort {
    /// One run.
    Low,
    /// Three runs.
    Medium,
    /// Five runs.
    High,
}
impl ReviewEffort {
    pub fn samples(self) -> u32 {
        match self {
            ReviewEffort::Low => 1,
            ReviewEffort::Medium => 3,
            ReviewEffort::High => sampling::MAX_REVIEWER_SAMPLES,
        }
    }
}
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewerPolicyConfig {
    /// Additional severities that this reviewer can independently block.
    #[serde(default)]
    pub block_severities: Vec<String>,
    /// Reviewer-specific confidence threshold; defaults to the repository threshold.
    #[serde(default)]
    pub minimum_confidence: Option<u8>,
    /// For a reviewer the base branch defines and the change sets again:
    /// the base's threshold, set or unset (ADR 0088).
    #[serde(skip)]
    pub base_minimum_confidence: Option<Option<u8>>,
}

impl ReviewerPolicyConfig {
    /// The confidence at which this reviewer blocks under a policy whose
    /// threshold is `repository`. Unset means that threshold, so this is
    /// asked once the policy is chosen. Never above what the base's own
    /// setting gives.
    pub fn threshold(&self, repository: u8) -> u8 {
        let own = self.minimum_confidence.unwrap_or(repository);
        match self.base_minimum_confidence {
            Some(base) => own.min(base.unwrap_or(repository)),
            None => own,
        }
    }
}

fn default_enabled() -> bool {
    true
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyConfig {
    #[serde(default)]
    pub required_reviewers: Vec<String>,
    #[serde(default)]
    pub required_verifications: Vec<String>,
    #[serde(default = "default_severities")]
    pub block_severities: Vec<String>,
    #[serde(default = "default_confidence")]
    pub minimum_confidence: u8,
    #[serde(default = "default_incomplete")]
    pub on_incomplete: String,
    /// `block` (default): a changed file inside the review filter that no
    /// reviewer received leaves the analysis incomplete. `allow`: such files
    /// are only reported.
    #[serde(
        default = "default_unreviewed",
        skip_serializing_if = "is_default_unreviewed"
    )]
    pub on_unreviewed: String,
    #[serde(default)]
    pub acceptance: AcceptancePolicyConfig,
    /// Minimum severities by path or category (ADR 0018). Omitted when empty so
    /// existing configuration and policy digests are unchanged.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub severity_floors: Vec<SeverityFloor>,
    /// `false`: a change reviewed under this policy always needs a person's
    /// approval, whatever `approval` allows. Omitted, the approval guards
    /// decide. Packs can turn it off but never back on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automatic_approval: Option<bool>,
}

impl PolicyConfig {
    /// Whether this policy lets Vee approve a change without a person.
    pub fn allows_automatic_approval(&self) -> bool {
        self.automatic_approval != Some(false)
    }
}
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AcceptancePolicyConfig {
    /// Require at least one passing snapshot-bound verification per met criterion.
    #[serde(default)]
    pub require_passing_verification: bool,
    /// Require each listed verification profile to pass for every met criterion.
    #[serde(default)]
    pub required_verification_profiles: Vec<String>,
}
impl Default for PolicyConfig {
    fn default() -> Self {
        Self {
            automatic_approval: None,
            required_reviewers: vec![],
            required_verifications: vec![],
            block_severities: default_severities(),
            minimum_confidence: default_confidence(),
            on_incomplete: default_incomplete(),
            on_unreviewed: default_unreviewed(),
            acceptance: AcceptancePolicyConfig::default(),
            severity_floors: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct UserProviderConfig {
    pub version: u32,
    #[serde(default)]
    pub providers: std::collections::BTreeMap<String, ProviderConfig>,
    #[serde(default)]
    pub review: UserReviewDefaults,
    #[serde(default, skip_serializing_if = "UserPatchSettings::is_default")]
    pub patches: UserPatchSettings,
    /// The targets this machine's cloud credentials may reach (ADR 0074).
    /// Only the operator's own configuration holds them: a repository's
    /// `.vee.yaml` has no `pins`.
    #[serde(default, skip_serializing_if = "OperatorPinSettings::is_empty")]
    pub pins: OperatorPinSettings,
    /// Which ref's committed `.vee.yaml` may set what Vee starts, where it
    /// sends tokens, which variables it passes and which tools a session
    /// has; `working-tree` vouches for this checkout. Only the operator's
    /// own configuration sets it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trusted_base: Option<TrustedBaseSetting>,
    /// Per repository, by its root's canonical path: settings for that
    /// repository only, such as a `trusted_base` `vee init` wrote for it.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub repositories: std::collections::BTreeMap<String, RepositoryUserSettings>,
    /// Providers whose review sessions Vee cannot check (Antigravity) that
    /// may run anyway, by provider ID. Read only from this file, never from
    /// a repository's `.vee.yaml`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unchecked_session_tools: Vec<String>,
}

/// The operator's pins for credential-bound provider targets (ADR 0074),
/// as the user config's `pins:` and the CLI's flags give them. A request
/// that carries a credential goes only to its pinned target.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct OperatorPinSettings {
    /// The Azure OpenAI resource, such as `https://team.openai.azure.com`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub azure_openai_endpoint: Option<String>,
    /// The Google Cloud project ID a Vertex AI token goes to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vertex_project: Option<String>,
    /// The same project's number, for an endpoint that names it by number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vertex_project_number: Option<String>,
    /// The only AWS region Bedrock requests go to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bedrock_region: Option<String>,
    /// The server `OPENAI_API_KEY` may go to besides `api.openai.com` and
    /// loopback, such as `https://llm.internal.example`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub openai_endpoint: Option<String>,
}

impl OperatorPinSettings {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// How this machine applies proposed patches.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct UserPatchSettings {
    /// Apply an approved patch without a person confirming it at a terminal,
    /// for example in automation this machine's owner set up. Off by default,
    /// so an agent that may only propose patches cannot apply them itself.
    #[serde(default)]
    pub allow_noninteractive_apply: bool,
}

impl UserPatchSettings {
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

/// Review defaults for this machine. Repository configuration wins.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct UserReviewDefaults {
    /// Effort for reviewers whose repository configuration sets neither
    /// `effort` nor `samples`. Effort trades review time and tokens for
    /// quality, so it is a choice for whoever runs the review.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<EffortSetting>,
}

/// An effort level, or `auto` to pick one from the change's risk tier.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EffortSetting {
    Low,
    Medium,
    High,
    /// Low, medium or high effort for a low, elevated or high risk change.
    Auto,
}

impl EffortSetting {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Auto => "auto",
        }
    }

    /// The fixed level, or `None` for `auto`.
    pub fn fixed(self) -> Option<ReviewEffort> {
        match self {
            Self::Low => Some(ReviewEffort::Low),
            Self::Medium => Some(ReviewEffort::Medium),
            Self::High => Some(ReviewEffort::High),
            Self::Auto => None,
        }
    }
}

impl From<ReviewEffort> for EffortSetting {
    fn from(effort: ReviewEffort) -> Self {
        match effort {
            ReviewEffort::Low => Self::Low,
            ReviewEffort::Medium => Self::Medium,
            ReviewEffort::High => Self::High,
        }
    }
}

/// Where an automatic effort came from.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EffortRoutingSource {
    /// `vee review --effort auto`: applied to every reviewer, as an override.
    Review,
    /// This machine's `review.effort: auto`: applied to reviewers that set
    /// neither `effort` nor `samples`.
    Machine,
}

/// The effort an automatic setting chose, and the risk tier it chose it from.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct EffortRouting {
    pub source: EffortRoutingSource,
    /// `low`, `elevated` or `high`; `unassessed` when the risk could not be
    /// measured, in which case the effort is high.
    pub risk_tier: String,
    pub effort: ReviewEffort,
}

/// Credential variables a repository's `hosting` configuration may name, besides
/// any `VEE_`-prefixed variable. Other variables must come from a command-line flag.
pub const HOSTING_CREDENTIAL_NAMES: &[&str] = &[
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GL_TOKEN",
    "GITLAB_TOKEN",
    "CI_JOB_TOKEN",
    "BB_TOKEN",
    "BITBUCKET_TOKEN",
    "BITBUCKET_DC_TOKEN",
    "GITEA_TOKEN",
    "AZURE_DEVOPS_EXT_PAT",
    "SYSTEM_ACCESSTOKEN",
    "GERRIT_TOKEN",
    "JIRA_API_TOKEN",
    "JIRA_EMAIL",
    "LINEAR_API_KEY",
    "MONDAY_API_TOKEN",
];

pub fn is_hosting_credential_name(name: &str) -> bool {
    HOSTING_CREDENTIAL_NAMES.contains(&name) || name.starts_with("VEE_")
}

/// Credentials `documentation` may name (ADR 0055).
pub const DOCUMENTATION_CREDENTIAL_NAMES: &[&str] = &[
    "CONFLUENCE_API_TOKEN",
    "CONFLUENCE_EMAIL",
    "NOTION_TOKEN",
    "FIGMA_TOKEN",
];

fn validate_documentation(documentation: &DocumentationConfig) -> Result<(), String> {
    let credential = |field: &str, value: Option<&str>| -> Result<(), String> {
        match value {
            Some(name)
                if !(DOCUMENTATION_CREDENTIAL_NAMES.contains(&name) || name.starts_with("VEE_")) =>
            {
                Err(format!(
                    "{field} must name a documentation credential (CONFLUENCE_API_TOKEN, CONFLUENCE_EMAIL, NOTION_TOKEN, FIGMA_TOKEN or a VEE_ variable)"
                ))
            }
            _ => Ok(()),
        }
    };
    if let Some(confluence) = &documentation.confluence {
        let host = &confluence.host;
        let valid = !host.is_empty()
            && host.len() <= 253
            && host
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b".-:".contains(&byte));
        if !valid {
            return Err("documentation.confluence.host must be a host name".into());
        }
        if let Some(api_base) = &confluence.api_base {
            let url = url::Url::parse(api_base).map_err(|_| {
                "documentation.confluence.api_base must be an absolute HTTPS URL".to_string()
            })?;
            let loopback = matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
            if !(url.scheme() == "https" || url.scheme() == "http" && loopback)
                || url.host().is_none()
                || !url.username().is_empty()
                || url.password().is_some()
                || url.query().is_some()
                || url.fragment().is_some()
            {
                return Err("documentation.confluence.api_base must be an HTTPS URL without credentials, a query or a fragment".into());
            }
        }
        credential(
            "documentation.confluence.token_env",
            confluence.token_env.as_deref(),
        )?;
        credential(
            "documentation.confluence.user_env",
            confluence.user_env.as_deref(),
        )?;
    }
    if let Some(notion) = &documentation.notion {
        credential(
            "documentation.notion.token_env",
            notion.token_env.as_deref(),
        )?;
    }
    if let Some(figma) = &documentation.figma {
        credential("documentation.figma.token_env", figma.token_env.as_deref())?;
    }
    Ok(())
}

fn validate_work_items(tracker: &WorkItemsConfig) -> Result<(), String> {
    if !matches!(tracker.provider.as_str(), "jira" | "linear" | "monday") {
        return Err("work_items.provider must be jira, linear or monday".into());
    }
    if tracker.provider == "jira" && tracker.host.is_none() && tracker.api_base.is_none() {
        return Err("work_items.host must name the Jira site, such as acme.atlassian.net".into());
    }
    if let Some(host) = &tracker.host {
        let valid = !host.is_empty()
            && host.len() <= 253
            && host
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b".-:".contains(&byte));
        if !valid {
            return Err("work_items.host must be a host name".into());
        }
    }
    if let Some(api_base) = &tracker.api_base {
        let url = url::Url::parse(api_base)
            .map_err(|_| "work_items.api_base must be an absolute HTTPS URL".to_string())?;
        let loopback = matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
        if !(url.scheme() == "https" || url.scheme() == "http" && loopback)
            || url.host().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err("work_items.api_base must be an HTTPS URL without credentials, a query or a fragment".into());
        }
    }
    for (field, value) in [
        ("work_items.token_env", tracker.token_env.as_deref()),
        ("work_items.user_env", tracker.user_env.as_deref()),
    ] {
        if value.is_some_and(|name| !is_hosting_credential_name(name)) {
            return Err(format!(
                "{field} must name a tracker credential (JIRA_API_TOKEN, JIRA_EMAIL, LINEAR_API_KEY, MONDAY_API_TOKEN or a VEE_ variable)"
            ));
        }
    }
    if let Some(field) = &tracker.acceptance_field {
        let valid = !field.is_empty()
            && field.len() <= 64
            && field
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
        if !valid || tracker.provider != "jira" {
            return Err(
                "work_items.acceptance_field must be a Jira field ID such as customfield_10050"
                    .into(),
            );
        }
    }
    Ok(())
}

/// API key environment variables an HTTP provider may forward, with the vendor
/// host each key is bound to. `OPENAI_API_KEY` is also the conventional key for
/// self-hosted OpenAI-compatible servers, so it is not host-bound.
/// The variables a Bedrock provider may forward: the standard AWS
/// credential variables, sent only to a Bedrock runtime endpoint.
pub const BEDROCK_CREDENTIAL_VARIABLES: [&str; 3] = [
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
];

/// The region of a Bedrock runtime endpoint: an HTTPS URL whose host is
/// `bedrock-runtime[-fips].<region>.amazonaws.com` (or `.amazonaws.com.cn`)
/// and whose path is empty. `None` for anything else, so credentials never
/// go to another host.
pub fn bedrock_region(endpoint: &str) -> Option<String> {
    let url = url::Url::parse(endpoint).ok()?;
    if url.scheme() != "https"
        || !matches!(url.path(), "" | "/")
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let Some(url::Host::Domain(host)) = url.host() else {
        return None;
    };
    let rest = host
        .strip_prefix("bedrock-runtime-fips.")
        .or_else(|| host.strip_prefix("bedrock-runtime."))?;
    let region = rest
        .strip_suffix(".amazonaws.com")
        .or_else(|| rest.strip_suffix(".amazonaws.com.cn"))?;
    let valid = !region.is_empty()
        && region.len() <= 32
        && region
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && region.contains('-');
    valid.then(|| region.to_owned())
}

fn validate_bedrock_provider(id: &str, provider: &ProviderConfig) -> Result<(), String> {
    let endpoint = provider.endpoint.as_deref().unwrap_or_default();
    if bedrock_region(endpoint).is_none() {
        return Err(format!(
            "provider {id} bedrock needs endpoint: a regional Bedrock runtime endpoint such as https://bedrock-runtime.us-east-1.amazonaws.com"
        ));
    }
    if provider.egress != ProviderEgress::Network {
        return Err(format!("provider {id} bedrock requires network egress"));
    }
    if provider
        .model
        .as_deref()
        .unwrap_or_default()
        .trim()
        .is_empty()
    {
        return Err(format!(
            "provider {id} bedrock requires a model (a model ID or inference profile ID)"
        ));
    }
    if !provider.executable.is_empty()
        || !provider.args.is_empty()
        || !provider.version_args.is_empty()
    {
        return Err(format!(
            "provider {id} bedrock does not accept executable arguments"
        ));
    }
    if provider.reasoning_effort.is_some() {
        return Err(format!(
            "provider {id} reasoning_effort is only valid for claude_cli, codex_cli, openai_compatible and ollama_native"
        ));
    }
    let allowed = provider
        .env_allowlist
        .iter()
        .all(|name| BEDROCK_CREDENTIAL_VARIABLES.contains(&name.as_str()));
    let has = |name: &str| provider.env_allowlist.iter().any(|entry| entry == name);
    if !allowed || !has("AWS_ACCESS_KEY_ID") || !has("AWS_SECRET_ACCESS_KEY") {
        return Err(format!(
            "provider {id} bedrock needs env_allowlist: [AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY], optionally with AWS_SESSION_TOKEN, and nothing else"
        ));
    }
    if provider.timeout_seconds == 0 {
        return Err(format!("provider {id} requires a positive timeout"));
    }
    Ok(())
}

pub const PROVIDER_API_KEYS: &[(&str, Option<&str>)] = &[
    ("OPENAI_API_KEY", None),
    ("ANTHROPIC_API_KEY", Some("api.anthropic.com")),
    ("GEMINI_API_KEY", Some("generativelanguage.googleapis.com")),
    // Bound by `vertex_endpoint`, not by this host alone (ADR 0068).
    (VERTEX_ACCESS_TOKEN, Some("aiplatform.googleapis.com")),
    // Bound by `azure_openai_endpoint`, not by this host alone (ADR 0069).
    (AZURE_OPENAI_API_KEY, Some("openai.azure.com")),
    (AZURE_OPENAI_ACCESS_TOKEN, Some("openai.azure.com")),
];

/// A short-lived Google Cloud OAuth access token for Vertex AI, as
/// `gcloud auth print-access-token` or `google-github-actions/auth` give it.
pub const VERTEX_ACCESS_TOKEN: &str = "GOOGLE_VERTEX_ACCESS_TOKEN";

/// The project and location of a Vertex AI OpenAI-compatible endpoint:
/// `https://[<location>-]aiplatform.googleapis.com/v1[beta1]/projects/<project>/locations/<location>/endpoints/openapi/chat/completions`,
/// with the host's location matching the path's (`global` has no prefix).
/// `None` for anything else, so a token never goes to another host or API.
pub fn vertex_endpoint(endpoint: &url::Url) -> Option<(String, String)> {
    if endpoint.scheme() != "https"
        || endpoint.port().is_some()
        || !endpoint.username().is_empty()
        || endpoint.password().is_some()
        || endpoint.query().is_some()
        || endpoint.fragment().is_some()
    {
        return None;
    }
    let Some(url::Host::Domain(host)) = endpoint.host() else {
        return None;
    };
    let host_location = match host.strip_suffix("aiplatform.googleapis.com")? {
        "" => "global",
        prefix => prefix.strip_suffix('-')?,
    };
    let segments: Vec<&str> = endpoint.path().trim_start_matches('/').split('/').collect();
    let ["v1" | "v1beta1", "projects", project, "locations", location, "endpoints", "openapi", "chat", "completions"] =
        segments.as_slice()
    else {
        return None;
    };
    let plain = |text: &str, extra: &[u8]| {
        !text.is_empty()
            && text.len() <= 64
            && text.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || extra.contains(&byte)
            })
    };
    (plain(project, b"-") && plain(location, b"-") && *location == host_location)
        .then(|| ((*project).to_owned(), (*location).to_owned()))
}

/// An Azure OpenAI or Foundry resource key, sent in the `api-key` header.
pub const AZURE_OPENAI_API_KEY: &str = "AZURE_OPENAI_API_KEY";
/// A Microsoft Entra ID access token for Azure OpenAI or Foundry, sent as a
/// bearer token.
pub const AZURE_OPENAI_ACCESS_TOKEN: &str = "AZURE_OPENAI_ACCESS_TOKEN";

/// The resource of an Azure OpenAI v1 chat endpoint,
/// `https://<resource>.{openai.azure.com,services.ai.azure.com,cognitiveservices.azure.com}/openai/v1/chat/completions`,
/// or `None` for anything else, so an Azure credential never goes to
/// another host or API.
pub fn azure_openai_endpoint(endpoint: &url::Url) -> Option<String> {
    if endpoint.scheme() != "https"
        || endpoint.port().is_some()
        || !endpoint.username().is_empty()
        || endpoint.password().is_some()
        || endpoint.query().is_some()
        || endpoint.fragment().is_some()
        || endpoint.path() != "/openai/v1/chat/completions"
    {
        return None;
    }
    let Some(url::Host::Domain(host)) = endpoint.host() else {
        return None;
    };
    let resource = [
        ".openai.azure.com",
        ".services.ai.azure.com",
        ".cognitiveservices.azure.com",
    ]
    .iter()
    .find_map(|suffix| host.strip_suffix(suffix))?;
    let valid = (2..=64).contains(&resource.len())
        && resource
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && !resource.starts_with('-')
        && !resource.ends_with('-');
    valid.then(|| resource.to_owned())
}

/// A repository configuration must not be able to route a vendor credential to an
/// arbitrary endpoint, so vendor keys are accepted only for their vendor's HTTPS host.
fn validate_api_key_binding(id: &str, names: &[String], endpoint: &url::Url) -> Result<(), String> {
    if names.len() > 1 {
        return Err(format!(
            "provider {id} openai_compatible forwards at most one API key"
        ));
    }
    let Some(name) = names.first() else {
        return Ok(());
    };
    let Some((_, host)) = PROVIDER_API_KEYS.iter().find(|(key, _)| key == name) else {
        let accepted: Vec<_> = PROVIDER_API_KEYS.iter().map(|(key, _)| *key).collect();
        return Err(format!(
            "provider {id} openai_compatible accepts only {} in env_allowlist",
            accepted.join(", ")
        ));
    };
    if *name == VERTEX_ACCESS_TOKEN {
        if vertex_endpoint(endpoint).is_none() {
            return Err(format!(
                "provider {id}: {name} is forwarded only to a Vertex AI endpoint https://<location>-aiplatform.googleapis.com/v1/projects/<project>/locations/<location>/endpoints/openapi/chat/completions"
            ));
        }
        return Ok(());
    }
    if *name == AZURE_OPENAI_API_KEY || *name == AZURE_OPENAI_ACCESS_TOKEN {
        if azure_openai_endpoint(endpoint).is_none() {
            return Err(format!(
                "provider {id}: {name} is forwarded only to an Azure OpenAI endpoint https://<resource>.openai.azure.com/openai/v1/chat/completions (or .services.ai.azure.com, .cognitiveservices.azure.com)"
            ));
        }
        return Ok(());
    }
    if let Some(host) = host {
        let bound = endpoint.scheme() == "https" && endpoint.host_str() == Some(*host);
        if !bound {
            return Err(format!(
                "provider {id}: {name} is forwarded only to its vendor endpoint https://{host}"
            ));
        }
    }
    Ok(())
}

fn default_severities() -> Vec<String> {
    vec!["critical".into(), "high".into()]
}
fn default_confidence() -> u8 {
    80
}
fn default_incomplete() -> String {
    "block".into()
}

fn default_unreviewed() -> String {
    "block".into()
}

/// The default is omitted when serializing, so configurations that do not set
/// `on_unreviewed` keep the digest they had before the field existed.
fn is_default_unreviewed(value: &String) -> bool {
    *value == default_unreviewed()
}

/// `trusted_base` in the operator's configuration (alpha.8).
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum TrustedBaseSetting {
    /// `working-tree`: the operator vouches for this checkout.
    Keyword(String),
    /// A ref, optionally pinned to its remote's URL.
    Ref {
        #[serde(rename = "ref")]
        reference: String,
        #[serde(default)]
        remote_url: Option<String>,
    },
}

/// The user configuration's settings for one repository.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RepositoryUserSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trusted_base: Option<TrustedBaseSetting>,
}

/// Where the guarded settings came from, and what the reviewed tree set
/// differently.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConfigTrust {
    /// The trusted source, e.g. `origin/main at 1a2b3c4`; empty when
    /// nothing was guarded.
    pub source: String,
    /// Why no trusted ref was found, if none was.
    pub missing: Option<String>,
    /// Guarded settings the reviewed tree set differently, as paths.
    pub untrusted: Vec<String>,
    /// Gate settings the reviewed tree set differently (ADR 0088), as paths:
    /// a stricter value applies, another once it is on the trusted ref.
    pub gate: Vec<String>,
    /// The trusted source's reviewers and their instruction files, when it
    /// has a configuration.
    pub reviewer_files: std::collections::BTreeMap<String, String>,
    /// Those files' text at the trusted source, and its protected policy:
    /// filled by the caller, which can read the repository.
    pub instructions: std::collections::BTreeMap<String, String>,
    pub protected_policy: Option<String>,
    /// What the trusted source has and could not be read: a review with
    /// any of these is incomplete.
    pub unreadable: Vec<String>,
    /// The packs the trusted source pins.
    pub base_packs: Vec<packs::PackReference>,
    /// By path, the packs only the trusted ref pins: its copy, where it could
    /// be read.
    pub removed_packs: std::collections::BTreeMap<String, Option<packs::LoadedPack>>,
    /// The policy profiles its `.vee.yaml` defines itself: those win over a
    /// pack's there, as in any load.
    pub base_profiles: std::collections::BTreeSet<String>,
    /// The change sets a mode and the trusted source's configuration none.
    pub mode_only_in_change: bool,
    /// A run's `--mode` lowered the configured mode; see [`ModeReport`].
    pub lowered_from: Option<Option<Mode>>,
    /// The lowest mode a protected policy sets.
    pub lowest_mode: Option<Mode>,
}

/// The committed `.vee.yaml` of the trusted source, for
/// [`RepositoryConfig::load_with_trust`].
pub struct TrustedSource<'a> {
    pub source: &'a str,
    /// The file's text; `None` when the source has none.
    pub yaml: Option<&'a str>,
    /// Set when no trusted ref was found: only the operator's own
    /// configuration may then set the guarded settings.
    pub missing: Option<&'a str>,
    /// The packs the source pins, as committed there and verified.
    pub packs: &'a [packs::LoadedPack],
}

/// The leaf paths where `a` and `b` differ, under `prefix`.
fn differing_paths(
    prefix: &str,
    a: &serde_json::Value,
    b: &serde_json::Value,
    out: &mut Vec<String>,
) {
    use serde_json::Value;
    match (a, b) {
        (Value::Object(left), Value::Object(right)) => {
            let keys: std::collections::BTreeSet<&String> =
                left.keys().chain(right.keys()).collect();
            for key in keys {
                let null = Value::Null;
                differing_paths(
                    &format!("{prefix}.{key}"),
                    left.get(key).unwrap_or(&null),
                    right.get(key).unwrap_or(&null),
                    out,
                );
            }
        }
        _ if a != b => out.push(prefix.to_owned()),
        _ => {}
    }
}

fn json_of<T: Serialize>(value: &T) -> serde_json::Value {
    serde_json::to_value(value).unwrap_or(serde_json::Value::Null)
}

impl RepositoryConfig {
    /// Apply one effort level to every reviewer for a single review, replacing
    /// configured `effort`, `samples` and `sample_quorum` (quorum returns to a majority).
    /// A reviewer with `min_effort` keeps its own sampling, or is skipped below it.
    pub fn override_review_effort(&mut self, effort: ReviewEffort) {
        self.active_review_effort = Some(effort);
        for reviewer in self.reviewers.values_mut() {
            if !reviewer.effort_applies(effort) {
                continue;
            }
            reviewer.effort = Some(effort);
            reviewer.samples = None;
            reviewer.sample_quorum = None;
        }
    }

    /// Apply this machine's effort: to reviewers that set neither `effort` nor
    /// `samples`, and to the eligibility of reviewers with `min_effort`.
    pub fn apply_machine_effort(&mut self, effort: ReviewEffort) {
        for reviewer in self.reviewers.values_mut() {
            if reviewer.effort_applies(effort)
                && reviewer.effort.is_none()
                && reviewer.samples.is_none()
            {
                reviewer.effort = Some(effort);
            }
        }
    }

    /// Hold every reviewer to one model request per review, for a review
    /// with a hard token budget: one sample, and the whole change in one
    /// request instead of one per file. Configured `samples`, `sample_quorum`
    /// and `strategy` are replaced, including those of reviewers with
    /// `min_effort`, which a later effort override leaves alone.
    pub fn limit_to_one_request_per_reviewer(&mut self) {
        for reviewer in self.reviewers.values_mut() {
            reviewer.samples = Some(1);
            reviewer.sample_quorum = None;
            reviewer.strategy = ReviewStrategy::WholeChange;
        }
    }

    /// Merge a pack's policy into the repository policy, and remember it for
    /// any policy profile selected later.
    pub fn add_pack_policy(&mut self, pack: &PolicyConfig) {
        self.policy = packs::strictest(&self.policy, pack);
        if let Some(unprofiled) = &mut self.unprofiled {
            *unprofiled = packs::strictest(unprofiled, pack);
        }
        self.pack_policies.push(pack.clone());
    }

    /// Count the policies of a pack the base pins besides those of whatever
    /// the change pins in its place (ADR 0088).
    pub fn hold_pack(&mut self, pack: &packs::PolicyPack) {
        if let Some(policy) = &pack.policy {
            self.add_pack_policy(policy);
        }
        self.hold_pack_profiles(pack);
    }

    /// As [`Self::hold_pack`], for a pack whose policy is already counted. A
    /// profile the base defines itself is the base's definition alone.
    pub fn hold_pack_profiles(&mut self, pack: &packs::PolicyPack) {
        for (id, profile) in &pack.policy_profiles {
            if self.trust.base_profiles.contains(id) {
                continue;
            }
            let held = match self.policy_profiles.get(id) {
                Some(own) => packs::strictest(own, profile),
                None => profile.clone(),
            };
            self.policy_profiles.insert(id.clone(), held);
        }
    }

    pub fn select_policy_profile(&mut self, profile: Option<&str>) -> Result<(), String> {
        self.active_policy_profile = None;
        // With a mode the next profile is added to the mode, not to the last.
        if let Some(unprofiled) = self.unprofiled.take() {
            self.policy = unprofiled;
        }
        if let Some(profile_id) = profile {
            let selected = self
                .policy_profiles
                .get(profile_id)
                .cloned()
                .ok_or_else(|| format!("unknown policy profile {profile_id}"))?;
            // With a mode a profile is added on top and only makes it
            // stricter; without one it takes the policy's place.
            let selected = match self.mode {
                Some(_) => {
                    self.unprofiled = Some(self.policy.clone());
                    packs::strictest(&self.policy, &selected)
                }
                None => selected,
            };
            self.policy = self
                .pack_policies
                .iter()
                .fold(selected, |policy, pack| packs::strictest(&policy, pack));
            self.active_policy_profile = Some(profile_id.to_string());
        }
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        Self::load_with_provider_defaults(path, None)
    }

    pub fn load_with_provider_defaults(
        path: &Path,
        user_config_path: Option<&Path>,
    ) -> Result<Self, String> {
        Self::load_with_provider_defaults_and_offline(path, user_config_path, false)
    }

    /// Load repository and user provider configuration while allowing the caller
    /// to force offline mode. The override only strengthens the repository setting.
    pub fn load_with_provider_defaults_and_offline(
        path: &Path,
        user_config_path: Option<&Path>,
        force_offline: bool,
    ) -> Result<Self, String> {
        let root = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        Self::load_for_repository(path, root, user_config_path, force_offline)
    }

    /// Replace every guarded setting with `trusted`'s and return the paths
    /// this configuration set differently: providers, verification
    /// profiles, MCP servers, the hosts and token variables of hosting,
    /// work items and documentation, snapshot exploration, the two wording
    /// limits, and each
    /// reviewer's web search and MCP servers.
    fn take_guarded_from(&mut self, trusted: &Self) -> Vec<String> {
        let mut untrusted = Vec::new();
        let mut differ = |prefix: &str, ours: serde_json::Value, theirs: serde_json::Value| {
            differing_paths(prefix, &ours, &theirs, &mut untrusted);
        };
        differ(
            "providers",
            json_of(&self.providers),
            json_of(&trusted.providers),
        );
        self.providers = trusted.providers.clone();
        differ(
            "verification",
            json_of(&self.verification),
            json_of(&trusted.verification),
        );
        self.verification = trusted.verification.clone();
        differ(
            "ci_may_lower_mode",
            json_of(&self.ci_may_lower_mode),
            json_of(&trusted.ci_may_lower_mode),
        );
        self.ci_may_lower_mode = trusted.ci_may_lower_mode;
        differ(
            "mcp_servers",
            json_of(&self.mcp_servers),
            json_of(&trusted.mcp_servers),
        );
        self.mcp_servers = trusted.mcp_servers.clone();
        differ(
            "work_items",
            json_of(&self.work_items),
            json_of(&trusted.work_items),
        );
        self.work_items = trusted.work_items.clone();
        differ(
            "documentation",
            json_of(&self.documentation),
            json_of(&trusted.documentation),
        );
        self.documentation = trusted.documentation.clone();
        differ(
            "review.exploration",
            json_of(&self.review.exploration),
            json_of(&trusted.review.exploration),
        );
        self.review.exploration = trusted.review.exploration.clone();
        // What these hide is not for the change under review to say (#237).
        let wording = |config: &Self| {
            serde_json::json!({
                "sample_same_wording": config.review.sample_same_wording,
                "decision_same_wording": config.review.decision_same_wording,
            })
        };
        differ("review", wording(self), wording(trusted));
        self.review.sample_same_wording = trusted.review.sample_same_wording;
        self.review.decision_same_wording = trusted.review.decision_same_wording;
        let hosting = |config: &Self| {
            serde_json::json!({
                "host": config.hosting.host,
                "api_base": config.hosting.api_base,
                "token_env": config.hosting.token_env,
                "webhook_secret_env": config.hosting.webhook_secret_env,
            })
        };
        differ("hosting", hosting(self), hosting(trusted));
        self.hosting.host = trusted.hosting.host.clone();
        self.hosting.api_base = trusted.hosting.api_base.clone();
        self.hosting.token_env = trusted.hosting.token_env.clone();
        self.hosting.webhook_secret_env = trusted.hosting.webhook_secret_env.clone();
        for (id, reviewer) in self.reviewers.iter_mut() {
            let (web_search, mcp_servers) = trusted
                .reviewers
                .get(id)
                .map(|trusted| (trusted.web_search, trusted.mcp_servers.clone()))
                .unwrap_or_default();
            differ(
                &format!("reviewers.{id}"),
                serde_json::json!({"web_search": reviewer.web_search, "mcp_servers": reviewer.mcp_servers}),
                serde_json::json!({"web_search": web_search, "mcp_servers": mcp_servers}),
            );
            reviewer.web_search = web_search;
            reviewer.mcp_servers = mcp_servers;
        }
        untrusted
    }

    /// Load `path` as the configuration of the repository at `root`; pinned
    /// packs resolve against `root`, which matters when validating a candidate
    /// configuration written to a temporary file.
    pub fn load_for_repository(
        path: &Path,
        root: &Path,
        user_config_path: Option<&Path>,
        force_offline: bool,
    ) -> Result<Self, String> {
        Self::load_with_trust(path, root, user_config_path, force_offline, None)
    }

    /// As [`Self::load_for_repository`], with the settings that start
    /// programs, name hosts, pass variables or give a session tools taken
    /// from `trusted` instead of from `path` (alpha.8). `None` trusts `path`.
    pub fn load_with_trust(
        path: &Path,
        root: &Path,
        user_config_path: Option<&Path>,
        force_offline: bool,
        trusted: Option<TrustedSource<'_>>,
    ) -> Result<Self, String> {
        Self::load_for_run(path, root, user_config_path, force_offline, trusted, None)
    }

    /// As [`Self::load_with_trust`], for a run with a `--mode` of its own,
    /// which takes the place of the repository's.
    pub fn load_for_run(
        path: &Path,
        root: &Path,
        user_config_path: Option<&Path>,
        force_offline: bool,
        trusted: Option<TrustedSource<'_>>,
        run: Option<Mode>,
    ) -> Result<Self, String> {
        let raw = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut config: Self =
            serde_yaml::from_str(&raw).map_err(|e| format!("{}: {e}", path.display()))?;
        config.apply_mode(&raw, run)?;
        let guarded = trusted.is_some();
        if let Some(trusted) = trusted {
            let mut trusted_config: Self =
                serde_yaml::from_str(trusted.yaml.unwrap_or("version: 1\n"))
                    .map_err(|error| format!("{} .vee.yaml: {error}", trusted.source))?;
            trusted_config.apply_mode(trusted.yaml.unwrap_or("version: 1\n"), run)?;
            let untrusted = config.take_guarded_from(&trusted_config);
            // Without a configuration there is nothing to hold the gate to.
            let mut gate = Vec::new();
            let mut reviewer_files = std::collections::BTreeMap::new();
            let mut base_packs = Vec::new();
            let mut removed_packs = std::collections::BTreeMap::new();
            let mut base_profiles = std::collections::BTreeSet::new();
            let mut mode_only_in_change = false;
            if trusted.yaml.is_some() {
                base_packs = trusted_config.packs.clone();
                base_profiles = trusted_config.policy_profiles.keys().cloned().collect();
                removed_packs = base_packs
                    .iter()
                    .filter(|base| !config.packs.iter().any(|own| own.path == base.path))
                    .map(|base| {
                        let held = trusted
                            .packs
                            .iter()
                            .find(|held| held.reference.path == base.path);
                        (base.path.clone(), held.cloned())
                    })
                    .collect();
                mode_only_in_change = trusted_config.mode.is_none() && config.mode.is_some();
                gate = config.hold_gate_to(&trusted_config);
                reviewer_files = trusted_config
                    .reviewers
                    .iter()
                    .map(|(id, reviewer)| (id.clone(), reviewer.instructions_file.clone()))
                    .collect();
            }
            config.trust = ConfigTrust {
                gate,
                reviewer_files,
                instructions: Default::default(),
                protected_policy: None,
                unreadable: Vec::new(),
                base_packs,
                removed_packs,
                base_profiles,
                mode_only_in_change,
                lowered_from: None,
                lowest_mode: None,
                source: trusted.source.to_owned(),
                missing: trusted.missing.map(str::to_owned),
                untrusted,
            };
        }
        let mut user_effort = None;
        let mut user_provider_ids = std::collections::BTreeSet::new();
        if let Some(user_path) = user_config_path {
            let user_raw = std::fs::read_to_string(user_path)
                .map_err(|error| format!("{}: {error}", user_path.display()))?;
            let user: UserProviderConfig = serde_yaml::from_str(&user_raw)
                .map_err(|error| format!("{}: {error}", user_path.display()))?;
            if user.version != 1 {
                return Err(format!(
                    "{}: unsupported user config version {}",
                    user_path.display(),
                    user.version
                ));
            }
            // The operator's own provider wins over a repository provider of
            // the same ID (alpha.8).
            for (id, provider) in user.providers {
                user_provider_ids.insert(id.clone());
                config.providers.insert(id, provider);
            }
            user_effort = user.review.effort;
        }
        if guarded {
            // A relative path in the repository's configuration names a file
            // in the reviewed checkout, which the branch may have changed: a
            // provider or MCP server started that way is not used. The
            // operator's own configuration may still use one.
            let relative = |program: &str| {
                let path = Path::new(program);
                path.components().count() > 1 && !path.is_absolute()
            };
            for (id, provider) in config.providers.clone() {
                if !user_provider_ids.contains(&id) && relative(&provider.executable) {
                    config.providers.remove(&id);
                    config
                        .trust
                        .untrusted
                        .push(format!("providers.{id}.executable"));
                }
            }
            for (name, server) in config.mcp_servers.clone() {
                if relative(&server.command) {
                    config.mcp_servers.remove(&name);
                    config
                        .trust
                        .untrusted
                        .push(format!("mcp_servers.{name}.command"));
                    for reviewer in config.reviewers.values_mut() {
                        reviewer.mcp_servers.retain(|listed| listed != &name);
                    }
                }
            }
            // A reviewer whose provider neither the trusted source nor the
            // operator defines cannot run: say which settings were not
            // trusted, rather than only "unknown provider".
            config.trust.untrusted.sort();
            config.trust.untrusted.dedup();
            let unknown: Vec<String> = config
                .reviewers
                .iter()
                .filter(|(_, reviewer)| !config.providers.contains_key(&reviewer.provider))
                .map(|(id, reviewer)| format!("reviewers.{id}.provider ({})", reviewer.provider))
                .collect();
            if !unknown.is_empty() {
                let source = if config.trust.source.is_empty() {
                    "the trusted source".to_owned()
                } else {
                    config.trust.source.clone()
                };
                let mut reasons = config.trust.untrusted.clone();
                if let Some(missing) = &config.trust.missing {
                    reasons.insert(0, missing.clone());
                }
                return Err(format!(
                    "{} names a provider that neither {source} nor your own configuration defines; not trusted here: {}",
                    unknown.join(", "),
                    if reasons.is_empty() { "-".to_owned() } else { reasons.join("; ") }
                ));
            }
        }
        if config.version != 1 {
            return Err(format!("unsupported config version {}", config.version));
        }
        packs::apply_packs(&mut config, root)?;
        match user_effort.map(EffortSetting::fixed) {
            Some(Some(effort)) => config.apply_machine_effort(effort),
            Some(None) => config.machine_effort_auto = true,
            None => {}
        }
        config.offline |= force_offline;
        if !(1..=32).contains(&config.review.max_concurrency) {
            return Err("review.max_concurrency must be in 1..=32".into());
        }
        if !(1..=2048).contains(&config.review.max_context_files) {
            return Err("review.max_context_files must be in 1..=2048".into());
        }
        if !(1..=4 * 1024 * 1024).contains(&config.review.max_context_file_bytes) {
            return Err("review.max_context_file_bytes must be in 1..=4194304".into());
        }
        if config.review.max_standards_bytes > 1024 * 1024 {
            return Err("review.max_standards_bytes must be at most 1048576".into());
        }
        if config.review.standards.len() > 64
            || config.review.standards.iter().any(|source| {
                source.path.trim().is_empty()
                    || source.path.len() > 512
                    || source.path.starts_with('/')
                    || source.path.split(['/', '\\']).any(|part| part == "..")
                    || source.paths.len() > 64
                    || source
                        .paths
                        .iter()
                        .any(|glob| glob.trim().is_empty() || glob.len() > 512)
            })
        {
            return Err("review.standards entries need a relative path inside the repository and at most 64 path globs".into());
        }
        if !(1..=16 * 1024 * 1024).contains(&config.review.max_context_bytes) {
            return Err("review.max_context_bytes must be in 1..=16777216".into());
        }
        if config.review.max_reference_bytes() > 16 * 1024 * 1024 {
            return Err("review.context.max_reference_bytes must be in 0..=16777216".into());
        }
        if !(1..=200).contains(&config.review.exploration.max_tool_calls) {
            return Err("review.exploration.max_tool_calls must be in 1..=200".into());
        }
        if !(1024..=4 * 1024 * 1024).contains(&config.review.exploration.max_read_bytes) {
            return Err("review.exploration.max_read_bytes must be in 1024..=4194304".into());
        }
        if config
            .review
            .exploration
            .deny
            .iter()
            .any(|pattern| pattern.trim().is_empty())
        {
            return Err("review.exploration.deny entries must not be empty".into());
        }
        for (id, provider) in &config.providers {
            if let Some(context_window) = provider.context_window_tokens {
                if !(1024..=131_072).contains(&context_window) {
                    return Err(format!(
                        "provider {id} context_window_tokens must be in 1024..=131072"
                    ));
                }
                if provider.kind != ProviderKind::OllamaNative {
                    return Err(format!(
                        "provider {id} context_window_tokens is only valid for ollama_native"
                    ));
                }
            }
            if provider
                .max_input_tokens
                .is_some_and(|tokens| !(1024..=131_072).contains(&tokens))
            {
                return Err(format!(
                    "providers.{id}.max_input_tokens must be in 1024..=131072"
                ));
            }
            if provider
                .max_output_tokens
                .is_some_and(|tokens| !(1..=131_072).contains(&tokens))
            {
                return Err(format!(
                    "providers.{id}.max_output_tokens must be in 1..=131072"
                ));
            }
            if provider.max_output_tokens.is_some()
                && !matches!(
                    provider.kind,
                    ProviderKind::OllamaNative | ProviderKind::Bedrock
                )
            {
                return Err(format!(
                    "provider {id} max_output_tokens is only valid for ollama_native and bedrock"
                ));
            }
            if provider.reasoning_effort.is_some()
                && !matches!(
                    provider.kind,
                    ProviderKind::ClaudeCli
                        | ProviderKind::CodexCli
                        | ProviderKind::OpenAiCompatible
                        | ProviderKind::OllamaNative
                )
            {
                return Err(format!(
                    "provider {id} reasoning_effort is only valid for claude_cli, codex_cli, openai_compatible and ollama_native"
                ));
            }
        }
        if !(1024..=131_072).contains(&config.test_generation.max_context_tokens) {
            return Err("test_generation.max_context_tokens must be in 1024..=131072".into());
        }
        if let Some(provider) = config.hosting.provider.as_deref() {
            if !matches!(
                provider,
                "github"
                    | "gitlab"
                    | "bitbucket"
                    | "bitbucket-data-center"
                    | "gitea"
                    | "azure-devops"
                    | "gerrit"
            ) {
                return Err(format!("unsupported hosting provider {provider}"));
            }
        }
        if let Some(host) = config.hosting.host.as_deref() {
            if host.is_empty()
                || !host.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b':' | b'[' | b']')
                })
            {
                return Err("hosting.host must be a hostname or IP address".into());
            }
        }
        for (field, value) in [
            ("hosting.token_env", config.hosting.token_env.as_deref()),
            (
                "hosting.webhook_secret_env",
                config.hosting.webhook_secret_env.as_deref(),
            ),
        ] {
            if let Some(value) = value {
                let mut bytes = value.bytes();
                let valid_first = bytes
                    .next()
                    .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_');
                if !valid_first || !bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_') {
                    return Err(format!("{field} must be an environment variable name"));
                }
                // The repository configuration is shared and may come from any
                // branch, so it may only name hosting credentials. Any other
                // variable is passed with --token-env or --webhook-secret-env.
                if !is_hosting_credential_name(value) {
                    return Err(format!(
                        "{field} must name a hosting credential ({} or a VEE_ variable); pass another variable with the command-line flag",
                        HOSTING_CREDENTIAL_NAMES.join(", ")
                    ));
                }
            }
        }
        if let Some(tracker) = &config.work_items {
            validate_work_items(tracker)?;
        }
        if let Some(documentation) = &config.documentation {
            validate_documentation(documentation)?;
        }
        if let Some(mining) = &config.rule_mining {
            if mining.instructions.chars().count() > MAX_RULE_MINING_INSTRUCTIONS_CHARS {
                return Err(format!(
                    "rule_mining.instructions must be at most {MAX_RULE_MINING_INSTRUCTIONS_CHARS} characters"
                ));
            }
            if let Some(reviewer) = &mining.reviewer {
                if !config.reviewers.contains_key(reviewer) {
                    return Err(format!(
                        "rule_mining.reviewer `{reviewer}` is not a configured reviewer"
                    ));
                }
            }
        }
        validate_approval_conditions(&config.approval)?;
        validate_approval_seats(&config.approval.seats)?;
        validate_mcp_servers(&config)?;
        if config.approval.require_self_review && !config.self_review {
            return Err(
                "approval.require_self_review needs self_review: true, so the author has a box to tick"
                    .into(),
            );
        }
        if let Some(reviewer) = &config.approval.condition_reviewer {
            if !config.reviewers.contains_key(reviewer) {
                return Err(format!(
                    "approval.condition_reviewer `{reviewer}` is not a configured reviewer"
                ));
            }
        }
        if let Some(api_base) = config.hosting.api_base.as_deref() {
            let url = url::Url::parse(api_base)
                .map_err(|_| "hosting.api_base must be an absolute HTTP(S) URL".to_string())?;
            if !matches!(url.scheme(), "http" | "https")
                || url.host().is_none()
                || !url.username().is_empty()
                || url.password().is_some()
                || url.query().is_some()
                || url.fragment().is_some()
            {
                return Err(
                    "hosting.api_base must not contain credentials, a query, or a fragment".into(),
                );
            }
            let loopback = match url.host() {
                Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
                Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
                Some(url::Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
                None => false,
            };
            if url.scheme() != "https" && !loopback {
                return Err("hosting.api_base must use HTTPS except for loopback fixtures".into());
            }
        }
        for (field, value) in [
            ("hosting.actor_login", config.hosting.actor_login.as_deref()),
            ("hosting.username", config.hosting.username.as_deref()),
        ] {
            if value.is_some_and(|value| value.len() > 256 || value.chars().any(char::is_control)) {
                return Err(format!("{field} is invalid or too long"));
            }
        }
        if config.policy.minimum_confidence > 100 {
            return Err("minimum_confidence must be 0..=100".into());
        }
        if config
            .hosting
            .min_thread_confidence
            .is_some_and(|confidence| confidence > 100)
        {
            return Err("hosting.min_thread_confidence must be 0..=100".into());
        }
        if config
            .hosting
            .narrow_claim_after_rounds
            .is_some_and(|rounds| !narrow_claim_rounds_are_valid(rounds))
        {
            return Err("hosting.narrow_claim_after_rounds must be 0 or 2..=50".into());
        }
        if config.policy.on_incomplete != "block" && config.policy.on_incomplete != "allow" {
            return Err("policy.on_incomplete must be 'block' or 'allow'".into());
        }
        if config.policy.on_unreviewed != "block" && config.policy.on_unreviewed != "allow" {
            return Err("policy.on_unreviewed must be 'block' or 'allow'".into());
        }
        if !matches!(config.approval.max_risk(), "low" | "elevated") {
            return Err("approval.max_risk must be 'low' or 'elevated'".into());
        }
        if !matches!(
            config.approval.mode.as_deref(),
            None | Some("observe" | "enforce")
        ) {
            return Err("approval.mode must be 'observe' or 'enforce'".into());
        }
        if config
            .approval
            .max_per_day
            .is_some_and(|limit| !(1..=1000).contains(&limit))
        {
            return Err("approval.max_per_day must be 1 to 1000".into());
        }
        if config.review_signers.len() > MAX_REVIEW_SIGNERS {
            return Err(format!(
                "review_signers allows at most {MAX_REVIEW_SIGNERS} keys"
            ));
        }
        let mut signer_ids = std::collections::BTreeSet::new();
        for signer in &config.review_signers {
            let valid_id = (1..=64).contains(&signer.id.len())
                && signer
                    .id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_.@".contains(&byte));
            if !valid_id {
                return Err(format!(
                    "review_signers id `{}` must be 1 to 64 letters, digits, `-`, `_`, `.` or `@`",
                    signer.id
                ));
            }
            if !signer_ids.insert(signer.id.as_str()) {
                return Err(format!("review_signers id `{}` appears twice", signer.id));
            }
            if signer.key_bytes().is_none() {
                return Err(format!(
                    "review_signers `{}` needs a base64-encoded 32-byte Ed25519 public key",
                    signer.id
                ));
            }
        }
        if config
            .steward
            .max_fixes
            .is_some_and(|limit| !(1..=MAX_STEWARD_FIXES).contains(&limit))
        {
            return Err(format!(
                "steward.max_fixes must be 1 to {MAX_STEWARD_FIXES}"
            ));
        }
        for (field, patterns) in [
            ("approval.never_paths", &config.approval.never_paths),
            ("approval.never_authors", &config.approval.never_authors),
            ("approval.never_owners", &config.approval.never_owners),
        ] {
            if patterns.len() > 256
                || patterns.iter().any(|pattern| {
                    pattern.trim().is_empty()
                        || pattern.len() > 512
                        || pattern.chars().any(char::is_control)
                })
            {
                return Err(format!(
                    "{field} has an empty, invalid, or too long pattern"
                ));
            }
        }
        for severity in &config.policy.block_severities {
            if !matches!(
                severity.as_str(),
                "critical" | "high" | "medium" | "low" | "info"
            ) {
                return Err(format!("unknown blocking severity {severity}"));
            }
        }
        validate_severity_floors("policy", &config.policy.severity_floors)?;
        for (id, provider) in &config.providers {
            for (model, pricing) in &provider.pricing {
                if model.trim().is_empty()
                    || !pricing.input_usd_per_million.is_finite()
                    || !pricing.output_usd_per_million.is_finite()
                    || pricing.input_usd_per_million < 0.0
                    || pricing.output_usd_per_million < 0.0
                {
                    return Err(format!(
                        "provider {id} pricing for model {model:?} must use a non-empty model name and finite non-negative USD per million token rates"
                    ));
                }
            }
            if provider.kind == ProviderKind::Bedrock {
                validate_bedrock_provider(id, provider)?;
                if config.offline {
                    return Err(format!("offline mode rejects network provider {id}; configure a local provider explicitly"));
                }
                continue;
            }
            if provider.kind == ProviderKind::OpenAiCompatible
                || provider.kind == ProviderKind::OllamaNative
            {
                let provider_label = if provider.kind == ProviderKind::OllamaNative {
                    "ollama_native"
                } else {
                    "openai_compatible"
                };
                let endpoint = provider.endpoint.as_deref().ok_or_else(|| {
                    format!("provider {id} {provider_label} requires an endpoint")
                })?;
                let url = url::Url::parse(endpoint)
                    .map_err(|_| format!("provider {id} endpoint must use http or https"))?;
                if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
                    return Err(format!("provider {id} endpoint must use http or https"));
                }
                if !url.username().is_empty() || url.password().is_some() {
                    return Err(format!(
                        "provider {id} endpoint must not contain credentials"
                    ));
                }
                if url.query().is_some() || url.fragment().is_some() {
                    return Err(format!(
                        "provider {id} endpoint must not contain a query or fragment"
                    ));
                }
                if provider.egress == ProviderEgress::Local {
                    let loopback = match url.host() {
                        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
                        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
                        Some(url::Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
                        None => false,
                    };
                    if !loopback {
                        return Err(format!(
                            "provider {id} local egress requires a loopback endpoint"
                        ));
                    }
                }
                if provider.kind == ProviderKind::OllamaNative && url.scheme() != "http" {
                    return Err(format!(
                        "provider {id} ollama_native requires an http loopback endpoint"
                    ));
                }
                if provider.kind == ProviderKind::OllamaNative
                    && provider.egress != ProviderEgress::Local
                {
                    return Err(format!("provider {id} ollama_native requires local egress"));
                }
                if !provider.executable.is_empty()
                    || !provider.args.is_empty()
                    || !provider.version_args.is_empty()
                {
                    return Err(format!(
                        "provider {id} {provider_label} does not accept executable arguments"
                    ));
                }
                if provider
                    .model
                    .as_deref()
                    .unwrap_or_default()
                    .trim()
                    .is_empty()
                {
                    return Err(format!("provider {id} {provider_label} requires a model"));
                }
                if provider.kind == ProviderKind::OllamaNative
                    && provider.context_window_tokens.is_none()
                {
                    return Err(format!(
                        "provider {id} ollama_native requires context_window_tokens"
                    ));
                }
                if provider.kind == ProviderKind::OllamaNative {
                    let context_window = provider.context_window_tokens.unwrap_or_default();
                    let input_budget = provider.max_input_tokens.unwrap_or_default();
                    let output_budget = provider.max_output_tokens.unwrap_or(2048);
                    if input_budget < 1024
                        || output_budget == 0
                        || input_budget.saturating_add(output_budget) > context_window
                    {
                        return Err(format!(
                            "provider {id} ollama_native requires max_input_tokens and max_output_tokens (default 2048) to fit within context_window_tokens"
                        ));
                    }
                }
                if provider.kind == ProviderKind::OllamaNative && !provider.env_allowlist.is_empty()
                {
                    return Err(format!(
                        "provider {id} ollama_native does not accept environment variables"
                    ));
                }
                validate_api_key_binding(id, &provider.env_allowlist, &url)?;
                if provider.timeout_seconds == 0 {
                    return Err(format!("provider {id} requires a positive timeout"));
                }
                resolve_environment_allowlist(&provider.env_allowlist, |_| None)
                    .map_err(|error| format!("provider {id}: {error}"))?;
                if config.offline && provider.egress != ProviderEgress::Local {
                    return Err(format!("offline mode rejects network provider {id}; configure a local provider explicitly"));
                }
                continue;
            }
            if provider.endpoint.is_some() {
                return Err(format!(
                    "provider {id} endpoint is only valid for HTTP provider adapters"
                ));
            }
            resolve_environment_allowlist(&provider.env_allowlist, |_| None)
                .map_err(|error| format!("provider {id}: {error}"))?;
            // Vee sets PWD to the provider's own working directory; an
            // allowlisted value would enter the digests but never reach it.
            if provider.env_allowlist.iter().any(|name| name == "PWD") {
                return Err(format!(
                    "provider {id}: remove PWD from env_allowlist; Vee sets it to the provider's working directory"
                ));
            }
            if provider.kind == ProviderKind::Cli && provider.model.is_some() {
                return Err(format!(
                    "provider {id} can only set model with a provider-specific adapter"
                ));
            }
            if (provider.kind == ProviderKind::CodexCli
                || provider.kind == ProviderKind::ClaudeCli
                || provider.kind == ProviderKind::GeminiCli
                || provider.kind == ProviderKind::AntigravityCli)
                && !provider.args.is_empty()
            {
                return Err(format!(
                    "provider {id} provider-specific arguments are controlled by the adapter"
                ));
            }
            if (provider.kind == ProviderKind::CodexCli
                || provider.kind == ProviderKind::ClaudeCli
                || provider.kind == ProviderKind::AntigravityCli)
                && !provider.version_args.is_empty()
            {
                return Err(format!(
                    "provider {id} provider-specific version arguments are fixed by the adapter"
                ));
            }
            if provider.kind == ProviderKind::CodexCli && provider.egress == ProviderEgress::Local {
                return Err(format!(
                    "provider {id} codex_cli cannot be declared local; use a local inference adapter"
                ));
            }
            if provider.kind == ProviderKind::GeminiCli && !provider.args.is_empty() {
                return Err(format!(
                    "provider {id} Gemini CLI arguments are controlled by the adapter"
                ));
            }
            if provider.kind == ProviderKind::AntigravityCli
                && provider.egress == ProviderEgress::Local
            {
                return Err(format!(
                    "provider {id} antigravity_cli cannot be declared local; use a local inference adapter"
                ));
            }
            if provider.kind == ProviderKind::GeminiCli && provider.egress == ProviderEgress::Local
            {
                return Err(format!(
                    "provider {id} gemini_cli cannot be declared local; use a local inference adapter"
                ));
            }
            if provider.kind == ProviderKind::ClaudeCli && !provider.version_args.is_empty() {
                return Err(format!(
                    "provider {id} Claude CLI version probing is controlled by the adapter"
                ));
            }
            if provider.kind == ProviderKind::ClaudeCli && provider.egress == ProviderEgress::Local
            {
                return Err(format!(
                    "provider {id} claude_cli cannot be declared local; use a local inference adapter"
                ));
            }
            if config.offline && provider.egress != ProviderEgress::Local {
                return Err(format!(
                    "offline mode rejects network provider {id}; configure a local provider explicitly"
                ));
            }
            if provider.executable.trim().is_empty() || provider.timeout_seconds == 0 {
                return Err(format!(
                    "provider {id} requires an executable and positive timeout"
                ));
            }
        }
        for (id, reviewer) in &config.reviewers {
            if !config.providers.contains_key(&reviewer.provider) {
                return Err(format!(
                    "reviewer {id} references unknown provider {}",
                    reviewer.provider
                ));
            }
            if reviewer.instructions_file.trim().is_empty() {
                return Err(format!("reviewer {id} has an empty instructions_file"));
            }
            if reviewer.web_search {
                if !matches!(
                    config.providers[&reviewer.provider].kind,
                    ProviderKind::ClaudeCli | ProviderKind::CodexCli
                ) {
                    return Err(format!(
                        "reviewer {id} web_search needs a claude_cli or codex_cli provider; other providers have no search Vee can turn on"
                    ));
                }
                if config.offline {
                    return Err(format!(
                        "offline mode rejects reviewer {id} with web_search"
                    ));
                }
            }
            if reviewer.strategy == ReviewStrategy::Focused
                && config.providers[&reviewer.provider].kind != ProviderKind::OllamaNative
            {
                return Err(format!(
                    "reviewer {id} uses strategy focused, which requires an ollama_native provider"
                ));
            }
            if reviewer
                .samples
                .is_some_and(|samples| !(1..=sampling::MAX_REVIEWER_SAMPLES).contains(&samples))
            {
                return Err(format!(
                    "reviewer {id} samples must be 1..={}",
                    sampling::MAX_REVIEWER_SAMPLES
                ));
            }
            if reviewer.effort.is_some() && reviewer.samples.is_some() {
                return Err(format!("reviewer {id} sets both effort and samples"));
            }
            if let Some(quorum) = reviewer.sample_quorum {
                if reviewer.sample_count() <= 1 {
                    return Err(format!("reviewer {id} sets sample_quorum without samples"));
                }
                if !(1..=reviewer.sample_count()).contains(&quorum) {
                    return Err(format!(
                        "reviewer {id} sample_quorum must be 1..={}",
                        reviewer.sample_count()
                    ));
                }
            }
            if reviewer.context_files.len() > 128 {
                return Err(format!("reviewer {id} has more than 128 context_files"));
            }
            let mut context_files = std::collections::BTreeSet::new();
            for path in &reviewer.context_files {
                let relative = std::path::Path::new(path);
                if path.trim().is_empty()
                    || relative.is_absolute()
                    || relative.components().any(|component| {
                        matches!(
                            component,
                            std::path::Component::ParentDir
                                | std::path::Component::RootDir
                                | std::path::Component::Prefix(_)
                        )
                    })
                {
                    return Err(format!(
                        "reviewer {id} has unsafe context file path {path:?}"
                    ));
                }
                if !context_files.insert(path) {
                    return Err(format!("reviewer {id} has duplicate context file {path:?}"));
                }
            }
            if reviewer
                .policy
                .minimum_confidence
                .is_some_and(|value| value > 100)
            {
                return Err(format!("reviewer {id} minimum_confidence must be 0..=100"));
            }
            for severity in &reviewer.policy.block_severities {
                if !matches!(
                    severity.as_str(),
                    "critical" | "high" | "medium" | "low" | "info"
                ) {
                    return Err(format!(
                        "reviewer {id} has unknown blocking severity {severity}"
                    ));
                }
            }
        }
        for reviewer_id in &config.policy.required_reviewers {
            if !config.reviewers.contains_key(reviewer_id) {
                return Err(format!("policy requires unknown reviewer {reviewer_id}"));
            }
        }
        for (id, profile) in &config.verification {
            if config.offline && profile.egress != ProviderEgress::Local {
                return Err(format!(
                    "offline mode rejects network verification profile {id}; declare a trusted local profile explicitly"
                ));
            }
            resolve_environment_allowlist(&profile.env_allowlist, |_| None)
                .map_err(|error| format!("verification profile {id}: {error}"))?;
            if profile.executable.trim().is_empty() {
                return Err(format!("verification profile {id} has an empty executable"));
            }
            if profile.timeout_seconds == 0 {
                return Err(format!(
                    "verification profile {id} timeout must be positive"
                ));
            }
            if profile.output_limit_bytes == 0 {
                return Err(format!(
                    "verification profile {id} output limit must be positive"
                ));
            }
        }
        for profile_id in &config.policy.required_verifications {
            if !config.verification.contains_key(profile_id) {
                return Err(format!(
                    "policy requires unknown verification profile {profile_id}"
                ));
            }
        }
        for profile_id in &config.policy.acceptance.required_verification_profiles {
            if !config.verification.contains_key(profile_id) {
                return Err(format!(
                    "acceptance policy requires unknown verification profile {profile_id}"
                ));
            }
        }
        for (profile_id, profile) in &config.policy_profiles {
            if profile.minimum_confidence > 100 {
                return Err(format!(
                    "policy profile {profile_id} minimum_confidence must be 0..=100"
                ));
            }
            if profile.on_incomplete != "block" && profile.on_incomplete != "allow" {
                return Err(format!(
                    "policy profile {profile_id} on_incomplete must be 'block' or 'allow'"
                ));
            }
            if profile.on_unreviewed != "block" && profile.on_unreviewed != "allow" {
                return Err(format!(
                    "policy profile {profile_id} on_unreviewed must be 'block' or 'allow'"
                ));
            }
            for severity in &profile.block_severities {
                if !matches!(
                    severity.as_str(),
                    "critical" | "high" | "medium" | "low" | "info"
                ) {
                    return Err(format!(
                        "policy profile {profile_id} has unknown blocking severity {severity}"
                    ));
                }
            }
            validate_severity_floors(
                &format!("policy profile {profile_id}"),
                &profile.severity_floors,
            )?;
            for reviewer in &profile.required_reviewers {
                if !config.reviewers.contains_key(reviewer) {
                    return Err(format!(
                        "policy profile {profile_id} requires unknown reviewer {reviewer}"
                    ));
                }
            }
            for verification in &profile.required_verifications {
                if !config.verification.contains_key(verification) {
                    return Err(format!(
                        "policy profile {profile_id} requires unknown verification profile {verification}"
                    ));
                }
            }
            for verification in &profile.acceptance.required_verification_profiles {
                if !config.verification.contains_key(verification) {
                    return Err(format!(
                        "policy profile {profile_id} acceptance policy requires unknown verification profile {verification}"
                    ));
                }
            }
        }
        Ok(config)
    }
}

pub struct ReviewWrite<'a> {
    pub id: &'a str,
    pub snapshot_id: &'a str,
    pub config_digest: &'a str,
    pub status: &'a str,
    pub payload: &'a str,
    pub findings: &'a [Finding],
    pub evidence: &'a [Evidence],
    pub snapshot_manifest: &'a str,
    pub decision: &'a GateDecision,
}
pub fn snapshot_is_current(reviewed: &str, current: &str) -> bool {
    reviewed == current
}

#[derive(Clone, Debug)]
pub struct ProviderResult {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub exit_code: Option<i32>,
    pub usage: Option<ProviderUsage>,
    /// The tools the review session had, as the adapter could tell.
    pub session_tools: Option<SessionTools>,
}

/// How far Vee could check a review session's tools.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SessionCheck {
    /// The session reported the tools it started with, and every call was
    /// compared with the allowed set.
    StartAndCalls,
    /// The starting set is not reported; every call was compared.
    CallsOnly,
    /// Vee cannot see what the session offers or calls: a generic `cli`
    /// provider, or an Antigravity provider the user's configuration
    /// allows by name.
    NotChecked,
}

/// What a review session's own report said it started with.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct ObservedSession {
    pub tools: Vec<String>,
    pub mcp_servers: Vec<String>,
    /// Loaded from the account the CLI is signed in to: reported, not
    /// refused (no per-session switch keeps them out yet).
    pub plugins: Vec<String>,
    pub skills: Vec<String>,
    pub agents: Vec<String>,
}

/// The tools of one review session: the set Vee's configuration allows,
/// the arguments that enforce it, and what was seen.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct SessionTools {
    /// Tools the configuration allows, besides Vee's own answer channel.
    pub allowed: Vec<String>,
    pub enforced_by: Vec<String>,
    pub checked: SessionCheck,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed: Option<ObservedSession>,
    /// The tools the session called, in order, each once.
    pub calls: Vec<String>,
    /// What Vee saw but could not check, such as an event type it does not
    /// know.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct ProviderUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    /// Of `input_tokens`, how many the provider served from its prompt cache;
    /// absent when it does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_input_tokens: Option<u64>,
    /// Tools the provider called while answering, such as shell commands or
    /// searches; absent when it does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<u64>,
}
#[derive(Clone, Debug)]
pub struct ProviderRequest {
    pub kind: ProviderKind,
    pub executable: String,
    pub args: Vec<String>,
    pub model: Option<String>,
    pub working_directory: PathBuf,
    pub stdin: Vec<u8>,
    pub timeout_seconds: u64,
    pub output_limit_bytes: usize,
    pub context_window_tokens: Option<usize>,
    pub max_output_tokens: Option<usize>,
    pub environment: Vec<(String, String)>,
    /// The provider's reasoning-effort setting, when configured.
    pub reasoning_effort: Option<ReasoningEffort>,
    /// Which run of a sampled reviewer this request is; absent for an unsampled reviewer.
    pub sample: Option<ProviderSample>,
    /// The snapshot tool server a CLI reviewer may start (ADR 0017); absent
    /// when exploration is off or the provider cannot use it.
    pub exploration: Option<ExplorationLaunch>,
    /// Let the provider's own web search run (ADR 0054); only the Claude
    /// Code and Codex CLIs accept it.
    pub web_search: bool,
    /// MCP servers the reviewer may call (ADR 0061); Claude Code only.
    pub mcp_servers: Vec<McpLaunch>,
    /// A session Vee cannot check (Antigravity) may run: set only by a
    /// caller that checked the user's configuration. The adapter refuses
    /// such a session without it.
    pub unchecked_session_allowed: bool,
}

/// How a reviewer CLI starts a team's MCP server (ADR 0061). Variable
/// values are in the request's `environment`; the server's configuration
/// refers to them by name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct McpLaunch {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env_names: Vec<String>,
    pub tools: Vec<String>,
}

/// How a reviewer CLI starts Vee's snapshot tool server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExplorationLaunch {
    pub program: String,
    pub args: Vec<String>,
    /// Identifies the tool contract and budgets, without per-run paths, so
    /// the review cache can key on it.
    pub descriptor: String,
}
/// Names of the snapshot tools, as the MCP server registers them.
pub const EXPLORATION_TOOLS: &[&str] = &["list_files", "read_file", "search"];
/// MCP server name reviewers see the snapshot tools under.
pub const EXPLORATION_SERVER_NAME: &str = "vee_snapshot";
/// One run of a reviewer that sends the same request several times.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ProviderSample {
    /// Zero-based run number.
    pub index: u32,
    /// How many runs the reviewer makes.
    pub count: u32,
}
impl ProviderUsage {
    /// Add another run's usage; a total is known only when both sides know it.
    pub fn accumulate(&mut self, other: &ProviderUsage) {
        fn add(left: Option<u64>, right: Option<u64>) -> Option<u64> {
            Some(left?.saturating_add(right?))
        }
        self.input_tokens = add(self.input_tokens, other.input_tokens);
        self.output_tokens = add(self.output_tokens, other.output_tokens);
        self.total_tokens = add(self.total_tokens, other.total_tokens);
        self.cached_input_tokens = add(self.cached_input_tokens, other.cached_input_tokens);
        self.tool_calls = add(self.tool_calls, other.tool_calls);
    }
}

/// Matches a repository-relative path against a glob: `*` and `?` stay within
/// one path segment, `**` crosses segments.
pub fn glob_matches(pattern: &str, path: &str) -> bool {
    fn matches(
        pattern: &[u8],
        path: &[u8],
        pattern_index: usize,
        path_index: usize,
        memo: &mut std::collections::HashMap<(usize, usize), bool>,
    ) -> bool {
        if let Some(result) = memo.get(&(pattern_index, path_index)) {
            return *result;
        }
        let result = if pattern_index == pattern.len() {
            path_index == path.len()
        } else if pattern[pattern_index..].starts_with(b"**/") {
            matches(pattern, path, pattern_index + 3, path_index, memo)
                || path[path_index..]
                    .iter()
                    .enumerate()
                    .filter(|(_, byte)| **byte == b'/')
                    .any(|(offset, _)| {
                        matches(
                            pattern,
                            path,
                            pattern_index + 3,
                            path_index + offset + 1,
                            memo,
                        )
                    })
        } else if pattern[pattern_index..].starts_with(b"**") {
            matches(pattern, path, pattern_index + 2, path_index, memo)
                || (path_index < path.len()
                    && matches(pattern, path, pattern_index, path_index + 1, memo))
        } else if pattern[pattern_index] == b'*' {
            matches(pattern, path, pattern_index + 1, path_index, memo)
                || (path_index < path.len()
                    && path[path_index] != b'/'
                    && matches(pattern, path, pattern_index, path_index + 1, memo))
        } else if pattern[pattern_index] == b'?' {
            path_index < path.len()
                && path[path_index] != b'/'
                && matches(pattern, path, pattern_index + 1, path_index + 1, memo)
        } else {
            path_index < path.len()
                && pattern[pattern_index] == path[path_index]
                && matches(pattern, path, pattern_index + 1, path_index + 1, memo)
        };
        memo.insert((pattern_index, path_index), result);
        result
    }

    let pattern = pattern.replace('\\', "/");
    let path = path.replace('\\', "/");
    matches(
        pattern.as_bytes(),
        path.as_bytes(),
        0,
        0,
        &mut std::collections::HashMap::new(),
    )
}
