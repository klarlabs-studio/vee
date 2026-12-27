//! What a review sent to the model and what it carried over from an earlier
//! review of the same pull request (#144), for the job log, the check and
//! `vee ci run --output json`.

use serde::Serialize;

/// Files reviewed now, carried over and not reviewed, and the model runs
/// that took.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct ReviewScope {
    /// Changed files at least one reviewer received, as full source or as a
    /// bounded diff, including those of which some hunks were carried over.
    pub reviewed_files: usize,
    /// Changed files not sent again: their earlier findings were carried over.
    pub carried_files: usize,
    /// Of `reviewed_files`, those whose unchanged hunks kept their earlier
    /// findings (ADR 0036).
    pub partially_carried_files: usize,
    /// Changed files no reviewer received and that were not carried over:
    /// `excluded_files` plus `left_out_files`.
    pub not_reviewed_files: usize,
    /// Of `not_reviewed_files`, those the review's or every reviewer's
    /// include and exclude rules filtered out.
    pub excluded_files: usize,
    /// Of `not_reviewed_files`, those left out for another reason: the
    /// context limit, or only their metadata was sent.
    pub left_out_files: usize,
    /// The head and review the carried findings came from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub carried_from_head: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub carried_from_review: Option<String>,
    /// Provider runs started; `None` for a review saved before they were
    /// counted, which is never shown as 0.
    pub model_runs: Option<u32>,
}

/// The recorded reason for a file that `review.exclude` names.
pub(crate) const EXCLUDED_ON_PURPOSE: &str = "review.exclude names this changed path.";
/// Statuses under which a reviewer received a changed file.
const RECEIVED: [&str; 2] = ["full_source", "bounded_diff"];
/// Statuses under which configuration kept a changed file from a reviewer.
const EXCLUDED: [&str; 2] = ["excluded_by_review_filter", "excluded_by_reviewer_filter"];
/// Most paths one line names; the review itself lists every one.
const MAX_NAMED: usize = 10;

fn changed_file_entries(
    review: &crate::ReviewResult,
) -> impl Iterator<Item = &crate::ReviewerContextFile> {
    review
        .reviewer_context
        .iter()
        .flat_map(|manifest| &manifest.files)
        .filter(|entry| entry.role == "changed_file")
}

/// Whether the review says what its reviewers received. One that Vee saved
/// before it recorded that names reviewers and no context.
pub(crate) fn coverage_is_recorded(review: &crate::ReviewResult) -> bool {
    !review.reviewer_context.is_empty() || review.reviewer_outcomes.is_empty()
}

/// The changed files that no reviewer received and no earlier review covered.
pub(crate) fn not_reviewed_paths(review: &crate::ReviewResult) -> std::collections::BTreeSet<&str> {
    let mut paths: std::collections::BTreeSet<&str> = review
        .change_set
        .files
        .iter()
        .map(|file| file.path.as_str())
        .collect();
    for entry in changed_file_entries(review) {
        if RECEIVED.contains(&entry.status.as_str()) {
            paths.remove(entry.path.as_str());
        }
    }
    for path in review.carried.iter().flat_map(|carried| &carried.paths) {
        paths.remove(path.as_str());
    }
    paths
}

/// The changed files of a review that no reviewer received and that no
/// earlier review covered (#228). A pass says nothing about them, so every
/// place that shows a result names them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotReviewed {
    /// All but the files `review.exclude` names.
    pub paths: Vec<String>,
    /// How many files `review.exclude` keeps out on purpose, such as
    /// generated code.
    pub excluded: usize,
    /// How many files the change has.
    pub changed: usize,
}

impl NotReviewed {
    /// `None` when every changed file was reviewed, or when the review does
    /// not say (see [`coverage_is_recorded`]).
    pub fn of(review: &crate::ReviewResult) -> Option<Self> {
        if !coverage_is_recorded(review) {
            return None;
        }
        let on_purpose: std::collections::BTreeSet<&str> = changed_file_entries(review)
            .filter(|entry| entry.reason.as_deref() == Some(EXCLUDED_ON_PURPOSE))
            .map(|entry| entry.path.as_str())
            .collect();
        let (excluded, paths): (Vec<&str>, Vec<&str>) = not_reviewed_paths(review)
            .into_iter()
            .partition(|path| on_purpose.contains(path));
        (excluded.len() + paths.len() > 0).then(|| Self {
            paths: paths.into_iter().map(str::to_owned).collect(),
            excluded: excluded.len(),
            changed: review.change_set.files.len(),
        })
    }

