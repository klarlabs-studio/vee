//! The conversation on a pull request, for commands in comments (ADR 0020):
//! who wrote what, what they may do, and replies from Vee.

use crate::{HostingError, PullRequestRef};
use serde::{Deserialize, Serialize};

/// Where on the pull request a comment was written.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConversationKind {
    /// The pull request's main conversation.
    Conversation,
    /// An inline comment on the diff, in a thread.
    Review,
}

/// One comment on a pull request, as the host reports it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConversationComment {
    pub id: String,
    pub kind: ConversationKind,
    pub author: String,
    /// Whether the host marks the author as a bot or app account.
    pub author_is_bot: bool,
    pub body: String,
    /// RFC 3339 time the comment was created.
    pub created_at: String,
    /// RFC 3339 time the comment's text last changed: its creation time when
    /// it never did. A host that only says when the comment as a whole
    /// changed gives that, which is no earlier. `None` when it says neither.
    pub text_changed_at: Option<String>,
    /// For a reply in a review thread, the thread's first comment.
    pub in_reply_to: Option<String>,
    pub path: Option<String>,
    pub line: Option<u64>,
}

/// A person's access to the repository, from least to most.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum RepositoryPermission {
    None,
    Read,
    Triage,
    Write,
    Maintain,
    Admin,
}

impl RepositoryPermission {
    pub fn can_write(self) -> bool {
        self >= Self::Write
    }
}

/// A pull request in a listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullRequestSummary {
    pub number: u64,
    /// The author's login; empty when the host does not say.
    pub author: String,
    pub merged: bool,
    /// The head, or the head when it was closed.
    pub head_oid: String,
    /// RFC 3339 time of the last update.
    pub updated_at: Option<String>,
    pub title: String,
    /// The description, at most [`MAX_SUMMARY_DESCRIPTION_BYTES`].
    pub description: String,
    /// The commit the merge put on the target branch: a merge, squash or the
    /// last rebased commit. `None` unless merged.
    pub merge_commit: Option<String>,
}

/// An open pull request, as a triage queue needs it (ADR 0051).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenPullRequest {
    pub number: u64,
    pub title: String,
    pub author: String,
    pub author_is_bot: bool,
    pub draft: bool,
    /// RFC 3339 times.
    pub created_at: String,
    pub updated_at: String,
    pub head_oid: String,
    /// People asked to review who have not reviewed yet.
    pub requested_reviewers: Vec<String>,
    pub labels: Vec<String>,
}

/// Bytes of a pull request description kept in a [`PullRequestSummary`].
pub const MAX_SUMMARY_DESCRIPTION_BYTES: usize = 8 * 1024;

/// `text` cut to at most `max` bytes on a character boundary.
pub fn bounded_text(text: &str, max: usize) -> String {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

/// A review on a pull request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullRequestReview {
    pub author: String,
    pub author_is_bot: bool,
    /// `APPROVED`, `CHANGES_REQUESTED`, `COMMENTED` or `DISMISSED`.
    pub state: String,
    pub commit_id: String,
    /// RFC 3339 time the review was submitted.
    pub submitted_at: Option<String>,
}

/// A thumbs-up or thumbs-down on a comment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reaction {
    pub author: String,
    pub author_is_bot: bool,
    /// Thumbs up; otherwise thumbs down.
    pub positive: bool,
}

/// An approving review that still stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Approval {
    pub id: String,
    /// The commit the approval was given on.
    pub commit_id: String,
}

/// Whether `label` is a label name Vee writes: lowercase letters, digits,
/// `:` and `-`, at most 50 characters.
pub fn valid_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 50
        && label
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b":-".contains(&byte))
}

/// Where the pull request's commits come from.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PullRequestOrigin {
    pub head_oid: String,
    pub base_oid: String,
    pub base_repository: String,
    /// `None` when the head repository was deleted.
    pub head_repository: Option<String>,
    /// The head branch's name in the head repository.
    pub head_ref: Option<String>,
    pub open: bool,
}

impl PullRequestOrigin {
    /// Whether the head lives outside the base repository; such heads are
    /// never checked out by commands (ADR 0020).
    pub fn is_fork(&self) -> bool {
        self.head_repository
            .as_deref()
            .is_none_or(|head| !head.eq_ignore_ascii_case(&self.base_repository))
    }
}

/// Where Vee answers a command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReplyTarget {
    /// The pull request's main conversation.
    Conversation,
    /// The review thread that starts with this comment.
    Thread { comment_id: String },
}

/// A pull request's title and description, as the host holds them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullRequestText {
    pub title: String,
    /// The description; empty when there is none.
    pub body: String,
    /// The pull request's head commit now, when the host says.
    pub head_oid: Option<String>,
}

/// A change to a pull request's title, description or both. `None` leaves
/// that part as it is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PullRequestTextUpdate {
    pub title: Option<String>,
    pub body: Option<String>,
}

/// The longest description Vee writes to GitHub, below its 65,536-character
/// limit.
pub const MAX_PULL_REQUEST_BODY_CHARS: usize = 65_000;

