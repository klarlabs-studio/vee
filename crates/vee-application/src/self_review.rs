//! Author self-review on GitHub (ADR 0059): a checkbox in Vee's summary that
//! the pull request's author ticks to confirm they read the findings, a
//! "Vee self-review" check, and the confirmation recorded for the head.

use crate::incremental::{ReviewRecord, SelfReview};
use anyhow::{Context, Result};
use serde::Serialize;
use vee_hosting::{
    CheckConclusion, CheckRun, CheckStatus, PullRequestConversationProvider, PullRequestRef,
};

/// The check branch protection can require.
pub const CHECK_NAME: &str = "Vee self-review";
const MARKER: &str = "<!-- vee:self-review:";

fn short(oid: &str) -> String {
    oid.chars().take(7).collect()
}

/// The summary's self-review section for `head_oid`.
pub fn section(author: Option<&str>, head_oid: &str, confirmed: bool) -> String {
    let who = author
        .filter(|login| !login.is_empty())
        .map(|login| format!("@{login}"))
        .unwrap_or_else(|| "Author".into());
    format!(
        "**Author self-review**\n\n- [{}] {who}: I read Vee's findings for `{}`. {MARKER}{head_oid} -->",
        if confirmed { "x" } else { " " },
        short(head_oid)
    )
}

/// The line of `body` holding the box for `head_oid`.
fn box_line<'a>(body: &'a str, head_oid: &str) -> Option<&'a str> {
    let marker = format!("{MARKER}{head_oid} -->");
    body.lines().find(|line| line.contains(&marker))
}

/// Whether the box for `head_oid` is ticked; `None` without a box.
pub fn ticked(body: &str, head_oid: &str) -> Option<bool> {
    let line = box_line(body, head_oid)?.trim_start();
    if line.starts_with("- [x]") || line.starts_with("- [X]") {
        Some(true)
    } else if line.starts_with("- [ ]") {
        Some(false)
    } else {
        None
    }
}

/// `body` with the box for `head_oid` set to `confirmed`.
pub fn with_box(body: &str, head_oid: &str, confirmed: bool) -> String {
    let Some(line) = box_line(body, head_oid) else {
        return body.to_owned();
    };
    let trimmed = line.trim_start();
    let indent = &line[..line.len() - trimmed.len()];
    let rest = trimmed.get(5..).unwrap_or_default();
    let mark = if confirmed { "x" } else { " " };
    body.replacen(line, &format!("{indent}- [{mark}]{rest}"), 1)
}

/// The confirmation `record` holds for its own head.
pub fn confirmation(record: &ReviewRecord) -> Option<&SelfReview> {
    record
        .self_review
        .as_ref()
        .filter(|review| review.head_oid == record.head_oid)
}

/// The check for `head_oid`: in progress until the author confirms.
pub fn check_run(
    pull_request: &PullRequestRef,
    head_oid: &str,
    confirmed: Option<&SelfReview>,
) -> CheckRun {
    let key = format!("self-review:{head_oid}");
    let (status, conclusion, title, summary) = match confirmed {
        Some(review) => (
            CheckStatus::Completed,
            Some(CheckConclusion::Success),
            "The author read Vee's findings".to_owned(),
            format!(
                "@{} confirmed in Vee's summary that they read the findings for `{}`.",
                review.author,
                short(head_oid)
            ),
        ),
        None => (
            CheckStatus::InProgress,
            None,
            "Waiting for the author".to_owned(),
            format!(
                "The pull request's author ticks the box in Vee's summary once they have read the findings for `{}`.",
                short(head_oid)
            ),
        ),
    };
    CheckRun {
        pull_request: pull_request.clone(),
        external_id: key.clone(),
        name: CHECK_NAME.into(),
        status,
        conclusion,
        title,
        summary,
        snapshot_id: head_oid.to_owned(),
        idempotency_key: key,
    }
}

/// An edit of Vee's summary comment, from a GitHub `issue_comment` event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SummaryEdit {
    pub host: String,
    pub api_base: String,
    pub repository: String,
    pub number: u64,
    pub token_env: String,
    pub comment_id: String,
    /// The pull request's author, as the event reports it.
    pub author: String,
    /// Who made the edit: GitHub sets the event's `sender` to them.
    pub sender: String,
    pub sender_is_bot: bool,
}

