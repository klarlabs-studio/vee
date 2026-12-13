# ADR 0069: Azure OpenAI through the v1 API

- **Status:** Proposed
- **Date:** 2026-12-13

## Context

Teams on Azure often must use models through Azure OpenAI or Microsoft
Foundry, under their Azure agreement. This is the last of the three cloud
gateways the 2026-12-13 feature audit asks for. ADR 0067 covers Bedrock
and ADR 0068 covers Vertex AI.

Azure's v1 API,
`https://<resource>.openai.azure.com/openai/v1/chat/completions`, speaks
OpenAI's Chat Completions protocol, including `json_schema` structured
outputs. It needs no `api-version` parameter, and `model` names the
deployment. It authenticates with a resource key in an `api-key` header,
or with a Microsoft Entra ID bearer token. The older deployment-scoped
URLs need an `api-version` query string, which Vee's endpoint rules
refuse.

## Decision

- **No new provider kind.** `openai_compatible` providers may forward one
  of two credentials:
  - `AZURE_OPENAI_API_KEY`, sent in the `api-key` header;
  - `AZURE_OPENAI_ACCESS_TOKEN`, an Entra ID token for
    `https://cognitiveservices.azure.com`, sent as a bearer token.
- **Bound to Azure.** Either credential goes only to a v1 chat endpoint
  of an Azure resource: `https://<resource>.openai.azure.com`,
  `.services.ai.azure.com` or `.cognitiveservices.azure.com`, with the
  exact path `/openai/v1/chat/completions` and no port, query or
  credentials. Anything else is refused when the configuration loads,
  like the other vendor-key bindings.
- **Bound to the operator's resource.** Azure's suffix is not enough:
  anyone can create `attacker.openai.azure.com`. A `.vee.yaml` the team
  does not control could otherwise send the code, and the key in its
  header, to someone else's resource. Examples are a same-repository
  pull request, or `vee review` in an untrusted clone. So, when it sends
  either credential, the adapter also requires the endpoint's scheme,
  host and port to match `AZURE_OPENAI_ENDPOINT` in Vee's own process
  environment, which the operator sets and a repository cannot. Without
  that variable, or with another resource in it, the request is refused
  before anything is sent.
- **Only the v1 API.** Deployment-scoped URLs with an `api-version`
  query are not accepted.
- **Setup.** `vee init --provider azure-openai --model <deployment>`
  builds the endpoint from `AZURE_OPENAI_ENDPOINT`. It forwards the key
  when one is set, and otherwise the token. It needs the deployment name,
  so `vee init` never picks it unasked. The Action's
  `provider: azure-openai` takes the key as `api-key`.

## Consequences

- Teams on Azure can review with their own deployments, under their
  Azure agreement and region.
- Vee does not obtain Entra tokens itself. They come from `az account
  get-access-token` or a workflow's `azure/login`, and last about an hour.
- Deployments whose model lacks structured outputs fail the review as
  incomplete, as with any OpenAI-compatible endpoint.