pub trait PullRequestConversationProvider: Send + Sync {
    /// Every comment on the pull request, in the main conversation and in
    /// review threads. Fails rather than return a partial list.
    fn list_conversation(
        &self,
        pull_request: &PullRequestRef,
    ) -> Result<Vec<ConversationComment>, HostingError>;
    /// The access `login` has to the pull request's repository.
    fn permission(
        &self,
        pull_request: &PullRequestRef,
        login: &str,
    ) -> Result<RepositoryPermission, HostingError>;
    /// Whether `login` is an active member of `team` (`org/team`). An error
    /// means the host could not say, which callers treat as no.
    fn is_team_member(
        &self,
        pull_request: &PullRequestRef,
        team: &str,
        login: &str,
    ) -> Result<bool, HostingError>;
    fn pull_request_origin(
        &self,
        pull_request: &PullRequestRef,
    ) -> Result<PullRequestOrigin, HostingError>;
    /// Post `body` and return the new comment's ID.
    fn reply(
        &self,
        pull_request: &PullRequestRef,
        target: &ReplyTarget,
        body: &str,
    ) -> Result<String, HostingError>;
    /// Make the pull request's labels that start with `prefix` exactly
    /// `wanted`, leaving every other label alone.
    fn set_labels(
        &self,
        pull_request: &PullRequestRef,
        prefix: &str,
        wanted: &[String],
    ) -> Result<(), HostingError>;
    /// The repository's most recently updated closed pull requests, newest
    /// first, at most `limit`.
    fn closed_pull_requests(
        &self,
        repository: &crate::RepositoryRef,
        limit: usize,
    ) -> Result<Vec<PullRequestSummary>, HostingError>;
    /// The repository's open pull requests, most recently updated first, at
    /// most `limit`. Hosts without a triage listing say so.
    fn open_pull_requests(
        &self,
        _repository: &crate::RepositoryRef,
        _limit: usize,
    ) -> Result<Vec<OpenPullRequest>, HostingError> {
        Err(HostingError::InvalidResponse(
            "this host does not list open pull requests for triage".into(),
        ))
    }
    /// The repository's most recently updated pull requests, open or closed,
    /// newest first, at most `limit`.
    fn recent_pull_requests(
        &self,
        repository: &crate::RepositoryRef,
        limit: usize,
    ) -> Result<Vec<PullRequestSummary>, HostingError>;
    /// Every review on the pull request, oldest first.
    fn reviews(
        &self,
        pull_request: &PullRequestRef,
    ) -> Result<Vec<PullRequestReview>, HostingError>;
    /// The approving reviews `login` gave on the pull request that still stand.
    fn approvals(
        &self,
        pull_request: &PullRequestRef,
        login: &str,
    ) -> Result<Vec<Approval>, HostingError>;
    /// Approve the pull request at `commit_id`, and return the review's ID.
    fn approve(
        &self,
        pull_request: &PullRequestRef,
        commit_id: &str,
        body: &str,
    ) -> Result<String, HostingError>;
    /// Withdraw an approving review.
    fn dismiss_approval(
        &self,
        pull_request: &PullRequestRef,
        review_id: &str,
        message: &str,
    ) -> Result<(), HostingError>;
    /// Replace the body of a comment in the main conversation.
    fn edit_comment(
        &self,
        pull_request: &PullRequestRef,
        comment_id: &str,
        body: &str,
    ) -> Result<(), HostingError>;
    /// Resolve or reopen the review thread that starts with `comment_id`.
    fn set_thread_resolved(
        &self,
        pull_request: &PullRequestRef,
        comment_id: &str,
        resolved: bool,
    ) -> Result<(), HostingError>;

    /// The pull request's title and description, unbounded, so a rewrite
    /// can keep the author's text byte for byte. Hosts without it say so.
    fn pull_request_text(
        &self,
        _pull_request: &PullRequestRef,
    ) -> Result<PullRequestText, HostingError> {
        Err(HostingError::InvalidResponse(
            "this host does not let Vee read the pull request's description".into(),
        ))
    }
    /// Replace the pull request's title, description or both.
    fn update_pull_request_text(
        &self,
        _pull_request: &PullRequestRef,
        _update: &PullRequestTextUpdate,
    ) -> Result<(), HostingError> {
        Err(HostingError::InvalidResponse(
            "this host does not let Vee write the pull request's description".into(),
        ))
    }

    /// The thumbs-up and thumbs-down reactions on a review thread comment.
    /// Hosts without reactions report none.
    fn reactions(
        &self,
        _pull_request: &PullRequestRef,
        _comment_id: &str,
    ) -> Result<Vec<Reaction>, HostingError> {
        Ok(Vec::new())
    }
}

/// A host login safe to put in an API path.
pub fn valid_login(login: &str) -> bool {
    !login.is_empty()
        && login.len() <= 64
        && login
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// An `org/team` name safe to put in an API path.
pub fn valid_team(team: &str) -> bool {
    match team.split_once('/') {
        Some((org, slug)) => {
            valid_login(org)
                && !slug.is_empty()
                && slug.len() <= 100
                && slug
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_logins_and_teams_reach_an_api_path() {
        assert!(valid_login("octo-cat") && valid_login("a_b"));
        for bad in ["", "a/b", "../x", "a b", "a%2f", "x?y"] {
            assert!(!valid_login(bad), "{bad}");
        }
        assert!(valid_team("acme/platform-team") && valid_team("acme/a.b"));
        for bad in ["acme", "acme/", "acme/a/b", "../x/y", "acme/a?b"] {
            assert!(!valid_team(bad), "{bad}");
        }
    }

    #[test]
    fn a_head_in_another_or_a_deleted_repository_is_a_fork() {
        let origin = |head: Option<&str>| PullRequestOrigin {
            head_oid: "h".into(),
            base_oid: "b".into(),
            base_repository: "team/repo".into(),
            head_repository: head.map(str::to_owned),
            head_ref: Some("feature".into()),
            open: true,
        };
        assert!(!origin(Some("Team/Repo")).is_fork());
        assert!(origin(Some("someone/repo")).is_fork());
        assert!(origin(None).is_fork());
        assert!(RepositoryPermission::Maintain.can_write());
        assert!(!RepositoryPermission::Triage.can_write());
    }
}
