//! What a review sent to the model and what it carried over from an earlier
//! review of the same pull request (#144), for the job log, the check and
//! `vee ci run --output json`.

use serde::Serialize;

/// Files reviewed now and carried over, and the model runs that took.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct ReviewScope {
    /// Changed files sent to reviewers in this review, including those of
    /// which some hunks were carried over.
    pub reviewed_files: usize,
    /// Changed files not sent again: their earlier findings were carried over.
    pub carried_files: usize,
    /// Of `reviewed_files`, those whose unchanged hunks kept their earlier
    /// findings (ADR 0036).
    pub partially_carried_files: usize,
    /// The head and review the carried findings came from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub carried_from_head: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub carried_from_review: Option<String>,
    /// Provider runs started; `None` for a review saved before they were
    /// counted, which is never shown as 0.
    pub model_runs: Option<u32>,
}

impl ReviewScope {
    pub fn of(review: &crate::ReviewResult) -> Self {
        let changed = review.change_set.files.len();
        let carried = review.carried.as_ref();
        let carried_files = carried.map_or(0, |carried| carried.paths.len());
        Self {
            reviewed_files: changed.saturating_sub(carried_files),
            carried_files,
            partially_carried_files: carried.map_or(0, |carried| carried.partial_paths.len()),
            carried_from_head: carried.map(|carried| carried.from_head.clone()),
            carried_from_review: carried.map(|carried| carried.from_review.clone()),
            model_runs: review.model_runs,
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
        if self.model_runs == Some(0) && self.reviewed_files == 0 && self.carried_files > 0 {
            return format!(
                "{runs}; everything carried over{from}: {} unchanged since then",
                files(self.carried_files)
            );
        }
        let mut line = if self.model_runs == Some(0) {
            format!(
                "{runs}; nothing was sent to the model: {} changed, answered from Vee's cache or not reviewed",
                files(self.reviewed_files)
            )
        } else {
            format!("{runs}; {} reviewed now", files(self.reviewed_files))
        };
        if self.partially_carried_files > 0 {
            line.push_str(&format!(
                " ({} of them in part)",
                self.partially_carried_files
            ));
        }
        if self.carried_files > 0 {
            line.push_str(&format!(
                ", {} carried over{from}",
                files(self.carried_files)
            ));
        }
        line
    }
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

    fn scope(reviewed: usize, carried: usize, partial: usize, runs: Option<u32>) -> ReviewScope {
        ReviewScope {
            reviewed_files: reviewed,
            carried_files: carried,
            partially_carried_files: partial,
            carried_from_head: (carried > 0 || partial > 0)
                .then(|| "4c4bdd3e0000000000000000000000000000beef".to_owned()),
            carried_from_review: (carried > 0 || partial > 0).then(|| "rev_1".to_owned()),
            model_runs: runs,
        }
    }

    #[test]
    fn a_full_review_counts_its_runs_and_files() {
        assert_eq!(
            scope(3, 0, 0, Some(3)).line(),
            "3 model runs; 3 files reviewed now"
        );
        assert_eq!(
            scope(1, 0, 0, Some(1)).line(),
            "1 model run; 1 file reviewed now"
        );
    }

    #[test]
    fn a_partly_carried_review_names_what_it_carried_and_from_where() {
        assert_eq!(
            scope(1, 2, 0, Some(1)).line(),
            "1 model run; 1 file reviewed now, 2 files carried over from review rev_1 at 4c4bdd3"
        );
        assert_eq!(
            scope(2, 1, 1, Some(2)).line(),
            "2 model runs; 2 files reviewed now (1 of them in part), 1 file carried over from review rev_1 at 4c4bdd3"
        );
    }

    /// A green check must never look like a fresh review (#144).
    #[test]
    fn a_review_that_sent_nothing_says_so_plainly() {
        assert_eq!(
            scope(0, 2, 0, Some(0)).line(),
            "0 model runs; everything carried over from review rev_1 at 4c4bdd3: 2 files unchanged since then"
        );
        let cached = scope(2, 0, 0, Some(0)).line();
        assert!(
            cached.starts_with("0 model runs; nothing was sent to the model"),
            "{cached}"
        );
        // Never 0 when the count is unknown.
        let unknown = scope(2, 0, 0, None).line();
        assert!(unknown.starts_with("model runs not recorded"), "{unknown}");
        assert!(!unknown.contains("0 model runs"));
    }

    #[test]
    fn the_counts_come_first() {
        for line in [
            scope(1, 2, 0, Some(1)).line(),
            scope(0, 2, 0, Some(0)).line(),
            scope(3, 0, 0, Some(3)).line(),
        ] {
            // The run count opens the line, and the file counts follow
            // before anything a host could cut.
            assert!(line.chars().next().unwrap().is_ascii_digit(), "{line}");
            assert!(line[..20].contains("model run"), "{line}");
            assert!(line.find(" file").unwrap() < 100, "{line}");
        }
    }
}
