//! Which unchanged files may be read as context for a review (#174).
//!
//! Vee adds unchanged files to a reviewer's request as context: impact
//! references, the table definitions behind a changed query, the
//! descriptions of a changed tool. The project's `review.exclude` keeps a
//! file out of all of them, as it does for impact references; its
//! `review.include` chooses what is reviewed, not what may explain it. A
//! reviewer's own `exclude` keeps a file out of that reviewer's request.

use vee_core::glob_matches;

/// Whether an unchanged file may be read for context at all.
pub(crate) fn readable_for_context(path: &str, review: &vee_core::ReviewConfig) -> bool {
    !review
        .exclude
        .iter()
        .any(|pattern| glob_matches(pattern, path))
}

/// Whether context from `path` may go into `reviewer`'s request.
pub(crate) fn reviewer_may_receive(path: &str, reviewer: &vee_core::ReviewerConfig) -> bool {
    !reviewer
        .exclude
        .iter()
        .any(|pattern| glob_matches(pattern, path))
}
