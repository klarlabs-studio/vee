//! What Vee writes to a pull request: one check per review, one thread per
//! finding on an added diff line, and resolutions for threads whose findings
//! were resolved since. Shared by `vee hosting publish` and webhook reviews.
//!
//! A ledger of the finding fingerprints Vee has published per pull request
//! makes resolution possible across runs. Publication records a superset first,
//! because a provider can accept a write whose response is lost.

use std::collections::BTreeSet;
use vee_core::ports::{FindingRepository, HostedDeliveryRepository};
use vee_core::severity::Rating;
use vee_core::{Finding, FindingRecord, FindingStatus, GateDecision, GateStatus, Severity};
use vee_hosting::{
    CheckConclusion, CheckRun, CheckStatus, DiffSide, PullRequestFile, PullRequestRef,
    ReviewThread, ThreadResolution, ThreadSuggestion,
};

/// Whether `wanted` is an added line on the new side of a unified diff.
pub fn diff_contains_added_line(patch: Option<&str>, wanted: u32) -> bool {
    let Some(patch) = patch else {
        return false;
    };
    let mut new_line = 0u32;
    let mut in_hunk = false;
    for row in patch.lines() {
        if row.starts_with("@@") {
            let Some(range) = row.split_whitespace().find(|part| part.starts_with('+')) else {
                in_hunk = false;
                continue;
            };
            new_line = range
                .trim_start_matches('+')
                .split(',')
                .next()
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
            in_hunk = new_line > 0;
            continue;
        }
        if !in_hunk {
            continue;
        }
        if row.starts_with('+') {
            if new_line == wanted {
                return true;
            }
            new_line = new_line.saturating_add(1);
        } else if row.starts_with(' ') {
            new_line = new_line.saturating_add(1);
        }
    }
    false
}

/// The text of new-side lines `first..=last` when they all lie in one hunk
/// of a unified diff, added or unchanged. Hosts accept a suggestion only for
/// lines the diff shows, and only within one hunk.
pub fn new_side_lines_in_one_hunk(patch: &str, first: u32, last: u32) -> Option<Vec<String>> {
    let mut lines = Vec::new();
    let mut new_line = 0u32;
    let mut in_hunk = false;
    for row in patch.lines() {
        if row.starts_with("@@") {
            if !lines.is_empty() {
                // The range ran past the end of the hunk it started in.
                return None;
            }
            new_line = row
                .split_whitespace()
                .find(|part| part.starts_with('+'))
                .and_then(|range| {
                    range
                        .trim_start_matches('+')
                        .split(',')
                        .next()?
                        .parse()
                        .ok()
                })
                .unwrap_or(0);
            in_hunk = new_line > 0;
            continue;
        }
        if !in_hunk {
            continue;
        }
        let text = match row.as_bytes().first() {
            Some(b'+') | Some(b' ') => &row[1..],
            _ => continue,
        };
        if (first..=last).contains(&new_line) {
            lines.push(text.to_owned());
            if new_line == last {
                return Some(lines);
            }
        }
        new_line = new_line.saturating_add(1);
    }
    None
}

/// The finding's suggestion as a thread suggestion, when the diff shows every
/// line it replaces in one hunk and it changes them.
fn thread_suggestion(
    finding: &Finding,
    line: u32,
    patch: Option<&str>,
) -> Option<ThreadSuggestion> {
    let suggestion = finding.suggestion.as_ref()?;
    let original = new_side_lines_in_one_hunk(patch?, line, suggestion.end_line)?;
    (original.join("\n") != suggestion.replacement).then(|| ThreadSuggestion {
        end_line: u64::from(suggestion.end_line),
        original,
        replacement: suggestion.replacement.clone(),
    })
}

/// The findings as the gate evaluated them: each at its effective severity, so
/// a finding a severity floor raised is posted (even from `info`) and labelled
/// with the severity that blocked it. A raised finding says so in its text.
pub fn findings_for_publication(findings: &[Finding], gate: &GateDecision) -> Vec<Finding> {
    let findings: Vec<Finding> = findings
        .iter()
        .map(|finding| {
            let mut published = finding.clone();
            if let Some(cited) = finding.unsupported_citation() {
                if !gate.blocking_findings.contains(&finding.id) {
                    published.rationale = format!(
                        "{}\n\n{}",
                        finding.rationale,
                        crate::cited_lines::why_not_blocking(cited)
                    );
                }
            }
            published
        })
        .collect();
    // A lowered severity is said below the finding's text (ADR 0085), where
    // reading a decision back from the thread can tell it from the text.
    let findings: Vec<Finding> = findings
        .into_iter()
        .map(|mut finding| {
            if let Some(note) = finding.rating.as_ref().and_then(Rating::lowered_note) {
                finding.rationale = format!("{}\n\n{note}", finding.rationale);
            }
            finding
        })
        .collect();
    let Some(inputs) = gate.replay_inputs.as_ref() else {
        return findings;
    };
    findings
        .iter()
        .map(|finding| {
            let mut published = finding.clone();
            if let Some(floor) = inputs.policy.raising_floor(finding) {
                published.severity = inputs.policy.effective_severity(finding);
                published.rationale = format!(
                    "Raised from {} by a severity floor ({}).\n\n{}",
                    finding.severity.as_str(),
                    floor.describe(),
                    finding.rationale
                );
            }
            published
        })
        .collect()
}

/// The finding's path and line when it can be a pull request thread at all:
/// informational findings and findings without a location are never posted.
pub fn thread_location(finding: &Finding) -> Option<(&str, u32)> {
    if matches!(finding.severity, Severity::Info) {
        return None;
    }
    Some((finding.path.as_deref()?, finding.line?))
}

/// An open thread for `finding`. `key_prefix` scopes the idempotency key: the
/// review ID for a publish, the delivery digest for a webhook review.
pub fn finding_thread(
    finding: &Finding,
    path: &str,
    line: u32,
    pull_request: &PullRequestRef,
    snapshot_id: &str,
    key_prefix: &str,
) -> ReviewThread {
    ReviewThread {
        suggestion: None,
        pull_request: pull_request.clone(),
        fingerprint: finding.fingerprint.clone(),
        path: path.to_owned(),
        line: u64::from(line),
        side: DiffSide::New,
        body: format!(
            "**{:?} · {}** (confidence: {}%)\n\n{}{}\n\nVee finding `{}` · snapshot `{}`",
            finding.severity,
            finding.category,
            finding.confidence.unwrap_or(0),
            crate::posted_text::neutralize(&finding.rationale),
            sources_line(&finding.sources),
            finding.id,
            snapshot_id
        ),
        resolution: ThreadResolution::Open,
        snapshot_id: snapshot_id.to_owned(),
        idempotency_key: format!("{key_prefix}:{}", finding.fingerprint),
    }
}

