# ADR 0068: Vertex AI through its OpenAI-compatible endpoint

- **Status:** Proposed
- **Date:** 2026-12-13

## Context

Teams on Google Cloud are often required to reach models through Vertex
AI, under their Google Cloud agreement, audit logs and data residency. The
2026-12-13 feature audit ranks the missing cloud gateways (Bedrock, Vertex,
Azure OpenAI) fourth among the gaps that lose evaluations. ADR 0067 added
Bedrock.

Vertex AI authenticates with an OAuth access token rather than an API key.
Its native API differs per publisher. It also serves an OpenAI-compatible
Chat Completions endpoint, per project and location, which accepts a
bearer token and `response_format: json_schema` for Gemini models. Vee's
`openai_compatible` adapter already speaks that protocol.

Application Default Credentials take several forms: service-account keys,
external-account (workload identity) files and the metadata server. Each
needs its own token exchange, and a service-account key needs RS256
signing.

## Decision

- **No new provider kind.** An `openai_compatible` provider may forward
  `GOOGLE_VERTEX_ACCESS_TOKEN`, a short-lived access token, as its bearer
  token.
- **Bound to Vertex.** Vee forwards the token only to an endpoint of the
  form
  `https://[<location>-]aiplatform.googleapis.com/v1[beta1]/projects/<project>/locations/<location>/endpoints/openapi/chat/completions`,
  whose host and path name the same location, `global` having no host
  prefix. Any other host, path, port, query or credentials in the URL are
  refused when the configuration loads, like the existing vendor-key
  bindings.
- **Vee does not mint tokens.** In CI, `google-github-actions/auth` with
  workload identity federation and `token_format: access_token` gives one
  for the job. On a machine, `gcloud auth print-access-token` does. No
  long-lived key is stored.
- **Setup.** `vee init --provider vertex-api --model <model>` builds the
  endpoint from `GOOGLE_CLOUD_PROJECT` and `GOOGLE_CLOUD_LOCATION`
  (default `global`). It needs a model, so `vee init` never picks it
  unasked. The Action's `provider: vertex-api` takes the token as
  `api-key`.

## Consequences

- Teams on Google Cloud can review with Gemini models through Vertex AI,
  with short-lived credentials.
- Tokens last about an hour. That is enough for one CI review, but on a
  machine a new token is needed after it expires.
- Only models served on the OpenAI-compatible endpoint work. Anthropic
  models on Vertex use `rawPredict` and are not covered. Teams that want
  Claude can use Bedrock (ADR 0067) or the Anthropic API.
- Reading Application Default Credentials directly is a later change if
  asked for.
