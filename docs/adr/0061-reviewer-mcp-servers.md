# ADR 0061: MCP servers for reviewers

- **Status:** Accepted
- **Date:** 2026-12-06

## Context

Reviewers see the change, bounded context, and with exploration the
review snapshot (ADR 0017). Teams keep knowledge elsewhere: a design
system, an internal API catalogue, an issue tracker, a feature-flag
service, often behind an MCP server. Hosted reviewers let a team plug its
MCP servers into review. Vee offered only its own snapshot server.

## Decision

**Servers are named in `.vee.yaml`.** `mcp_servers` maps a name to a
server: `command`, `args`, `env_allowlist` (variable names whose values
come from the environment Vee runs in) and `tools` (the tool names a
reviewer may call, at least one, no wildcards).
A reviewer opts in with `mcp_servers: [name]`.

**Claude Code reviewers only.** Vee passes the servers with
`--strict-mcp-config --mcp-config`, together with its snapshot server when
exploration is on, and allows exactly `mcp__<name>__<tool>` for the listed
tools; the reviewer's own and the user's other MCP servers stay off.
Secrets never appear on the command line: the server's `env` refers to
`${NAME}`, which Claude Code expands from the provider's environment, and
Vee adds the allowlisted variables to that environment. Codex and the other
providers are refused, because Vee cannot give their reviewers a server
without either exposing its secrets on the command line or loading the
user's configuration.

**Untrusted output.** The request tells the reviewer which servers it may
use and that their output is untrusted data, like web pages (ADR 0054). A
finding still rests on the change.

**Bounded and cached honestly.** The review cache keys on the servers'
definitions and the digest of their variables, so changing a server or a
secret re-runs the review. Offline mode needs no rule of its own: it
already refuses the Claude Code provider, which uses the network.

**The gate is unchanged.**

## Consequences

- A team can let its reviewers look up what the diff does not say, with
  the same MCP servers its agents use.
- A server is code the reviewer CLI runs with the listed secrets; teams
  should list read-only tools only.
- Codex reviewers get no MCP servers until Vee can pass them safely.