/// The pages a finding cites, as autolinks (ADR 0054); empty without any.
fn sources_line(sources: &[String]) -> String {
    if sources.is_empty() {
        return String::new();
    }
    let links: Vec<String> = sources
        .iter()
        // Sources are https URLs; drop any character that could end an autolink.
        .map(|source| format!("<{}>", source.replace(['<', '>', ' '], "")))
        .collect();
    format!("\n\nSources: {}", links.join(", "))
}

/// Add each finding's history line to its thread, before Vee's trailer.
/// Findings with nothing handled before keep their thread as it is.
pub fn add_history_lines(
    threads: &mut [ReviewThread],
    findings: &[Finding],
    history: &std::collections::BTreeMap<String, crate::finding_history::FindingHistory>,
) {
    for thread in threads {
        let line = findings
            .iter()
            .find(|finding| finding.fingerprint == thread.fingerprint)
            .and_then(|finding| history.get(&finding.id))
            .and_then(crate::finding_history::history_line);
        if let (Some(line), Some(at)) = (line, thread.body.rfind("\n\nVee finding `")) {
            thread.body.insert_str(at, &format!("\n\n{line}"));
        }
    }
}

/// Threads for the findings on added lines of the provider's changed files.
pub fn build_hosting_threads(
    findings: &[Finding],
    pull_request: &PullRequestRef,
    changed_files: &[PullRequestFile],
    snapshot_id: &str,
    key_prefix: &str,
) -> Vec<ReviewThread> {
    findings
        .iter()
        .filter_map(|finding| {
            let (path, line) = thread_location(finding)?;
            let file = changed_files.iter().find(|file| {
                file.path == path && diff_contains_added_line(file.patch.as_deref(), line)
            })?;
            let mut thread =
                finding_thread(finding, path, line, pull_request, snapshot_id, key_prefix);
            thread.suggestion = thread_suggestion(finding, line, file.patch.as_deref());
            Some(thread)
        })
        .collect()
}

/// Resolutions for previously published threads whose findings are now
/// resolved locally and absent from the current review.
pub fn build_resolved_hosting_threads(
    records: &[FindingRecord],
    active_fingerprints: &BTreeSet<String>,
    previously_published_fingerprints: &BTreeSet<String>,
    pull_request: &PullRequestRef,
    review_id: &str,
    snapshot_id: &str,
    carried_fixes: &[crate::incremental::CarriedFix],
) -> Vec<ReviewThread> {
    records
        .iter()
        .filter_map(|record| {
            let finding = &record.finding;
            if record.status != FindingStatus::Resolved
                || active_fingerprints.contains(&finding.fingerprint)
                || !previously_published_fingerprints.contains(&finding.fingerprint)
            {
                return None;
            }
            let (path, line) = thread_location(finding)?;
            Some(ReviewThread {
                suggestion: None,
                pull_request: pull_request.clone(),
                fingerprint: finding.fingerprint.clone(),
                path: path.to_owned(),
                line: u64::from(line),
                side: DiffSide::New,
                // A finding a reviewer showed fixed names the line (#194).
                body: match carried_fixes
                    .iter()
                    .find(|fix| fix.fingerprint == finding.fingerprint)
                {
                    Some(fix) => shown_fixed_body(fix, snapshot_id),
                    None => format!(
                        "**Resolved finding**\n\n{}\n\nVee finding `{}` · previously reviewed snapshot `{}`",
                        crate::posted_text::neutralize(
                            record.status_reason.as_deref().unwrap_or("Marked resolved locally")
                        ),
                        finding.id,
                        snapshot_id
                    ),
                },
                resolution: ThreadResolution::Resolved,
                snapshot_id: snapshot_id.to_owned(),
                idempotency_key: format!("{review_id}:{}:resolved", finding.fingerprint),
            })
        })
        .collect()
}

/// The ledger key for one provider's pull request.
pub fn hosting_thread_target_key(
    provider_id: &str,
    pull_request: &PullRequestRef,
) -> Result<String, String> {
    let identity = serde_json::to_string(pull_request).map_err(|error| error.to_string())?;
    Ok(format!("{provider_id}:{identity}"))
}

/// The ledger after a successful publication: open threads are added and
/// resolved ones removed; threads this publication did not mention remain.
pub fn updated_hosted_finding_fingerprints(
    previously_published: &BTreeSet<String>,
    desired_threads: &[ReviewThread],
) -> BTreeSet<String> {
    let mut retained = previously_published.clone();
    for thread in desired_threads {
        match thread.resolution {
            ThreadResolution::Open => {
                retained.insert(thread.fingerprint.clone());
            }
            ThreadResolution::Resolved => {
                retained.remove(&thread.fingerprint);
            }
        }
    }
    retained
}

/// Persist a recoverable superset before publishing. A provider may accept a
/// thread update while its response is lost, so the next run must still know
/// every fingerprint that could exist remotely until publication completes.
pub fn hosting_thread_intent_fingerprints(
    previously_published: &BTreeSet<String>,
    desired_threads: &[ReviewThread],
) -> BTreeSet<String> {
    previously_published
        .iter()
        .cloned()
        .chain(
            desired_threads
                .iter()
                .map(|thread| thread.fingerprint.clone()),
        )
        .collect()
}

