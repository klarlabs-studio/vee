//! The view of the cross-repository pull request queue (ADR 0051).

use crate::view::{Cell, ToView, Tone, View};
use vee_application::triage::{Priority, TriageReport};

impl ToView for TriageReport {
    fn to_view(&self) -> View {
        let rows = self
            .items
            .iter()
            .map(|item| {
                let priority = match item.priority {
                    Priority::High => Cell::badge(Tone::Danger, "high"),
                    Priority::Medium => Cell::badge(Tone::Warning, "medium"),
                    Priority::Low => Cell::muted("low"),
                };
                let mut flags = Vec::new();
                if item.sla_breached {
                    flags.push("SLA breached");
                }
                if item.inactive {
                    flags.push("inactive");
                }
                vec![
                    priority,
                    Cell::id(format!("{}#{}", item.repository, item.number)),
                    Cell::plain(item.title.clone()),
                    Cell::plain(item.author.clone()),
                    Cell::plain(item.next_action_text.clone()),
                    Cell::plain(format!("{} h", item.age_hours)),
                    Cell::plain(item.gate.clone().unwrap_or_else(|| "-".into())),
                    Cell::plain(flags.join(", ")),
                ]
            })
            .collect();
        let breached = self.items.iter().filter(|item| item.sla_breached).count();
        let mut view = View::new()
            .title(
                format!(
                    "{} open pull request(s) in {} repositor{}",
                    self.items.len(),
                    self.repositories.len(),
                    if self.repositories.len() == 1 {
                        "y"
                    } else {
                        "ies"
                    }
                ),
                None,
            )
            .fields(vec![
                (
                    "Review SLA".into(),
                    Cell::plain(format!("{} h ({breached} breached)", self.sla_hours)),
                ),
                (
                    "Inactive after".into(),
                    Cell::plain(format!("{} h", self.stale_hours)),
                ),
            ])
            .table(
                &[
                    "Priority",
                    "Pull request",
                    "Title",
                    "Author",
                    "Next",
                    "Age",
                    "Gate",
                    "Flags",
                ],
                rows,
            );
        for limitation in &self.limitations {
            view = view.note(Tone::Warning, limitation.clone());
        }
        view
    }
}
