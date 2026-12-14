# ADR 0072: Pin Vertex AI to the operator's project

- **Status:** Proposed
- **Date:** 2026-12-13

## Context

ADR 0068 forwards `GOOGLE_VERTEX_ACCESS_TOKEN` only to a Vertex AI
OpenAI-compatible endpoint,
`https://<location>-aiplatform.googleapis.com/v1/projects/<project>/locations/<location>/endpoints/openapi/chat/completions`.
Every such endpoint is on Google's own host, and the endpoint comes from
the repository's `.vee.yaml`, which a pull request can change. An access
token usually carries the service account's or the user's rights in more
than one project. A changed `.vee.yaml` could therefore spend the token in
a project the team did not choose: one billed to someone else, one whose
quota matters, or one an attacker can read request logs from.

ADR 0069 met the same problem for Azure by pinning the credential to the
resource in the operator's `AZURE_OPENAI_ENDPOINT`.

## Decision

- The Vertex token is sent only when the endpoint's `<project>` equals the
  operator's `GOOGLE_CLOUD_PROJECT`, compared exactly after trimming
  whitespace. `google-github-actions/auth` exports it in CI. On a machine,
  `vee init --provider vertex-api` already needs it.
- When `GOOGLE_CLOUD_PROJECT` is unset, or the endpoint names another
  project, or the endpoint is not a Vertex endpoint at all, the review
  fails before any request, with a message that names the variable. The
  token is never sent.
- The project ID is the pin. An endpoint may name the project by number
  instead; it matches only when the operator also sets
  `GOOGLE_CLOUD_PROJECT_NUMBER` to that number. Vee does not look the
  number up: that would be a call to Google with the same token, before
  the pin has decided the token may go anywhere. A mismatch names the
  endpoint's project, and for a number it names the variable.
- The Azure and Vertex pins are read together as the operator's pins,
  outside the repository, so later sources (configuration files, flags)
  can feed the same check.

## Consequences

- A pull request cannot move an HTTP review to another Google Cloud
  project.
- Scope: the pin guards the `openai_compatible` endpoint, the only HTTP
  path the token takes. A `cli` or agent-CLI provider, or an MCP server,
  whose `env_allowlist` lists `GOOGLE_VERTEX_ACCESS_TOKEN` receives the
  token as an environment variable and runs commands the repository
  configuration chose. That is the existing trust model for those
  providers outside fork mode (ADR 0066 refuses them for forks); the pin
  does not extend to them.
- The adapter no longer sends the token to a loopback server in tests;
  the bearer header is the same code path as an Entra token's.