/// The completed check that reports `gate` on the pull request. `key` is both
/// the check's external ID and its idempotency key.
pub fn gate_check_run(
    gate: &GateDecision,
    pull_request: &PullRequestRef,
    key: String,
    snapshot_id: &str,
) -> CheckRun {
    let (conclusion, title) = match gate.status {
        GateStatus::Pass => (CheckConclusion::Success, "Vee passed"),
        GateStatus::Block => (CheckConclusion::Failure, "Vee blocked"),
        GateStatus::Incomplete => (CheckConclusion::ActionRequired, "Vee incomplete"),
    };
    let summary = if gate.reasons.is_empty() {
        format!("Gate status: {:?}", gate.status)
    } else {
        gate.reasons
            .iter()
            .map(|reason| format!("- {reason}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    CheckRun {
        pull_request: pull_request.clone(),
        external_id: key.clone(),
        name: "Vee".into(),
        status: CheckStatus::Completed,
        conclusion: Some(conclusion),
        title: title.into(),
        summary,
        snapshot_id: snapshot_id.to_owned(),
        idempotency_key: key,
    }
}

/// The check name of the approval verdict, distinct from the gate's "Vee"
/// check so branch protection can require one without the other.
pub const APPROVAL_CHECK_NAME: &str = "Vee approval";

/// The completed check that reports whether a change may be approved without
/// a human ([ADR 0015](../../../docs/adr/0015-layered-approval-eligibility.md)).
/// Eligible is a success; anything else is neutral, never a failure: a change
/// that needs a person is not a broken change. Every stage is listed, so the
/// reason is visible on the pull request.
pub fn approval_check_run(
    eligibility: &crate::ApprovalEligibility,
    pull_request: &PullRequestRef,
    snapshot_id: &str,
) -> CheckRun {
    let (conclusion, title) = if eligibility.eligible {
        (
            CheckConclusion::Success,
            "Eligible for approval without a human",
        )
    } else {
        (CheckConclusion::Neutral, "Needs a human reviewer")
    };
    let summary = eligibility
        .stages
        .iter()
        .map(|stage| {
            let mark = if stage.passed { "passed" } else { "failed" };
            format!("- {} {mark}: {}", stage.id, stage.detail)
        })
        .collect::<Vec<_>>()
        .join("\n");
    let key = format!("{}:approval", eligibility.review_id);
    CheckRun {
        pull_request: pull_request.clone(),
        external_id: key.clone(),
        name: APPROVAL_CHECK_NAME.into(),
        status: CheckStatus::Completed,
        conclusion: Some(conclusion),
        title: title.into(),
        summary,
        snapshot_id: snapshot_id.to_owned(),
        idempotency_key: key,
    }
}

/// The review a publication reports.
pub struct PublishedReview<'a> {
    pub review_id: &'a str,
    pub snapshot_id: &'a str,
    pub findings: &'a [Finding],
    /// Vee's threads read back from the pull request. When there is no local
    /// ledger, as in CI, these are the record of what Vee published before.
    pub pull_request_threads: &'a [PullRequestThread],
    /// Carried findings a reviewer showed fixed at this head (#194): their
    /// threads close naming the line that proved it.
    pub carried_fixes: &'a [crate::incremental::CarriedFix],
}

/// One of Vee's own threads, as the pull request shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullRequestThread {
    pub fingerprint: String,
    pub path: String,
    /// 0 when a push rewrote the lines the thread was on.
    pub line: u64,
}

/// Vee's threads among a pull request's review comments: comments by
/// `actor_login` that carry a fingerprint marker. A marker Vee could not have
/// written names no finding and is passed over.
pub fn vee_threads_on_pull_request(
    issues: &[vee_hosting::PullRequestReviewIssue],
    actor_login: &str,
) -> Vec<PullRequestThread> {
    const MARKER: &str = "<!-- vee:fingerprint:";
    let mut threads: Vec<PullRequestThread> = issues
        .iter()
        .filter(|issue| {
            !actor_login.is_empty()
                && issue
                    .author
                    .as_deref()
                    .is_some_and(|author| author.eq_ignore_ascii_case(actor_login))
        })
        .filter_map(|issue| {
            let start = issue.body.find(MARKER)? + MARKER.len();
            let end = issue.body[start..].find(" -->")?;
            let fingerprint = issue.body[start..start + end].trim();
            vee_hosting::valid_marker_token(fingerprint).then(|| PullRequestThread {
                fingerprint: fingerprint.to_owned(),
                path: issue.path.clone().unwrap_or_default(),
                line: issue.line.unwrap_or(0),
            })
        })
        .collect();
    threads.sort_by(|a, b| a.fingerprint.cmp(&b.fingerprint));
    threads.dedup_by(|a, b| a.fingerprint == b.fingerprint);
    threads
}

/// Resolutions for Vee's threads on the pull request whose findings this
/// review no longer reports and that are not otherwise being published.
fn resolve_unreported_pull_request_threads(
    review: &PublishedReview<'_>,
    pull_request: &PullRequestRef,
    threads: &[ReviewThread],
) -> Vec<ReviewThread> {
    let reported: BTreeSet<&str> = review
        .findings
        .iter()
        .map(|finding| finding.fingerprint.as_str())
        .chain(threads.iter().map(|thread| thread.fingerprint.as_str()))
        .collect();
    review
        .pull_request_threads
        .iter()
        .filter(|thread| !reported.contains(thread.fingerprint.as_str()))
        .map(|thread| ReviewThread {
            suggestion: None,
            pull_request: pull_request.clone(),
            fingerprint: thread.fingerprint.clone(),
            path: thread.path.clone(),
            line: thread.line,
            side: DiffSide::New,
            body: resolved_body(review, &thread.fingerprint),
            resolution: ThreadResolution::Resolved,
            snapshot_id: review.snapshot_id.to_owned(),
            idempotency_key: format!("{}:{}:resolved", review.review_id, thread.fingerprint),
        })
        .collect()
}

/// The most characters of a reviewer's quote a closed thread shows.
const MAX_QUOTED_FIX_CHARS: usize = 200;

/// Why a thread closes: the line a reviewer showed fixed it, when one did
/// (#194), or that the finding is no longer reported. The quote is the
/// reviewer's untrusted text, bounded and in a safe code span.
fn resolved_body(review: &PublishedReview<'_>, fingerprint: &str) -> String {
    match review
        .carried_fixes
        .iter()
        .find(|fix| fix.fingerprint == fingerprint)
    {
        Some(fix) => shown_fixed_body(fix, review.snapshot_id),
        None => format!(
            "**Resolved finding**\n\nVee no longer reports this finding at the reviewed head.\n\nSnapshot `{}`",
            review.snapshot_id
        ),
    }
}

/// The closing text of a thread whose finding a reviewer showed fixed: the
/// file, the line and the bounded quote, each in a safe code span (#194).
fn shown_fixed_body(fix: &crate::incremental::CarriedFix, snapshot_id: &str) -> String {
    let quote: String = fix.quote.chars().take(MAX_QUOTED_FIX_CHARS).collect();
    let (by, proof) = if fix.removed {
        (
            "removing",
            "A reviewer quoted this line. It stood there at the earlier review and stands in no changed file now.",
        )
    } else {
        (
            "by",
            "A reviewer quoted this line, and Vee found it among the lines changed since the earlier review.",
        )
    };
    format!(
        "**Resolved finding**\n\nShown fixed at the reviewed head {by} {}: {}\n\n{proof} Reopen the thread if it does not fix the finding.\n\nSnapshot `{}`",
        crate::posted_text::code_span(&format!("{}:{}", fix.path, fix.line)),
        crate::posted_text::code_span(&quote),
        snapshot_id
    )
}

