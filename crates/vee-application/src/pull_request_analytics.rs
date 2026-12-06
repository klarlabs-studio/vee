//! How people acted on Vee's findings on closed pull requests, by repository
//! or, when asked, by pull request author (ADR 0052).

use crate::pr_feedback::{PullRequestFeedback, Signal};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const PULL_REQUEST_ANALYTICS_SCHEMA_VERSION: u32 = 1;

/// What the rows are grouped by.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Grouping {
    Repository,
    /// Opt-in: names each pull request's author.
    Author,
}

/// One group's counts. Rates are `None` when their denominator is zero.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PullRequestAnalyticsRow {
    pub group: String,
    pub pull_requests: usize,
    pub pull_requests_with_findings: usize,
    pub findings: usize,
    pub accepted: usize,
    pub rejected: usize,
    /// Accepted and rejected over findings.
    pub acted_on_rate: Option<f64>,
    /// Accepted over accepted and rejected.
    pub accepted_rate: Option<f64>,
}

/// `pull-request-analytics-v1`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PullRequestAnalytics {
    pub schema_version: u32,
    pub generated_at: String,
    pub grouping: Grouping,
    pub repositories: Vec<String>,
    pub rows: Vec<PullRequestAnalyticsRow>,
    pub total: PullRequestAnalyticsRow,
    pub limitations: Vec<String>,
}

/// Rows for `feedback`, read per repository, grouped by `grouping`, in
/// group order, and the total over all of them.
pub fn aggregate(
    feedback: &[(String, PullRequestFeedback)],
    grouping: Grouping,
) -> (Vec<PullRequestAnalyticsRow>, PullRequestAnalyticsRow) {
    #[derive(Default)]
    struct Counts {
        pull_requests: usize,
        with_findings: usize,
        findings: usize,
        accepted: usize,
        rejected: usize,
    }
    let mut groups = BTreeMap::<String, Counts>::new();
    let mut total = Counts::default();
    for (repository, read) in feedback {
        // Each finding's undisputed outcome, by pull request.
        let mut outcomes = BTreeMap::<(u64, &str), (bool, bool)>::new();
        for label in &read.labels {
            let entry = outcomes
                .entry((label.pull_request.number, label.fingerprint.as_str()))
                .or_default();
            match label.signal {
                Signal::Fixed | Signal::ThumbsUp => entry.0 = true,
                Signal::Dismissed | Signal::ThumbsDown => entry.1 = true,
                Signal::Remembered => {}
            }
        }
        for pull in &read.pull_requests {
            let group = match grouping {
                Grouping::Repository => repository.clone(),
                Grouping::Author if pull.author.is_empty() => "(unknown)".to_owned(),
                Grouping::Author => pull.author.clone(),
            };
            let (accepted, rejected) = outcomes
                .iter()
                .filter(|((number, _), _)| *number == pull.number)
                .fold((0, 0), |(accepted, rejected), (_, outcome)| match outcome {
                    (true, false) => (accepted + 1, rejected),
                    (false, true) => (accepted, rejected + 1),
                    _ => (accepted, rejected),
                });
            for counts in [groups.entry(group).or_default(), &mut total] {
                counts.pull_requests += 1;
                counts.with_findings += usize::from(pull.vee_threads > 0);
                counts.findings += pull.vee_threads;
                counts.accepted += accepted;
                counts.rejected += rejected;
            }
        }
    }
    let row = |group: String, counts: &Counts| {
        let acted_on = counts.accepted + counts.rejected;
        PullRequestAnalyticsRow {
            group,
            pull_requests: counts.pull_requests,
            pull_requests_with_findings: counts.with_findings,
            findings: counts.findings,
            accepted: counts.accepted,
            rejected: counts.rejected,
            acted_on_rate: (counts.findings > 0).then(|| acted_on as f64 / counts.findings as f64),
            accepted_rate: (acted_on > 0).then(|| counts.accepted as f64 / acted_on as f64),
        }
    };
    (
        groups
            .iter()
            .map(|(group, counts)| row(group.clone(), counts))
            .collect(),
        row("total".to_owned(), &total),
    )
}

/// What `vee analytics pull-requests` reads.
pub struct PullRequestAnalyticsRequest {
    /// `github` or `gitlab`.
    pub provider: String,
    pub api_base: String,
    pub token_env: String,
    /// The account Vee publishes as, whose threads are counted.
    pub actor_login: String,
    pub repositories: Vec<String>,
    /// Closed pull requests read per repository, newest first.
    pub limit: usize,
    pub grouping: Grouping,
}