impl SummaryEdit {
    pub fn pull_request(&self) -> PullRequestRef {
        PullRequestRef {
            repository: vee_hosting::RepositoryRef {
                host: self.host.clone(),
                full_name: self.repository.clone(),
            },
            number: self.number,
        }
    }
}

/// An edit of a comment carrying a self-review box, on a pull request, in
/// GitHub Actions; `None` for any other event.
pub fn detect_edit(env: &dyn Fn(&str) -> Option<String>) -> Result<Option<SummaryEdit>> {
    let set = |name: &str| env(name).filter(|value| !value.trim().is_empty());
    if set("GITHUB_ACTIONS").as_deref() != Some("true")
        || set("GITHUB_EVENT_NAME").as_deref() != Some("issue_comment")
    {
        return Ok(None);
    }
    let Some(path) = set("GITHUB_EVENT_PATH") else {
        return Ok(None);
    };
    let event: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).with_context(|| format!("reading {path}"))?)
            .with_context(|| format!("parsing {path}"))?;
    let text = |pointer: &str| event.pointer(pointer).and_then(serde_json::Value::as_str);
    if text("/action") != Some("edited")
        || event.pointer("/issue/pull_request").is_none()
        || !text("/comment/body").unwrap_or_default().contains(MARKER)
    {
        return Ok(None);
    }
    let (Some(number), Some(comment_id), Some(author), Some(sender)) = (
        event
            .pointer("/issue/number")
            .and_then(serde_json::Value::as_u64),
        event
            .pointer("/comment/id")
            .and_then(serde_json::Value::as_u64),
        text("/issue/user/login"),
        text("/sender/login"),
    ) else {
        return Ok(None);
    };
    let server = set("GITHUB_SERVER_URL").unwrap_or_else(|| "https://github.com".into());
    let host = url::Url::parse(&server)
        .ok()
        .and_then(|url| {
            url.host_str().map(|host| match url.port() {
                Some(port) => format!("{host}:{port}"),
                None => host.to_owned(),
            })
        })
        .ok_or_else(|| anyhow::anyhow!("GITHUB_SERVER_URL is not a URL: {server}"))?;
    let api_base = set("GITHUB_API_URL").unwrap_or_else(|| "https://api.github.com".into());
    Ok(Some(SummaryEdit {
        host,
        api_base: if api_base.ends_with('/') {
            api_base
        } else {
            format!("{api_base}/")
        },
        repository: set("GITHUB_REPOSITORY")
            .ok_or_else(|| anyhow::anyhow!("GITHUB_REPOSITORY is not set"))?,
        number,
        token_env: if set("GH_TOKEN").is_some() {
            "GH_TOKEN".into()
        } else {
            "GITHUB_TOKEN".into()
        },
        comment_id: comment_id.to_string(),
        author: author.to_owned(),
        sender: sender.to_owned(),
        sender_is_bot: text("/sender/type") == Some("Bot"),
    }))
}

/// What an edit of the box did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// The author ticked the box for the current head.
    Confirmed,
    /// The author cleared it.
    Withdrawn,
    /// Someone else changed it; it was put back.
    Restored,
    /// The box did not change.
    Unchanged,
}

/// The summary body and record after `edit`, and what it did. Only the
/// pull request's author, a person, may change the box; anyone else's
/// change is put back.
pub fn decide(
    body: &str,
    record: &ReviewRecord,
    edit: &SummaryEdit,
) -> (Outcome, String, ReviewRecord) {
    let head = record.head_oid.as_str();
    let recorded = confirmation(record).is_some();
    let Some(now) = ticked(body, head) else {
        return (Outcome::Unchanged, body.to_owned(), record.clone());
    };
    if now == recorded {
        return (Outcome::Unchanged, body.to_owned(), record.clone());
    }
    let by_author = !edit.sender_is_bot && edit.sender.eq_ignore_ascii_case(&edit.author);
    if !by_author {
        return (
            Outcome::Restored,
            with_box(body, head, recorded),
            record.clone(),
        );
    }
    let mut updated = record.clone();
    updated.self_review = now.then(|| SelfReview {
        head_oid: head.to_owned(),
        author: edit.author.clone(),
    });
    let outcome = if now {
        Outcome::Confirmed
    } else {
        Outcome::Withdrawn
    };
    (outcome, body.to_owned(), updated)
}