/// What a publication reports back to the thread ledger.
pub trait ThreadPublication {
    /// Fingerprints of threads the host refused to resolve or reopen. They
    /// stay in the ledger, so a later publication tries again.
    fn refused_resolutions(&self) -> BTreeSet<String> {
        BTreeSet::new()
    }
}

impl ThreadPublication for () {}

impl ThreadPublication for usize {}

impl<T, U> ThreadPublication for (T, U) {}

impl ThreadPublication for vee_hosting::PublicationReceipt {
    fn refused_resolutions(&self) -> BTreeSet<String> {
        self.resolution_refused.keys().cloned().collect()
    }
}

/// Publish `threads`, plus resolutions for previously published findings that
/// are now resolved, through `publish`, keeping the ledger recoverable: the
/// intent superset is stored first and the final set only after `publish`
/// succeeds.
pub fn publish_with_thread_ledger<S, T>(
    store: &mut S,
    provider_id: &str,
    pull_request: &PullRequestRef,
    review: &PublishedReview<'_>,
    mut threads: Vec<ReviewThread>,
    publish: impl FnOnce(Vec<ReviewThread>) -> Result<T, String>,
) -> Result<T, String>
where
    S: FindingRepository + HostedDeliveryRepository + ?Sized,
    T: ThreadPublication,
{
    let active_fingerprints = review
        .findings
        .iter()
        .map(|finding| finding.fingerprint.clone())
        .collect();
    let resolved_findings = store.list_findings(None, Some(FindingStatus::Resolved), None)?;
    let target = hosting_thread_target_key(provider_id, pull_request)?;
    let previously_published = store.hosted_finding_threads(&target)?;
    threads.extend(build_resolved_hosting_threads(
        &resolved_findings,
        &active_fingerprints,
        &previously_published,
        pull_request,
        review.review_id,
        review.snapshot_id,
        review.carried_fixes,
    ));
    let from_pull_request = resolve_unreported_pull_request_threads(review, pull_request, &threads);
    threads.extend(from_pull_request);
    let published = updated_hosted_finding_fingerprints(&previously_published, &threads);
    let intent = hosting_thread_intent_fingerprints(&previously_published, &threads);
    store.replace_hosted_finding_threads(&target, &intent)?;
    let receipt = publish(threads)?;
    let mut published = published;
    published.extend(receipt.refused_resolutions());
    store.replace_hosted_finding_threads(&target, &published)?;
    Ok(receipt)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_thread_lists_the_pages_its_finding_cites() {
        let mut finding = Finding {
            rating: None,
            known: None,
            cited_lines: Vec::new(),
            restated_fingerprints: Vec::new(),
            suggestion: None,
            id: "f".into(),
            fingerprint: "sha256:f".into(),
            category: "correctness".into(),
            severity: Severity::Medium,
            confidence: Some(80),
            rationale: "home_dir is deprecated.".into(),
            path: Some("src/lib.rs".into()),
            line: Some(1),
            provenance: "model_inference".into(),
            reviewer_ids: vec![],
            evidence_ids: vec![],
            rule_attributions: vec![],
            sample_agreement: None,
            advisory: false,
            sources: vec!["https://doc.rust-lang.org/std/env/fn.home_dir.html".into()],
        };
        let pull_request = PullRequestRef {
            repository: vee_hosting::RepositoryRef {
                host: "github.com".into(),
                full_name: "o/r".into(),
            },
            number: 1,
        };
        let body = finding_thread(&finding, "src/lib.rs", 1, &pull_request, "s", "k").body;
        assert!(
            body.contains("home_dir is deprecated.\n\nSources: <https://doc.rust-lang.org/std/env/fn.home_dir.html>\n\nVee finding"),
            "{body}"
        );
        finding.sources.clear();
        let body = finding_thread(&finding, "src/lib.rs", 1, &pull_request, "s", "k").body;
        assert!(!body.contains("Sources:"), "{body}");
    }

    /// #194: a thread closed because a reviewer showed its finding fixed
    /// names the file, the line and the quote; the quote is untrusted, so it
    /// is bounded and can neither leave its code span nor mention anyone.
    /// Any other closure keeps the general text.
    #[test]
    fn a_thread_shown_fixed_names_the_line_that_fixed_it() {
        let thread = |fingerprint: &str| PullRequestThread {
            fingerprint: fingerprint.into(),
            path: "src/kind.go".into(),
            line: 38,
        };
        let fixes = [crate::incremental::CarriedFix {
            finding_id: "find_1".into(),
            fingerprint: "sha256:fixed".into(),
            path: "src/kind.go".into(),
            line: 98,
            quote: format!(
                "case KindAdded: return \"added\" // @alice `x`\n<!-- vee:record:AAAA -->{}",
                "y".repeat(400)
            ),
            removed: false,
        }];
        let review = PublishedReview {
            review_id: "rev",
            snapshot_id: "snap",
            findings: &[],
            pull_request_threads: &[thread("sha256:fixed"), thread("sha256:gone")],
            carried_fixes: &fixes,
        };
        let pull_request = PullRequestRef {
            repository: vee_hosting::RepositoryRef {
                host: "github.com".into(),
                full_name: "o/r".into(),
            },
            number: 1,
        };
        let resolved = resolve_unreported_pull_request_threads(&review, &pull_request, &[]);
        let body = |fingerprint: &str| {
            resolved
                .iter()
                .find(|thread| thread.fingerprint == fingerprint)
                .unwrap()
                .body
                .clone()
        };
        let fixed = body("sha256:fixed");
        assert!(
            fixed.contains("Shown fixed at the reviewed head by `src/kind.go:98`"),
            "{fixed}"
        );
        assert!(
            fixed.contains("case KindAdded: return \"added\""),
            "{fixed}"
        );
        assert!(!fixed.contains("@alice"), "{fixed}");
        assert!(!fixed.contains("<!-- vee:"), "{fixed}");
        assert!(
            !fixed.contains(&"y".repeat(250)),
            "the quote is bounded: {fixed}"
        );
        assert_eq!(fixed.lines().count(), 7, "{fixed}");
        assert!(body("sha256:gone")
            .contains("Vee no longer reports this finding at the reviewed head."));
    }

    #[test]
    fn threads_vee_published_are_read_back_and_resolved_when_no_longer_reported() {
        let issue = |author: &str, body: &str| vee_hosting::PullRequestReviewIssue {
            external_id: "1".into(),
            author: Some(author.into()),
            body: body.into(),
            path: Some("src/lib.rs".into()),
            line: Some(3),
            side: None,
            source_url: None,
            created_at: None,
            updated_at: None,
            classification: "review_comment".into(),
        };
        let threads = vee_threads_on_pull_request(
            &[
                issue(
                    "vee-bot",
                    "Fixed now\n\n<!-- vee:fingerprint:sha256:gone -->\n<!-- vee:idempotency:k -->",
                ),
                issue(
                    "vee-bot",
                    "Still there <!-- vee:fingerprint:sha256:kept -->",
                ),
                issue("someone", "Copied <!-- vee:fingerprint:sha256:forged -->"),
                issue("vee-bot", "Moved <!-- vee:moved:sha256:old -->"),
            ],
            "Vee-Bot",
        );
        assert_eq!(
            threads
                .iter()
                .map(|t| t.fingerprint.as_str())
                .collect::<Vec<_>>(),
            ["sha256:gone", "sha256:kept"]
        );
        let kept = Finding {
            rating: None,
            known: None,
            cited_lines: Vec::new(),
            restated_fingerprints: Vec::new(),
            suggestion: None,
            id: "f".into(),
            fingerprint: "sha256:kept".into(),
            category: "correctness".into(),
            severity: Severity::High,
            confidence: Some(90),
            rationale: "r".into(),
            path: Some("src/lib.rs".into()),
            line: Some(3),
            provenance: "model_inference".into(),
            reviewer_ids: vec![],
            evidence_ids: vec![],
            rule_attributions: vec![],
            sample_agreement: None,
            advisory: false,
            sources: Vec::new(),
        };
        let pull_request = PullRequestRef {
            repository: vee_hosting::RepositoryRef {
                host: "github.com".into(),
                full_name: "o/r".into(),
            },
            number: 1,
        };
        let review = PublishedReview {
            review_id: "review",
            snapshot_id: "snapshot",
            findings: std::slice::from_ref(&kept),
            pull_request_threads: &threads,
            carried_fixes: &[],
        };
        let resolved = resolve_unreported_pull_request_threads(&review, &pull_request, &[]);
        assert_eq!(resolved.len(), 1);
        assert_eq!(resolved[0].fingerprint, "sha256:gone");
        assert_eq!(resolved[0].resolution, ThreadResolution::Resolved);
    }

    /// Vee #145: a push rewrote the lines of a finding, so the host no longer
    /// places its comment on a line, and no review reports it any more.
    #[test]
    fn a_fixed_finding_whose_lines_are_gone_is_resolved_in_a_valid_publication() {
        let comment = |fingerprint: &str| vee_hosting::PullRequestReviewIssue {
            external_id: "1".into(),
            author: Some("vee-bot".into()),
            body: format!("Finding\n\n<!-- vee:fingerprint:{fingerprint} -->"),
            path: Some("src/writes.go".into()),
            line: None,
            side: Some(DiffSide::New),
            source_url: None,
            created_at: None,
            updated_at: None,
            classification: "untrusted_external_review".into(),
        };
        // The second marker is not one Vee writes: it names no finding, and
        // must not stop the first thread from being resolved.
        let threads = vee_threads_on_pull_request(
            &[comment("sha256:fixed"), comment("not a fingerprint")],
            "vee-bot",
        );
        let review = PublishedReview {
            review_id: "review",
            snapshot_id: "snapshot",
            findings: &[],
            pull_request_threads: &threads,
            carried_fixes: &[],
        };
        let resolved = resolve_unreported_pull_request_threads(&review, &pull_request(), &[]);
        assert_eq!(
            resolved
                .iter()
                .map(|thread| (thread.fingerprint.as_str(), thread.resolution))
                .collect::<Vec<_>>(),
            [("sha256:fixed", ThreadResolution::Resolved)]
        );
        let publication = vee_hosting::ReviewPublication {
            pull_request: pull_request(),
            expected_revision: "base:head".into(),
            check: CheckRun {
                pull_request: pull_request(),
                external_id: "review".into(),
                name: "Vee".into(),
                status: CheckStatus::Completed,
                conclusion: Some(CheckConclusion::Success),
                title: "Review passed".into(),
                summary: "No findings".into(),
                snapshot_id: "snapshot".into(),
                idempotency_key: "review".into(),
            },
            threads: resolved,
        };
        assert_eq!(publication.validate(), Ok(()));
    }

    #[test]
    fn published_findings_carry_the_severity_a_floor_raised_them_to() {
        let floor = vee_core::SeverityFloor {
            paths: vec!["payments/**".into()],
            categories: vec![],
            minimum: Severity::High,
        };
        let policy = vee_core::Policy {
            block_severities: vec![Severity::High],
            minimum_confidence: 0,
            required_review_complete: true,
            required_verifications: vec![],
            analyzer_block_levels: Default::default(),
            severity_floors: vec![floor],
            folder_modes: Default::default(),
        };
        let gate: GateDecision = serde_json::from_value(serde_json::json!({
            "schema_version": 1, "decision_id": "d", "snapshot_id": "s",
            "effective_config_digest": "c", "policy_digest": "p", "status": "block",
            "blocking_findings": [], "verification_run_ids": [], "evidence_digest": "e",
            "reasons": [],
            "replay_inputs": {
                "schema_version": 1, "policy": policy, "reviewer_policies": {},
                "complete": true, "verification_runs": [], "waivers": [],
                "evaluation_time_unix": 0
            }
        }))
        .unwrap();
        let finding = |id: &str, path: &str| Finding {
            rating: None,
            known: None,
            cited_lines: Vec::new(),
            restated_fingerprints: Vec::new(),
            suggestion: None,
            id: id.into(),
            fingerprint: id.into(),
            category: "correctness".into(),
            severity: Severity::Info,
            confidence: Some(90),
            rationale: "The total is wrong.".into(),
            path: Some(path.into()),
            line: Some(3),
            provenance: "model_inference".into(),
            reviewer_ids: vec![],
            evidence_ids: vec![],
            rule_attributions: vec![],
            sample_agreement: None,
            advisory: false,
            sources: Vec::new(),
        };
        let published = findings_for_publication(
            &[
                finding("raised", "payments/charge.rs"),
                finding("kept", "docs/x.md"),
            ],
            &gate,
        );
        assert_eq!(published[0].severity, Severity::High);
        assert!(published[0]
            .rationale
            .starts_with("Raised from info by a severity floor (paths payments/**)."));
        assert!(thread_location(&published[0]).is_some());
        assert_eq!(published[1].severity, Severity::Info);
        assert_eq!(published[1].rationale, "The total is wrong.");
        assert!(thread_location(&published[1]).is_none());
    }
    use super::*;
    use vee_hosting::{FileChange, RepositoryRef};

    fn pull_request() -> PullRequestRef {
        PullRequestRef {
            repository: RepositoryRef {
                host: "github.com".into(),
                full_name: "example/repo".into(),
            },
            number: 12,
        }
    }

    fn finding(id: &str, line: u32, severity: Severity) -> Finding {
        Finding {
            rating: None,
            known: None,
            cited_lines: Vec::new(),
            restated_fingerprints: Vec::new(),
            suggestion: None,
            id: id.into(),
            fingerprint: format!("sha256:{id}"),
            category: "correctness".into(),
            severity,
            confidence: Some(90),
            rationale: "A concrete issue".into(),
            path: Some("src/lib.rs".into()),
            line: Some(line),
            provenance: "model_inference".into(),
            reviewer_ids: Vec::new(),
            evidence_ids: Vec::new(),
            rule_attributions: Vec::new(),
            sample_agreement: None,
            advisory: false,
            sources: Vec::new(),
        }
    }

    fn record(id: &str, status: FindingStatus) -> FindingRecord {
        FindingRecord {
            assessments: Vec::new(),
            finding: finding(id, 10, Severity::High),
            status,
            status_reason: Some("fixed and verified".into()),
            occurrence_count: 1,
            first_seen: "2026-11-14T00:00:00Z".into(),
            last_seen: "2026-11-14T00:00:00Z".into(),
            occurrences: Vec::new(),
        }
    }

    fn thread(fingerprint: &str, resolution: ThreadResolution) -> ReviewThread {
        ReviewThread {
            suggestion: None,
            pull_request: pull_request(),
            fingerprint: fingerprint.into(),
            path: "src/lib.rs".into(),
            line: 10,
            side: DiffSide::New,
            body: "finding".into(),
            resolution,
            snapshot_id: "sha256:snapshot".into(),
            idempotency_key: format!("key:{fingerprint}"),
        }
    }

    /// Issue #127: a finding's rationale and a resolution's reason are text
    /// Vee did not write. Posted in a thread, they run no GitLab quick action
    /// and notify nobody.
    #[test]
    fn thread_text_vee_did_not_write_runs_no_quick_action_and_mentions_nobody() {
        use crate::posted_text::{live_quick_action, QUICK_ACTION_SPELLINGS};
        for spelling in QUICK_ACTION_SPELLINGS {
            let mut reported = finding("f", 10, Severity::High);
            reported.rationale = format!("{spelling}\n@alice");
            let body = finding_thread(&reported, "src/lib.rs", 10, &pull_request(), "s", "k").body;
            assert_eq!(live_quick_action(&body), None, "{spelling:?} -> {body:?}");
            assert!(!body.contains("@alice"), "{body:?}");

            let mut resolved = record("r", FindingStatus::Resolved);
            resolved.status_reason = Some(format!("{spelling}\n@alice"));
            let threads = build_resolved_hosting_threads(
                &[resolved],
                &BTreeSet::new(),
                &BTreeSet::from(["sha256:r".to_owned()]),
                &pull_request(),
                "review",
                "s",
                &[],
            );
            let body = &threads[0].body;
            assert_eq!(live_quick_action(body), None, "{spelling:?} -> {body:?}");
            assert!(!body.contains("@alice"), "{body:?}");
        }
    }

    #[test]
    fn review_location_must_be_on_an_added_line() {
        let patch = "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -2,2 +2,3 @@\n context\n+added line\n more context\n";
        assert!(diff_contains_added_line(Some(patch), 3));
        let plus_prefixed_addition = "@@ -1,0 +1,1 @@\n+++ valid added source\n";
        assert!(diff_contains_added_line(Some(plus_prefixed_addition), 1));
        assert!(!diff_contains_added_line(Some(patch), 4));
        assert!(!diff_contains_added_line(Some(patch), 2));
        assert!(!diff_contains_added_line(None, 3));
    }

    #[test]
    fn suggestion_ranges_must_lie_in_one_hunk_on_the_new_side() {
        // New-side lines: hunk one is 2 (context), 3 (added), 4 (context);
        // the removed line takes no number. Hunk two starts at 20.
        let patch = "@@ -2,3 +2,3 @@\n context\n-removed\n+added\n more context\n@@ -20,1 +20,2 @@\n later\n+tail\n";
        assert_eq!(
            new_side_lines_in_one_hunk(patch, 2, 4),
            Some(vec![
                "context".into(),
                "added".into(),
                "more context".into()
            ])
        );
        assert_eq!(
            new_side_lines_in_one_hunk(patch, 3, 3),
            Some(vec!["added".into()])
        );
        assert_eq!(
            new_side_lines_in_one_hunk(patch, 21, 21),
            Some(vec!["tail".into()])
        );
        assert_eq!(
            new_side_lines_in_one_hunk(patch, 4, 20),
            None,
            "spans two hunks"
        );
        assert_eq!(
            new_side_lines_in_one_hunk(patch, 3, 5),
            None,
            "runs past the hunk"
        );
        assert_eq!(
            new_side_lines_in_one_hunk(patch, 21, 22),
            None,
            "runs past the diff"
        );
    }

    #[test]
    fn a_thread_carries_a_suggestion_only_when_the_diff_shows_what_it_replaces() {
        let with = |end_line: u32, replacement: &str| {
            let mut finding = finding("f", 3, Severity::High);
            finding.suggestion = Some(vee_core::FindingSuggestion {
                end_line,
                replacement: replacement.into(),
            });
            finding
        };
        let changed_files = vec![PullRequestFile {
            path: "src/lib.rs".into(),
            change: FileChange::Modified,
            previous_path: None,
            patch: Some("@@ -2,2 +2,3 @@\n context\n+added\n more context\n".into()),
            additions: 1,
            deletions: 0,
        }];
        let thread = |finding: Finding| {
            let threads = build_hosting_threads(
                &[finding],
                &pull_request(),
                &changed_files,
                "sha256:snapshot",
                "review",
            );
            assert_eq!(threads.len(), 1, "the finding is still posted");
            threads.into_iter().next().unwrap()
        };
        assert_eq!(
            thread(with(4, "fixed\nmore context")).suggestion,
            Some(ThreadSuggestion {
                end_line: 4,
                original: vec!["added".into(), "more context".into()],
                replacement: "fixed\nmore context".into(),
            })
        );
        assert_eq!(
            thread(with(5, "fixed")).suggestion,
            None,
            "line 5 is not in the diff"
        );
        assert_eq!(thread(with(3, "added")).suggestion, None, "changes nothing");
        assert_eq!(thread(finding("f", 3, Severity::High)).suggestion, None);
    }

    #[test]
    fn a_thread_says_how_earlier_findings_in_its_category_were_handled() {
        let changed_files = vec![PullRequestFile {
            path: "src/lib.rs".into(),
            change: FileChange::Modified,
            previous_path: None,
            patch: Some("@@ -2,2 +2,3 @@\n context\n+added\n more context\n".into()),
            additions: 1,
            deletions: 0,
        }];
        let finding = finding("f", 3, Severity::High);
        let mut threads = build_hosting_threads(
            std::slice::from_ref(&finding),
            &pull_request(),
            &changed_files,
            "sha256:snapshot",
            "review",
        );
        let history = std::collections::BTreeMap::from([(
            finding.id.clone(),
            crate::finding_history::FindingHistory {
                category: finding.category.clone(),
                earlier: 4,
                accepted: 3,
                rejected: 1,
                relevance: crate::finding_history::Relevance::High,
            },
        )]);
        add_history_lines(&mut threads, std::slice::from_ref(&finding), &history);
        let body = &threads[0].body;
        assert!(body.contains("History here: 3 of 4 earlier"), "{body}");
        // The line sits before Vee's own trailer, which later runs read back.
        assert!(
            body.find("History here").unwrap() < body.find("Vee finding `").unwrap(),
            "{body}"
        );
        // Nothing handled yet: no line.
        let mut unchanged = threads.clone();
        let empty = std::collections::BTreeMap::new();
        add_history_lines(&mut unchanged, &[finding], &empty);
        assert_eq!(unchanged[0].body, threads[0].body);
    }

    #[test]
    fn hosting_threads_only_target_findings_on_added_diff_lines() {
        let findings = vec![
            finding("added", 3, Severity::High),
            finding("context", 4, Severity::High),
            finding("informational", 3, Severity::Info),
        ];
        let changed_files = vec![PullRequestFile {
            path: "src/lib.rs".into(),
            change: FileChange::Modified,
            previous_path: None,
            patch: Some("@@ -2,2 +2,3 @@\n context\n+added\n more context\n".into()),
            additions: 1,
            deletions: 0,
        }];

        let threads = build_hosting_threads(
            &findings,
            &pull_request(),
            &changed_files,
            "sha256:snapshot",
            "sha256:delivery",
        );

        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0].fingerprint, "sha256:added");
        assert_eq!(threads[0].line, 3);
        assert_eq!(threads[0].side, DiffSide::New);
        assert_eq!(threads[0].snapshot_id, "sha256:snapshot");
        assert_eq!(threads[0].idempotency_key, "sha256:delivery:sha256:added");
        assert!(threads[0]
            .body
            .starts_with("**High · correctness** (confidence: 90%)"));
    }

    #[test]
    fn hosted_finding_ledger_retains_unmentioned_threads_until_resolved() {
        let previous = BTreeSet::from(["sha256:stale".into(), "sha256:resolved".into()]);
        let desired = [
            thread("sha256:new", ThreadResolution::Open),
            thread("sha256:resolved", ThreadResolution::Resolved),
        ];
        assert_eq!(
            updated_hosted_finding_fingerprints(&previous, &desired),
            BTreeSet::from(["sha256:new".into(), "sha256:stale".into()])
        );
        let intent = hosting_thread_intent_fingerprints(&previous, &desired);
        assert_eq!(
            intent,
            BTreeSet::from([
                "sha256:new".into(),
                "sha256:resolved".into(),
                "sha256:stale".into(),
            ]),
            "pending publication must retain prior and all possibly written fingerprints"
        );

        // Model a provider accepting the write while Vee exits before it can
        // store the final publication receipt. The prewritten intent survives
        // restart and still allows the next review to resolve that thread.
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("hosted-threads.sqlite");
        let target = "github:example/repo#12";
        let mut store = vee_store_sqlite::ReviewStore::open(&database).unwrap();
        store
            .replace_hosted_finding_threads(target, &intent)
            .unwrap();
        drop(store);

        let reopened = vee_store_sqlite::ReviewStore::open(&database).unwrap();
        let recovered = reopened.hosted_finding_threads(target).unwrap();
        assert_eq!(recovered, intent);

        let mut recovered_record = record("recovered", FindingStatus::Resolved);
        recovered_record.finding.fingerprint = "sha256:new".into();
        let resolved = build_resolved_hosting_threads(
            &[recovered_record],
            &BTreeSet::new(),
            &recovered,
            &pull_request(),
            "review-after-restart",
            "sha256:next-snapshot",
            &[],
        );
        assert_eq!(resolved.len(), 1);
        assert_eq!(resolved[0].fingerprint, "sha256:new");
        assert_eq!(resolved[0].resolution, ThreadResolution::Resolved);
    }

    /// #194: a thread closed through the local ledger names the line a
    /// reviewer showed fixed it, like one closed from the pull request; any
    /// other keeps its reason.
    #[test]
    fn a_ledger_closure_names_the_line_that_fixed_it() {
        let mut fixed = record("fixed", FindingStatus::Resolved);
        fixed.status_reason = Some("No longer reported".into());
        let other = record("other", FindingStatus::Resolved);
        let fixes = [crate::incremental::CarriedFix {
            finding_id: fixed.finding.id.clone(),
            fingerprint: fixed.finding.fingerprint.clone(),
            path: "src/kind.go".into(),
            line: 98,
            quote: "case KindAdded: return \"added\" // @alice".into(),
            removed: false,
        }];
        let threads = build_resolved_hosting_threads(
            &[fixed, other],
            &BTreeSet::new(),
            &BTreeSet::from(["sha256:fixed".to_owned(), "sha256:other".to_owned()]),
            &pull_request(),
            "review",
            "snap",
            &fixes,
        );
        let body = |fingerprint: &str| {
            threads
                .iter()
                .find(|thread| thread.fingerprint == fingerprint)
                .unwrap()
                .body
                .clone()
        };
        let named = body("sha256:fixed");
        assert!(
            named.contains("Shown fixed at the reviewed head by `src/kind.go:98`"),
            "{named}"
        );
        assert!(!named.contains("@alice"), "{named}");
        assert!(!body("sha256:other").contains("Shown fixed"));
    }

    #[test]
    fn resolved_hosting_threads_exclude_active_and_non_resolved_findings() {
        let records = vec![
            record("resolved", FindingStatus::Resolved),
            record("active", FindingStatus::Resolved),
            record("refuted", FindingStatus::Refuted),
        ];
        let threads = build_resolved_hosting_threads(
            &records,
            &BTreeSet::from(["sha256:active".to_owned()]),
            &BTreeSet::from(["sha256:resolved".to_owned()]),
            &pull_request(),
            "review-2",
            "sha256:snapshot",
            &[],
        );
        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0].fingerprint, "sha256:resolved");
        assert_eq!(threads[0].resolution, ThreadResolution::Resolved);
        assert_eq!(
            threads[0].idempotency_key,
            "review-2:sha256:resolved:resolved"
        );
    }

    #[test]
    fn publication_records_intent_first_and_the_final_ledger_only_on_success() {
        let directory = tempfile::tempdir().unwrap();
        let mut store =
            vee_store_sqlite::ReviewStore::open(&directory.path().join("vee.sqlite")).unwrap();
        let pull_request = pull_request();
        let target = hosting_thread_target_key("github", &pull_request).unwrap();
        let previous = BTreeSet::from(["sha256:stale".to_owned()]);
        store
            .replace_hosted_finding_threads(&target, &previous)
            .unwrap();
        let findings = [finding("new", 3, Severity::High)];
        let review = PublishedReview {
            review_id: "review-3",
            snapshot_id: "sha256:snapshot",
            findings: &findings,
            pull_request_threads: &[],
            carried_fixes: &[],
        };

        let failed: Result<(), String> = publish_with_thread_ledger(
            &mut store,
            "github",
            &pull_request,
            &review,
            vec![thread("sha256:new", ThreadResolution::Open)],
            |_| Err("provider unavailable".into()),
        );
        assert_eq!(failed.unwrap_err(), "provider unavailable");
        assert_eq!(
            store.hosted_finding_threads(&target).unwrap(),
            BTreeSet::from(["sha256:new".to_owned(), "sha256:stale".to_owned()]),
            "a failed publication keeps the intent superset"
        );

        let published = publish_with_thread_ledger(
            &mut store,
            "github",
            &pull_request,
            &review,
            vec![thread("sha256:new", ThreadResolution::Open)],
            |threads| Ok(threads.len()),
        )
        .unwrap();
        assert_eq!(published, 1);
        assert_eq!(
            store.hosted_finding_threads(&target).unwrap(),
            BTreeSet::from(["sha256:new".to_owned(), "sha256:stale".to_owned()])
        );
    }

    #[test]
    fn a_thread_the_host_refused_to_resolve_stays_in_the_ledger_for_a_retry() {
        struct Refused;
        impl ThreadPublication for Refused {
            fn refused_resolutions(&self) -> BTreeSet<String> {
                BTreeSet::from(["sha256:fixed".to_owned()])
            }
        }
        let directory = tempfile::tempdir().unwrap();
        let mut store =
            vee_store_sqlite::ReviewStore::open(&directory.path().join("vee.sqlite")).unwrap();
        let pull_request = pull_request();
        let target = hosting_thread_target_key("github", &pull_request).unwrap();
        let previous = BTreeSet::from(["sha256:fixed".to_owned()]);
        store
            .replace_hosted_finding_threads(&target, &previous)
            .unwrap();
        let review = PublishedReview {
            review_id: "review-4",
            snapshot_id: "sha256:snapshot",
            findings: &[],
            pull_request_threads: &[],
            carried_fixes: &[],
        };

        publish_with_thread_ledger(
            &mut store,
            "github",
            &pull_request,
            &review,
            vec![thread("sha256:fixed", ThreadResolution::Resolved)],
            |_| Ok(Refused),
        )
        .unwrap();

        assert_eq!(store.hosted_finding_threads(&target).unwrap(), previous);
    }

    #[test]
    fn gate_check_reports_status_and_reasons() {
        let policy = vee_core::Policy {
            block_severities: vec![Severity::High],
            minimum_confidence: 0,
            required_review_complete: true,
            required_verifications: vec![],
            analyzer_block_levels: Default::default(),
            severity_floors: Vec::new(),
            folder_modes: Default::default(),
        };
        let mut gate = vee_core::evaluate_gate(
            "sha256:snapshot",
            "config",
            "policy",
            &[],
            &policy,
            true,
            vee_core::GateEvidence {
                verification_runs: &[],
                source_evidence: &[],
                analyzer_reports: &[],
            },
        );
        gate.status = GateStatus::Block;
        gate.reasons = vec!["finding f1 blocks".into()];
        let check = gate_check_run(&gate, &pull_request(), "review-4".into(), "sha256:snapshot");
        assert_eq!(check.conclusion, Some(CheckConclusion::Failure));
        assert_eq!(check.title, "Vee blocked");
        assert_eq!(check.summary, "- finding f1 blocks");
        assert_eq!(check.external_id, "review-4");
        assert_eq!(check.idempotency_key, "review-4");

        gate.status = GateStatus::Pass;
        gate.reasons.clear();
        let check = gate_check_run(&gate, &pull_request(), "review-4".into(), "sha256:snapshot");
        assert_eq!(check.title, "Vee passed");
        assert_eq!(check.summary, "Gate status: Pass");
    }

    #[test]
    fn approval_check_is_separate_and_never_fails_a_change_that_needs_a_person() {
        let stage = |id: &str, passed: bool| crate::ApprovalStage {
            id: id.into(),
            passed,
            detail: format!("{id} detail"),
        };
        let mut eligibility = crate::ApprovalEligibility {
            schema_version: 1,
            review_id: "review-4".into(),
            snapshot_id: "sha256:snapshot".into(),
            eligible: true,
            stages: vec![stage("snapshot", true), stage("risk", true)],
        };
        let check = approval_check_run(&eligibility, &pull_request(), "sha256:snapshot");
        assert_eq!(check.name, APPROVAL_CHECK_NAME);
        assert_eq!(check.conclusion, Some(CheckConclusion::Success));
        assert_eq!(check.idempotency_key, "review-4:approval");
        // The gate check's key is the bare review ID.
        assert_ne!(check.idempotency_key, "review-4");

        eligibility.eligible = false;
        eligibility.stages[1].passed = false;
        let check = approval_check_run(&eligibility, &pull_request(), "sha256:snapshot");
        assert_eq!(check.conclusion, Some(CheckConclusion::Neutral));
        assert_eq!(check.title, "Needs a human reviewer");
        assert_eq!(
            check.summary,
            "- snapshot passed: snapshot detail\n- risk failed: risk detail"
        );
    }
}