/// Read the repositories' closed pull requests now and count how people
/// acted on Vee's findings. A repository that cannot be read is named in
/// `limitations` instead of failing the report.
pub fn run(request: PullRequestAnalyticsRequest) -> anyhow::Result<PullRequestAnalytics> {
    if request.repositories.is_empty() {
        return Err(crate::failure::usage_failure(
            "name at least one --repository",
        ));
    }
    let api_base = if request.api_base.ends_with('/') {
        request.api_base.clone()
    } else {
        format!("{}/", request.api_base)
    };
    let api = url::Url::parse(&api_base).map_err(|_| {
        crate::failure::usage_failure(format!("the API base is not a URL: {api_base}"))
    })?;
    let host = match api.host_str() {
        Some("api.github.com") => "github.com".to_owned(),
        Some(host) => host.to_owned(),
        None => {
            return Err(crate::failure::usage_failure(format!(
                "the API base has no host: {api_base}"
            )))
        }
    };
    let provider = crate::hosting::conversation_provider(
        &request.provider,
        &api_base,
        &request.token_env,
        &request.actor_login,
    )?;
    let mut read = Vec::new();
    let mut limitations = vec![
        "Counts cover Vee's finding threads on closed pull requests. A rate describes how Vee's findings fared on those pull requests, not the people who wrote them.".to_owned(),
    ];
    for repository in &request.repositories {
        let reference = vee_hosting::RepositoryRef {
            host: host.clone(),
            full_name: repository.clone(),
        };
        match crate::pr_feedback::collect(
            &*provider,
            &reference,
            &request.actor_login,
            request.limit,
        ) {
            Ok(feedback) => read.push((repository.clone(), feedback)),
            Err(error) => limitations.push(format!("{repository}: {error:#}")),
        }
    }
    let (rows, total) = aggregate(&read, request.grouping);
    let now = crate::current_unix_time().map_err(anyhow::Error::msg)?;
    Ok(PullRequestAnalytics {
        schema_version: PULL_REQUEST_ANALYTICS_SCHEMA_VERSION,
        generated_at: crate::attestation::rfc3339_utc(now)?,
        grouping: request.grouping,
        repositories: request.repositories,
        rows,
        total,
        limitations,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pr_feedback::{PullRequestRead, WeakLabel};
    use vee_hosting::{PullRequestRef, RepositoryRef};

    fn label(repository: &str, number: u64, fingerprint: &str, signal: Signal) -> WeakLabel {
        WeakLabel {
            label_id: format!("{fingerprint}-{}", signal.as_str()),
            signal,
            label: signal.label(),
            category: "style".into(),
            fingerprint: fingerprint.into(),
            finding_id: fingerprint.into(),
            snapshot_id: "s".into(),
            pull_request: PullRequestRef {
                repository: RepositoryRef {
                    host: "github.com".into(),
                    full_name: repository.into(),
                },
                number,
            },
            thread_comment_id: fingerprint.into(),
            author: None,
            reason: String::new(),
        }
    }

    fn read(number: u64, author: &str, threads: usize) -> PullRequestRead {
        PullRequestRead {
            number,
            author: author.into(),
            merged: true,
            vee_threads: threads,
        }
    }

    fn feedback() -> Vec<(String, PullRequestFeedback)> {
        vec![
            (
                "acme/api".into(),
                PullRequestFeedback {
                    pull_requests_read: 3,
                    threads: Vec::new(),
                    pull_requests: vec![read(1, "ana", 3), read(2, "ben", 1), read(3, "ana", 0)],
                    labels: vec![
                        label("acme/api", 1, "a", Signal::Fixed),
                        label("acme/api", 1, "b", Signal::Dismissed),
                        // Disputed: both kinds of signal, so neither.
                        label("acme/api", 1, "c", Signal::ThumbsUp),
                        label("acme/api", 1, "c", Signal::ThumbsDown),
                        label("acme/api", 2, "d", Signal::ThumbsUp),
                    ],
                    remembered: vec![],
                },
            ),
            (
                "acme/web".into(),
                PullRequestFeedback {
                    pull_requests_read: 1,
                    threads: Vec::new(),
                    pull_requests: vec![read(7, "ana", 2)],
                    labels: vec![label("acme/web", 7, "e", Signal::Fixed)],
                    remembered: vec![],
                },
            ),
        ]
    }

    #[test]
    fn rows_count_findings_people_acted_on_per_repository() {
        let (rows, total) = aggregate(&feedback(), Grouping::Repository);
        let api = &rows[0];
        assert_eq!(api.group, "acme/api");
        assert_eq!(
            (
                api.pull_requests,
                api.pull_requests_with_findings,
                api.findings
            ),
            (3, 2, 4)
        );
        assert_eq!((api.accepted, api.rejected), (2, 1));
        assert_eq!(api.acted_on_rate, Some(0.75));
        assert_eq!(api.accepted_rate, Some(2.0 / 3.0));
        assert_eq!(rows[1].group, "acme/web");
        assert_eq!(
            (total.pull_requests, total.findings, total.accepted),
            (4, 6, 3)
        );
    }

    #[test]
    fn rows_by_author_name_each_pull_requests_author() {
        let (rows, _) = aggregate(&feedback(), Grouping::Author);
        let groups: Vec<(&str, usize, usize, usize)> = rows
            .iter()
            .map(|row| {
                (
                    row.group.as_str(),
                    row.pull_requests,
                    row.findings,
                    row.accepted,
                )
            })
            .collect();
        assert_eq!(groups, [("ana", 3, 5, 2), ("ben", 1, 1, 1)]);
    }

    #[test]
    fn a_group_without_findings_has_no_rates() {
        let only = vec![(
            "acme/empty".to_owned(),
            PullRequestFeedback {
                pull_requests_read: 1,
                threads: Vec::new(),
                pull_requests: vec![read(1, "ana", 0)],
                labels: vec![],
                remembered: vec![],
            },
        )];
        let (rows, _) = aggregate(&only, Grouping::Repository);
        assert_eq!(rows[0].acted_on_rate, None);
        assert_eq!(rows[0].accepted_rate, None);
    }
}