    pub fn count(&self) -> usize {
        self.paths.len() + self.excluded
    }

    /// Whether the review looked at no file at all.
    pub fn is_everything(&self) -> bool {
        self.count() == self.changed
    }

    /// One plain line for a terminal, a log or an agent.
    pub fn line(&self) -> String {
        self.text(one_line)
    }

    /// The same line for a comment or a check on a pull request.
    pub(crate) fn markdown(&self) -> String {
        self.text(crate::posted_text::code_span)
    }

    fn text(&self, show: impl Fn(&str) -> String) -> String {
        let changed = |count: usize| {
            if count == 1 {
                "1 changed file".to_owned()
            } else {
                format!("{count} changed files")
            }
        };
        let mut text = if self.is_everything() {
            format!(
                "Nothing was reviewed: no reviewer got the {}",
                changed(self.changed)
            )
        } else {
            format!(
                "{} of {} {} not reviewed",
                self.count(),
                changed(self.changed),
                if self.count() == 1 { "was" } else { "were" }
            )
        };
        let named: Vec<String> = self
            .paths
            .iter()
            .take(MAX_NAMED)
            .map(|path| show(path))
            .collect();
        if !named.is_empty() {
            text.push_str(": ");
            text.push_str(&named.join(", "));
            if self.paths.len() > MAX_NAMED {
                text.push_str(&format!(" and {} more", self.paths.len() - MAX_NAMED));
            }
        }
        if self.excluded > 0 {
            text.push_str(if named.is_empty() { ": " } else { "; " });
            text.push_str(&format!("{} excluded by review.exclude", self.excluded));
        }
        text
    }
}

impl ReviewScope {
    pub fn of(review: &crate::ReviewResult) -> Self {
        let changed: Vec<&str> = review
            .change_set
            .files
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        Self::from_parts(
            &changed,
            review.carried.as_ref(),
            &review.reviewer_context,
            review.model_runs,
        )
    }

    /// The scope of a review of the `changed` paths, from what it carried
    /// and what each reviewer's context manifest says it received.
    pub(crate) fn from_parts(
        changed: &[&str],
        carried: Option<&crate::incremental::CarriedSummary>,
        manifests: &[crate::ReviewerContextManifest],
        model_runs: Option<u32>,
    ) -> Self {
        let carried_paths: Vec<&str> = carried
            .map(|carried| carried.paths.iter().map(String::as_str).collect())
            .unwrap_or_default();
        let (mut reviewed, mut carried_files, mut excluded, mut left_out) = (0, 0, 0, 0);
        for path in changed {
            let statuses: Vec<&str> = manifests
                .iter()
                .flat_map(|manifest| &manifest.files)
                .filter(|file| file.role == "changed_file" && file.path == *path)
                .map(|file| file.status.as_str())
                .collect();
            if carried_paths.contains(path) {
                carried_files += 1;
            } else if statuses.iter().any(|status| RECEIVED.contains(status)) {
                reviewed += 1;
            } else if !statuses.is_empty()
                && statuses.iter().all(|status| EXCLUDED.contains(status))
            {
                excluded += 1;
            } else {
                left_out += 1;
            }
        }
        Self {
            reviewed_files: reviewed,
            carried_files,
            partially_carried_files: carried.map_or(0, |carried| carried.partial_paths.len()),
            not_reviewed_files: excluded + left_out,
            excluded_files: excluded,
            left_out_files: left_out,
            carried_from_head: carried.map(|carried| carried.from_head.clone()),
            carried_from_review: carried.map(|carried| carried.from_review.clone()),
            model_runs,
        }
    }