/// The result of handling an edit, for `vee ci command`.
#[derive(Clone, Debug, Serialize)]
pub struct EditResult {
    pub outcome: Outcome,
    pub head_oid: String,
    pub sender: String,
}

/// Handle an edit of Vee's summary: read the comment from the host, apply
/// [`decide`], write the comment back when it changed, and publish the
/// check with `publish_check`.
pub fn handle_edit(
    host: &dyn PullRequestConversationProvider,
    edit: &SummaryEdit,
    actor_login: &str,
    publish_check: &dyn Fn(CheckRun) -> Result<()>,
) -> Result<Option<EditResult>> {
    let reference = edit.pull_request();
    let comments = host
        .list_conversation(&reference)
        .map_err(|error| anyhow::anyhow!("reading the pull request's comments: {error}"))?;
    // The comment as GitHub has it now, and only if Vee wrote it.
    let Some(comment) = comments.into_iter().find(|comment| {
        comment.id == edit.comment_id && comment.author.eq_ignore_ascii_case(actor_login)
    }) else {
        return Ok(None);
    };
    let Some(record) = crate::incremental::decode(&comment.body) else {
        return Ok(None);
    };
    let (outcome, body, updated) = decide(&comment.body, &record, edit);
    let body = if updated != record {
        crate::incremental::replace(&body, &updated)
            .ok_or_else(|| anyhow::anyhow!("the summary's record could not be updated"))?
    } else {
        body
    };
    if body != comment.body {
        host.edit_comment(&reference, &comment.id, &body)
            .map_err(|error| anyhow::anyhow!("editing the summary: {error}"))?;
    }
    if matches!(outcome, Outcome::Confirmed | Outcome::Withdrawn) {
        publish_check(check_run(
            &reference,
            &updated.head_oid,
            confirmation(&updated),
        ))?;
    }
    Ok(Some(EditResult {
        outcome,
        head_oid: updated.head_oid,
        sender: edit.sender.clone(),
    }))
}

