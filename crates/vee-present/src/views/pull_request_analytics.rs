//! The view of how people acted on Vee's findings on closed pull requests
//! (ADR 0052).

use crate::view::{Cell, ToView, Tone, View};
use vee_application::pull_request_analytics::{
    Grouping, PullRequestAnalytics, PullRequestAnalyticsRow,
};

fn rate(rate: Option<f64>, numerator: usize, denominator: usize) -> Cell {
    Cell::plain(match rate {
        Some(rate) => format!("{:.0}% ({numerator} of {denominator})", rate * 100.0),
        None => "n/a".into(),
    })
}

fn row(row: &PullRequestAnalyticsRow) -> Vec<Cell> {
    let acted_on = row.accepted + row.rejected;
    vec![
        Cell::strong(row.group.clone()),
        Cell::plain(row.pull_requests.to_string()),
        Cell::plain(row.findings.to_string()),
        rate(row.acted_on_rate, acted_on, row.findings),
        rate(row.accepted_rate, row.accepted, acted_on),
    ]
}

impl ToView for PullRequestAnalytics {
    fn to_view(&self) -> View {
        let group = match self.grouping {
            Grouping::Repository => "Repository",
            Grouping::Author => "Author",
        };
        let mut rows: Vec<Vec<Cell>> = self.rows.iter().map(row).collect();
        rows.push(row(&self.total));
        let mut view = View::new()
            .title(
                format!(
                    "Vee's findings on closed pull requests, by {}",
                    group.to_lowercase()
                ),
                None,
            )
            .table(
                &[group, "Pull requests", "Findings", "Acted on", "Accepted"],
                rows,
            );
        for limitation in &self.limitations {
            view = view.note(Tone::Info, limitation.clone());
        }
        view
    }
}