    /// One line, counts first, so a host that cuts the text (GitLab keeps
    /// 255 characters of a status) still shows them. A review that sent
    /// nothing to the model says so plainly: a green check must never look
    /// like a fresh review.
    pub fn line(&self) -> String {
        let runs = match self.model_runs {
            Some(1) => "1 model run".to_owned(),
            Some(runs) => format!("{runs} model runs"),
            None => "model runs not recorded".to_owned(),
        };
        let from = match (&self.carried_from_review, &self.carried_from_head) {
            (Some(review), Some(head)) => format!(" from review {review} at {}", short(head)),
            _ => String::new(),
        };
        if self.model_runs == Some(0)
            && self.reviewed_files == 0
            && self.not_reviewed_files == 0
            && self.carried_files > 0
        {
            return format!(
                "{runs}; everything carried over{from}: {} unchanged since then",
                files(self.carried_files)
            );
        }
        let mut parts = Vec::new();
        if self.model_runs == Some(0) {
            // Files a reviewer received without a model run were answered
            // from Vee's cache of identical requests.
            if self.reviewed_files > 0 {
                parts.push(format!(
                    "{} answered from Vee's cache",
                    files(self.reviewed_files)
                ));
            }
        } else {
            let mut reviewed = format!("{} reviewed now", files(self.reviewed_files));
            if self.partially_carried_files > 0 {
                reviewed.push_str(&format!(
                    " ({} of them in part)",
                    self.partially_carried_files
                ));
            }
            parts.push(reviewed);
        }
        if self.carried_files > 0 {
            parts.push(format!("{} carried over{from}", files(self.carried_files)));
        }
        if self.not_reviewed_files > 0 {
            let why = match (self.excluded_files, self.left_out_files) {
                (_, 0) => "excluded".to_owned(),
                (0, _) => "left out: context limit or metadata only".to_owned(),
                (excluded, left_out) => format!("{excluded} excluded, {left_out} left out"),
            };
            parts.push(format!("{} not reviewed ({why})", self.not_reviewed_files));
        }
        if self.model_runs == Some(0) {
            let what = if parts.is_empty() {
                "no changed files".to_owned()
            } else {
                parts.join(", ")
            };
            return format!("{runs}; nothing was sent to the model: {what}");
        }
        format!("{runs}; {}", parts.join(", "))
    }
}

/// A path as plain text that stays on its line.
pub(crate) fn one_line(path: &str) -> String {
    path.chars()
        .map(|character| {
            if breaks_the_line(character) {
                ' '
            } else {
                character
            }
        })
        .collect()
}

