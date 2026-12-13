# ADR 0067: Amazon Bedrock as a provider

- **Status:** Proposed
- **Date:** 2026-12-13

## Context

Vee's main promise is that no vendor sits between a team's code and its
model. Regulated teams, the customers that promise matters most to, are
often required to reach models through their cloud's gateway, under the
cloud's data agreement and audit trail. Before this ADR, Vee's API
providers were the OpenAI-compatible endpoints of OpenAI, Anthropic and
Google, with a static API key. The 2026-12-13 feature audit ranks the
missing Bedrock, Vertex AI and Azure OpenAI support fourth among the gaps
that lose evaluations. Bedrock is the first of the three.

Bedrock is not OpenAI-compatible. It authenticates with AWS Signature
Version 4 rather than a bearer token, and its Converse API has no JSON
schema response format.

## Decision

A provider of `kind: bedrock` calls the Converse API.

- **Endpoint.** `endpoint` is a regional runtime endpoint,
  `https://bedrock-runtime[-fips].<region>.amazonaws.com` (or
  `.amazonaws.com.cn`), with no path, port, query or credentials. The
  region is read from the host. Anything else is refused when the
  configuration loads, so a repository cannot send AWS credentials
  elsewhere. `egress` must be `network`, and offline mode refuses the
  provider.
- **Credentials.** `env_allowlist` holds `AWS_ACCESS_KEY_ID` and
  `AWS_SECRET_ACCESS_KEY`, optionally `AWS_SESSION_TOKEN`, and nothing
  else. In CI these come from `aws-actions/configure-aws-credentials` with
  the job's OIDC token, so no long-lived key is stored. Vee signs each
  request with Signature Version 4 itself. It uses `ring`, which Vee
  already depends on, and is tested against AWS's published test vectors.
  It adds no AWS SDK.
- **Structured output.** The findings schema is passed as the input schema
  of one tool, and the model is made to call it (`toolChoice: tool`). The
  tool call's input is the answer. Models without forced tool choice fail
  with a message that says so.
- **Output cap.** `max_output_tokens` is accepted for `bedrock` and sent
  as `inferenceConfig.maxTokens`. Without it, Bedrock applies the model's
  own default, which varies, so each answer's cost would not follow the
  configuration. `vee init` therefore writes 4,096, within the output limit
  of every model with forced tool choice; a 400 names the cap as a cause.
- **Partitions and proxies.** The endpoint may be in the China partition
  (`.amazonaws.com.cn`), and `vee init` picks that domain for `cn-`
  regions. Unlike the other HTTP adapters, Bedrock uses the operator's
  `HTTPS_PROXY` (and `NO_PROXY`), as AWS SDKs do, because corporate
  networks often reach AWS only that way. Only `http` or `https` proxy
  URLs are used, through a CONNECT tunnel, so TLS to AWS runs end to end.
  The proxy comes from the process environment, never from `.vee.yaml`.
- **Usage.** `inputTokens`, `outputTokens` and `totalTokens` are recorded
  like other providers' usage, so analytics and prices work unchanged.
- **Diagnostics.** Like the OpenAI-compatible adapter, Vee reports only
  the HTTP status of an error, never the body, which could echo the
  request.
- **Setup.** `vee init --provider bedrock --model <id>` writes the
  provider for this machine's `AWS_REGION` when AWS credentials are set.
  Like the API vendors, it needs a model, so `vee init` never picks it
  unasked. `vee doctor` checks the credentials are present without
  spending tokens. The Action accepts `provider: bedrock` without
  `api-key`.

## Consequences

- Teams on AWS can review with models under their AWS agreement, with
  short-lived credentials and their own CloudTrail record.
- Instance-metadata, container and profile-file credentials are not read.
  On a machine or runner without the environment variables, export them
  first, for example with `aws configure export-credentials --format env`.
  Reading them directly is a later change if asked for.
- Reviews of pull requests from forks (ADR 0066) refuse `kind: bedrock`:
  that mode accepts only HTTP providers whose endpoint the base
  configuration pins. This fails closed; widening it is a separate
  decision.
- `vee init --ci github --provider bedrock` is not offered yet. The guide
  shows the workflow, which needs an AWS role that only the team can
  create.
- Vertex AI (E5) and Azure OpenAI (E6) follow the same pattern: a kind per
  gateway, with the credential bound to the gateway's host.
