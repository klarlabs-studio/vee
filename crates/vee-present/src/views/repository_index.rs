//! Views of the local cross-repository index (ADR 0053).

use crate::view::{Cell, ToView, Tone, View};
use vee_application::repository_index::{RepositoryIndex, SearchResult};

impl ToView for RepositoryIndex {
    fn to_view(&self) -> View {
        let rows = self
            .repositories
            .iter()
            .map(|repository| {
                vec![
                    Cell::strong(repository.id.clone()),
                    Cell::id(repository.head_oid.chars().take(12).collect::<String>()),
                    Cell::plain(repository.definitions.len().to_string()),
                    Cell::muted(repository.root.clone()),
                ]
            })
            .collect();
        let mut view = View::new()
            .title(
                format!("Indexed {} checkout(s)", self.repositories.len()),
                None,
            )
            .fields(vec![("Digest".into(), Cell::id(self.digest.clone()))])
            .table(&["Checkout", "Head", "Definitions", "Path"], rows);
        for limitation in &self.limitations {
            view = view.note(Tone::Info, limitation.clone());
        }
        view
    }
}

impl ToView for SearchResult {
    fn to_view(&self) -> View {
        let location = |repository: &str, path: &str, line: u32| {
            Cell::id(format!("{repository}:{path}:{line}"))
        };
        let mut view = View::new()
            .title(
                format!("`{}` across the indexed checkouts", self.name),
                None,
            )
            .section("Defined")
            .table(
                &["Where", "Kind"],
                self.definitions
                    .iter()
                    .map(|found| {
                        vec![
                            location(&found.repository, &found.path, found.line),
                            Cell::plain(found.detail.clone()),
                        ]
                    })
                    .collect(),
            )
            .section("Used")
            .table(
                &["Where", "Line"],
                self.references
                    .iter()
                    .map(|found| {
                        vec![
                            location(&found.repository, &found.path, found.line),
                            Cell::code(found.detail.clone()),
                        ]
                    })
                    .collect(),
            );
        if !self.stale_repositories.is_empty() {
            view = view.note(
                Tone::Warning,
                format!(
                    "Changed since indexing: {}. Run `vee repos index` again.",
                    self.stale_repositories.join(", ")
                ),
            );
        }
        for limitation in &self.limitations {
            view = view.note(Tone::Info, limitation.clone());
        }
        view
    }
}