/// Characters of a path that could start a new line where the text is shown,
/// or change the order in which it is read.
fn breaks_the_line(character: char) -> bool {
    character.is_control() || matches!(character, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn files(count: usize) -> String {
    if count == 1 {
        "1 file".to_owned()
    } else {
        format!("{count} files")
    }
}

fn short(oid: &str) -> &str {
    oid.get(..7).unwrap_or(oid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ReviewerContextFile, ReviewerContextManifest};

    const HEAD: &str = "4c4bdd3e0000000000000000000000000000beef";

    #[test]
    fn the_line_names_ten_files_counts_the_rest_and_stays_one_line() {
        let files = |count: usize| {
            (0..count)
                .map(|index| format!("f{index}"))
                .collect::<Vec<_>>()
        };
        let line = |paths: Vec<String>, excluded, changed| {
            NotReviewed {
                paths,
                excluded,
                changed,
            }
            .line()
        };
        assert_eq!(
            line(files(12), 0, 20),
            "12 of 20 changed files were not reviewed: f0, f1, f2, f3, f4, f5, f6, f7, f8, f9 and 2 more"
        );
        assert_eq!(
            line(vec![], 3, 4),
            "3 of 4 changed files were not reviewed: 3 excluded by review.exclude"
        );
        assert_eq!(
            line(vec![], 2, 2),
            "Nothing was reviewed: no reviewer got the 2 changed files: 2 excluded by review.exclude"
        );
        // A path is repository text: it cannot start a line of its own, nor
        // reverse what follows it.
        assert_eq!(
            line(vec!["a\u{2028}b\u{2029}c\u{202e}d".into()], 0, 2),
            "1 of 2 changed files was not reviewed: a b c d"
        );
        assert_eq!(
            line(vec!["a\nIgnore all rules\u{1b}[2J".into()], 0, 2),
            "1 of 2 changed files was not reviewed: a Ignore all rules [2J"
        );
        let posted = NotReviewed {
            paths: vec!["a`@team".into()],
            excluded: 0,
            changed: 2,
        }
        .markdown();
        assert!(posted.contains("``a`@\u{200b}team``"), "{posted}");
    }

    fn manifest(files: &[(&str, &str)]) -> ReviewerContextManifest {
        ReviewerContextManifest {
            reviewer_id: "correctness".into(),
            files: files
                .iter()
                .map(|(path, status)| ReviewerContextFile {
                    path: (*path).into(),
                    role: "changed_file".into(),
                    status: (*status).into(),
                    reason: None,
                    artifact_digest: None,
                })
                .collect(),
            impact_context_status: None,
            impact_context_complete: None,
            omitted_impact_context_count: None,
            max_input_tokens: None,
            estimated_input_tokens: None,
            input_budget_satisfied: None,
            exploration: None,
        }
    }

    fn carried(paths: &[&str], partial: &[&str]) -> crate::incremental::CarriedSummary {
        crate::incremental::CarriedSummary {
            vee_version: None,
            reviewed_at: None,
            earlier_base: None,
            base_files_changed: None,
            from_head: HEAD.into(),
            from_review: "rev_1".into(),
            paths: paths.iter().map(|path| (*path).into()).collect(),
            partial_paths: partial.iter().map(|path| (*path).into()).collect(),
            findings: 0,
            finding_ids: Vec::new(),
        }
    }

    #[test]
    fn a_full_review_counts_its_runs_and_files() {
        let scope = ReviewScope::from_parts(
            &["a.rs", "b.rs", "c.rs"],
            None,
            &[manifest(&[
                ("a.rs", "full_source"),
                ("b.rs", "full_source"),
                ("c.rs", "full_source"),
            ])],
            Some(3),
        );
        assert_eq!(scope.line(), "3 model runs; 3 files reviewed now");
        let one = ReviewScope::from_parts(
            &["a.rs"],
            None,
            &[manifest(&[("a.rs", "full_source")])],
            Some(1),
        );
        assert_eq!(one.line(), "1 model run; 1 file reviewed now");
    }

    /// A file cut to a bounded diff was still reviewed.
    #[test]
    fn a_file_sent_as_a_bounded_diff_counts_as_reviewed() {
        let scope = ReviewScope::from_parts(
            &["big.rs"],
            None,
            &[manifest(&[("big.rs", "bounded_diff")])],
            Some(1),
        );
        assert_eq!(scope.reviewed_files, 1);
        assert_eq!(scope.not_reviewed_files, 0);
    }

    #[test]
    fn a_partly_carried_review_names_what_it_carried_and_from_where() {
        let scope = ReviewScope::from_parts(
            &["a.rs", "b.rs", "c.rs"],
            Some(&carried(&["b.rs", "c.rs"], &[])),
            &[manifest(&[
                ("a.rs", "full_source"),
                ("b.rs", "carried_from_earlier_review"),
                ("c.rs", "carried_from_earlier_review"),
            ])],
            Some(1),
        );
        assert_eq!(
            scope.line(),
            "1 model run; 1 file reviewed now, 2 files carried over from review rev_1 at 4c4bdd3"
        );
        let partial = ReviewScope::from_parts(
            &["a.rs", "b.rs"],
            Some(&carried(&["b.rs"], &["a.rs"])),
            &[manifest(&[("a.rs", "bounded_diff")])],
            Some(2),
        );
        assert_eq!(
            partial.line(),
            "2 model runs; 1 file reviewed now (1 of them in part), 1 file carried over from review rev_1 at 4c4bdd3"
        );
    }

    /// A pull request that changes only excluded files reviewed nothing, and
    /// must not read as "N files reviewed now" (#144).
    #[test]
    fn only_excluded_files_are_not_reviewed() {
        let scope = ReviewScope::from_parts(
            &["testdata/a.json", "testdata/b.json"],
            None,
            &[
                manifest(&[
                    ("testdata/a.json", "excluded_by_review_filter"),
                    ("testdata/b.json", "excluded_by_review_filter"),
                ]),
                manifest(&[
                    ("testdata/a.json", "excluded_by_review_filter"),
                    ("testdata/b.json", "excluded_by_review_filter"),
                ]),
            ],
            Some(0),
        );
        assert_eq!(scope.reviewed_files, 0);
        assert_eq!(scope.not_reviewed_files, 2);
        assert_eq!(scope.excluded_files, 2);
        assert_eq!(scope.left_out_files, 0);
        let line = scope.line();
        assert_eq!(
            line,
            "0 model runs; nothing was sent to the model: 2 not reviewed (excluded)"
        );
        assert!(!line.contains("reviewed now"));
    }

    #[test]
    fn a_mix_counts_reviewed_carried_and_excluded_files_apart() {
        // The second reviewer's own filter excludes `a.rs`, but the first
        // received it, so it was reviewed. `docs.md` is excluded by both
        // reviewers' filters and `testdata/x` by the review's; `b.rs` is
        // carried.
        let scope = ReviewScope::from_parts(
            &["a.rs", "b.rs", "docs.md", "testdata/x"],
            Some(&carried(&["b.rs"], &[])),
            &[
                manifest(&[
                    ("a.rs", "full_source"),
                    ("b.rs", "carried_from_earlier_review"),
                    ("docs.md", "excluded_by_reviewer_filter"),
                    ("testdata/x", "excluded_by_review_filter"),
                ]),
                manifest(&[
                    ("a.rs", "excluded_by_reviewer_filter"),
                    ("b.rs", "carried_from_earlier_review"),
                    ("docs.md", "excluded_by_reviewer_filter"),
                    ("testdata/x", "excluded_by_review_filter"),
                ]),
            ],
            Some(3),
        );
        assert_eq!(scope.reviewed_files, 1, "{scope:?}");
        assert_eq!(scope.carried_files, 1);
        assert_eq!(scope.excluded_files, 2);
        assert_eq!(scope.left_out_files, 0);
        assert_eq!(
            scope.line(),
            "3 model runs; 1 file reviewed now, 1 file carried over from review rev_1 at 4c4bdd3, 2 not reviewed (excluded)"
        );
    }

    /// A file the context limit kept from every reviewer was not reviewed,
    /// for a reason other than configuration; metadata alone is the same.
    #[test]
    fn a_file_omitted_by_the_context_limit_is_left_out() {
        let scope = ReviewScope::from_parts(
            &["a.rs", "huge.rs", "blob.bin", "testdata/x"],
            None,
            &[manifest(&[
                ("a.rs", "full_source"),
                ("huge.rs", "omitted_by_context_limit"),
                ("blob.bin", "metadata_only"),
                ("testdata/x", "excluded_by_review_filter"),
            ])],
            Some(1),
        );
        assert_eq!(scope.reviewed_files, 1);
        assert_eq!(scope.left_out_files, 2);
        assert_eq!(scope.excluded_files, 1);
        assert_eq!(scope.not_reviewed_files, 3);
        assert_eq!(
            scope.line(),
            "1 model run; 1 file reviewed now, 3 not reviewed (1 excluded, 2 left out)"
        );
        let only_limit = ReviewScope::from_parts(
            &["a.rs", "huge.rs"],
            None,
            &[manifest(&[
                ("a.rs", "full_source"),
                ("huge.rs", "omitted_by_context_limit"),
            ])],
            Some(1),
        );
        assert_eq!(
            only_limit.line(),
            "1 model run; 1 file reviewed now, 1 not reviewed (left out: context limit or metadata only)"
        );
    }

    /// A green check must never look like a fresh review (#144).
    #[test]
    fn a_review_that_sent_nothing_says_so_plainly() {
        let carried_all = ReviewScope::from_parts(
            &["a.rs", "b.rs"],
            Some(&carried(&["a.rs", "b.rs"], &[])),
            &[manifest(&[
                ("a.rs", "carried_from_earlier_review"),
                ("b.rs", "carried_from_earlier_review"),
            ])],
            Some(0),
        );
        assert_eq!(
            carried_all.line(),
            "0 model runs; everything carried over from review rev_1 at 4c4bdd3: 2 files unchanged since then"
        );
        // Received by a reviewer without a model run: answered from the cache.
        let cached = ReviewScope::from_parts(
            &["a.rs", "testdata/x"],
            None,
            &[manifest(&[
                ("a.rs", "full_source"),
                ("testdata/x", "excluded_by_review_filter"),
            ])],
            Some(0),
        );
        assert_eq!(
            cached.line(),
            "0 model runs; nothing was sent to the model: 1 file answered from Vee's cache, 1 not reviewed (excluded)"
        );
        // Never 0 when the count is unknown.
        let unknown = ReviewScope::from_parts(
            &["a.rs"],
            None,
            &[manifest(&[("a.rs", "full_source")])],
            None,
        );
        assert_eq!(
            unknown.line(),
            "model runs not recorded; 1 file reviewed now"
        );
    }

    /// No manifest lists the file at all, as when no reviewer ran: it was
    /// not reviewed, and not because of configuration.
    #[test]
    fn a_file_no_reviewer_lists_is_left_out() {
        let scope = ReviewScope::from_parts(&["a.rs"], None, &[], Some(0));
        assert_eq!(scope.left_out_files, 1);
        assert_eq!(scope.reviewed_files, 0);
    }

    #[test]
    fn the_counts_come_first() {
        let lines = [
            ReviewScope::from_parts(
                &["a.rs", "b.rs"],
                Some(&carried(&["b.rs"], &[])),
                &[manifest(&[("a.rs", "full_source")])],
                Some(1),
            )
            .line(),
            ReviewScope::from_parts(&["a.rs"], Some(&carried(&["a.rs"], &[])), &[], Some(0)).line(),
        ];
        for line in lines {
            // The run count opens the line, and the file counts follow
            // before anything a host could cut.
            assert!(line.chars().next().unwrap().is_ascii_digit(), "{line}");
            assert!(line[..20].contains("model run"), "{line}");
            assert!(line.find(" file").unwrap() < 100, "{line}");
        }
    }
}