/// Publish `check` on GitHub at the pull request's current head; a check
/// for an older head is not published.
pub fn publish_github_check(api_base: &str, token_env: &str, check: CheckRun) -> Result<()> {
    use vee_hosting::GitHostingProvider;
    let token = std::env::var(token_env).with_context(|| {
        format!("required credential environment variable {token_env} is not set")
    })?;
    let adapter = vee_hosting::github::GitHubAdapter::new(
        vee_hosting::github::GitHubConfig::new(api_base, token, String::new())
            .map_err(anyhow::Error::msg)?,
    )
    .map_err(anyhow::Error::msg)?;
    let snapshot = adapter
        .get_pull_request(&check.pull_request)
        .map_err(|error| anyhow::anyhow!("reading the pull request: {error}"))?;
    if snapshot.head_oid != check.snapshot_id {
        return Ok(());
    }
    adapter
        .publish_review(vee_hosting::ReviewPublication {
            pull_request: check.pull_request.clone(),
            expected_revision: snapshot.revision,
            check,
            threads: Vec::new(),
        })
        .map_err(|error| anyhow::anyhow!("publishing the self-review check: {error}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

    fn record(self_review: Option<SelfReview>) -> ReviewRecord {
        ReviewRecord {
            vee_version: Some(env!("CARGO_PKG_VERSION").into()),
            base_oid: None,
            reviewed_at: None,
            schema_version: 1,
            repository: "team/repo".into(),
            number: 9,
            head_oid: HEAD.into(),
            review_id: "r".into(),
            config_digest: "c".into(),
            standards_digest: None,
            files: Default::default(),
            findings: vec![],
            approvals: vec![],
            self_review,
            rounds: Vec::new(),
        }
    }

    fn edit(sender: &str) -> SummaryEdit {
        SummaryEdit {
            host: "github.com".into(),
            api_base: "https://api.github.com/".into(),
            repository: "team/repo".into(),
            number: 9,
            token_env: "GH_TOKEN".into(),
            comment_id: "1".into(),
            author: "ana".into(),
            sender: sender.into(),
            sender_is_bot: false,
        }
    }

    #[test]
    fn the_box_names_the_author_and_the_head_and_can_be_read_back() {
        let open = section(Some("ana"), HEAD, false);
        assert!(
            open.contains("- [ ] @ana: I read Vee's findings for `0123456`."),
            "{open}"
        );
        assert_eq!(ticked(&open, HEAD), Some(false));
        assert_eq!(ticked(&open, "other"), None, "a box for another head");
        let done = with_box(&open, HEAD, true);
        assert_eq!(ticked(&done, HEAD), Some(true));
        assert_eq!(with_box(&done, HEAD, false), open);
        assert!(section(None, HEAD, true).contains("- [x] Author:"));
    }

    #[test]
    fn only_the_author_confirms_and_anyone_elses_tick_is_put_back() {
        let ticked_body = section(Some("ana"), HEAD, true);
        let (outcome, body, updated) = decide(&ticked_body, &record(None), &edit("ANA"));
        assert_eq!(outcome, Outcome::Confirmed);
        assert_eq!(body, ticked_body);
        assert_eq!(
            updated.self_review,
            Some(SelfReview {
                head_oid: HEAD.into(),
                author: "ana".into()
            })
        );

        let (outcome, body, updated) = decide(&ticked_body, &record(None), &edit("mallory"));
        assert_eq!(outcome, Outcome::Restored);
        assert_eq!(ticked(&body, HEAD), Some(false));
        assert_eq!(updated.self_review, None);

        let mut bot = edit("ana");
        bot.sender_is_bot = true;
        assert_eq!(
            decide(&ticked_body, &record(None), &bot).0,
            Outcome::Restored
        );

        let confirmed = record(Some(SelfReview {
            head_oid: HEAD.into(),
            author: "ana".into(),
        }));
        let cleared = section(Some("ana"), HEAD, false);
        assert_eq!(
            decide(&cleared, &confirmed, &edit("ana")).0,
            Outcome::Withdrawn
        );
        // Someone else clearing the author's confirmation is put back too.
        let (outcome, body, _) = decide(&cleared, &confirmed, &edit("mallory"));
        assert_eq!(outcome, Outcome::Restored);
        assert_eq!(ticked(&body, HEAD), Some(true));
        assert_eq!(
            decide(&ticked_body, &confirmed, &edit("ana")).0,
            Outcome::Unchanged
        );
    }

    #[test]
    fn a_confirmation_counts_only_for_the_head_it_was_given_for() {
        let mut moved = record(Some(SelfReview {
            head_oid: "old".into(),
            author: "ana".into(),
        }));
        assert!(confirmation(&moved).is_none());
        moved.self_review.as_mut().unwrap().head_oid = HEAD.into();
        assert!(confirmation(&moved).is_some());
        let reference = edit("ana").pull_request();
        let pending = check_run(&reference, HEAD, None);
        assert_eq!(
            (pending.status, pending.conclusion),
            (CheckStatus::InProgress, None)
        );
        let done = check_run(&reference, HEAD, confirmation(&moved));
        assert_eq!(done.conclusion, Some(CheckConclusion::Success));
        assert_eq!(done.name, CHECK_NAME);
        assert_eq!(done.idempotency_key, pending.idempotency_key);
    }

    #[test]
    fn only_an_edit_of_a_box_on_a_pull_request_is_detected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("event.json");
        let write = |event: serde_json::Value| std::fs::write(&path, event.to_string()).unwrap();
        let env = |name: &str| -> Option<String> {
            match name {
                "GITHUB_ACTIONS" => Some("true".into()),
                "GITHUB_EVENT_NAME" => Some("issue_comment".into()),
                "GITHUB_EVENT_PATH" => Some(path.display().to_string()),
                "GITHUB_REPOSITORY" => Some("team/repo".into()),
                "GH_TOKEN" => Some("t".into()),
                _ => None,
            }
        };
        let event = |action: &str, body: &str| {
            serde_json::json!({
                "action": action,
                "issue": {"number": 9, "user": {"login": "ana"}, "pull_request": {}},
                "comment": {"id": 77, "body": body},
                "sender": {"login": "ana", "type": "User"},
            })
        };
        write(event("edited", &section(Some("ana"), HEAD, true)));
        let detected = detect_edit(&env).unwrap().unwrap();
        assert_eq!(
            (
                detected.number,
                detected.comment_id.as_str(),
                detected.author.as_str(),
                detected.sender.as_str()
            ),
            (9, "77", "ana", "ana")
        );
        write(event("created", &section(Some("ana"), HEAD, true)));
        assert!(detect_edit(&env).unwrap().is_none());
        write(event("edited", "no box here"));
        assert!(detect_edit(&env).unwrap().is_none());
    }
}
