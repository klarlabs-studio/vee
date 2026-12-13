//! Reviewing pull requests from forks (ADR 0066): configuration from the
//! base, the change from Git objects, and nothing from the change executed.

use std::sync::atomic::{AtomicBool, Ordering};
use vee_core::{ProviderKind, RepositoryConfig};

/// Set once a process starts reviewing a change it must not execute. It is
/// never cleared: a `vee ci run` process reviews one pull request.
static UNTRUSTED_CHANGE: AtomicBool = AtomicBool::new(false);

/// From now on, start no tool that could load the change's code, such as a
/// language server that reads its project configuration.
pub fn forbid_executing_the_change() {
    UNTRUSTED_CHANGE.store(true, Ordering::SeqCst);
}

/// Whether language servers may be started on the repository.
pub(crate) fn language_servers_allowed() -> bool {
    !UNTRUSTED_CHANGE.load(Ordering::SeqCst)
}

/// Refuse a configuration that would run anything the change controls, or
/// hand it to a model with tools: only HTTP providers may review, and no
/// reviewer may use MCP servers.
pub fn check_configuration(config: &RepositoryConfig) -> Result<(), String> {
    let mut refused = Vec::new();
    for (id, reviewer) in config.reviewers.iter().filter(|(_, r)| r.enabled) {
        match config.providers.get(&reviewer.provider).map(|p| p.kind) {
            Some(ProviderKind::OpenAiCompatible | ProviderKind::OllamaNative) => {}
            Some(_) => refused.push(format!(
                "reviewer `{id}` uses provider `{}`, which runs a program; only openai_compatible and ollama_native providers review pull requests from forks",
                reviewer.provider
            )),
            None => refused.push(format!(
                "reviewer `{id}` names provider `{}`, which is not configured",
                reviewer.provider
            )),
        }
        if !reviewer.mcp_servers.is_empty() {
            refused.push(format!(
                "reviewer `{id}` uses MCP servers, which are not started for pull requests from forks"
            ));
        }
    }
    if refused.is_empty() {
        Ok(())
    } else {
        Err(refused.join("; "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(yaml: &str) -> RepositoryConfig {
        serde_yaml::from_str(yaml).unwrap()
    }

    #[test]
    fn only_http_providers_without_tools_may_review_a_fork() {
        let http = "version: 1\nproviders:\n  api: { kind: openai_compatible, endpoint: 'https://api.example.com/v1/chat/completions', model: m }\nreviewers:\n  correctness: { provider: api, instructions_file: r.md }\n";
        assert_eq!(check_configuration(&config(http)), Ok(()));

        let cli = "version: 1\nproviders:\n  agent: { kind: claude_cli, executable: claude }\n  script: { kind: cli, executable: ./review.sh }\nreviewers:\n  a: { provider: agent, instructions_file: r.md }\n  b: { provider: script, instructions_file: r.md }\n  off: { provider: script, instructions_file: r.md, enabled: false }\n";
        let refused = check_configuration(&config(cli)).unwrap_err();
        assert!(refused.contains("reviewer `a`") && refused.contains("reviewer `b`"));
        assert!(!refused.contains("reviewer `off`"), "{refused}");

        let tools = format!("{http}  tools: {{ provider: api, instructions_file: r.md, mcp_servers: [docs] }}\nmcp_servers:\n  docs: {{ command: docs-server, tools: [search] }}\n");
        assert!(check_configuration(&config(&tools))
            .unwrap_err()
            .contains("MCP servers"));
    }
}
