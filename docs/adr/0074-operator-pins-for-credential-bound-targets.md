# ADR 0074: Operator pins for credential-bound targets

- **Status:** Proposed
- **Date:** 2026-12-14

## Context

A repository's `.vee.yaml` names each provider's endpoint, and a pull
request can change it. ADR 0069 and ADR 0072 therefore send an Azure
credential only to the resource in `AZURE_OPENAI_ENDPOINT`, and a Vertex
AI token only to the project in `GOOGLE_CLOUD_PROJECT`. Both pins came
only from the environment.

Operators asked to set them the way they set the rest of Vee: on the
command line, in their own user config, and as GitHub Action inputs. Two
more targets are bound to a credential the same way:

- `OPENAI_API_KEY` is accepted for self-hosted OpenAI-compatible servers,
  so configuration validation does not bind it to a host. A `.vee.yaml`
  could name any server and receive the operator's OpenAI key.
- A Bedrock endpoint names its region. AWS credentials reach only the
  operator's own account whatever the region, but the region decides where
  the code under review is processed.

## Decision

- **Sources.** Each pin is read, in this order, from:
  1. a CLI flag: `--azure-openai-endpoint`, `--vertex-project`,
     `--vertex-project-number`, `--bedrock-region`, `--openai-endpoint`;
  2. the environment: `AZURE_OPENAI_ENDPOINT`, `GOOGLE_CLOUD_PROJECT`,
     `GOOGLE_CLOUD_PROJECT_NUMBER`, `VEE_BEDROCK_REGION`,
     `VEE_OPENAI_ENDPOINT`;
  3. `pins:` in the operator's user config (`$VEE_CONFIG`, else
     `~/.config/vee/config.yaml`; `%APPDATA%` on Windows), with the keys
     `azure_openai_endpoint`, `vertex_project`, `vertex_project_number`,
     `bedrock_region` and `openai_endpoint`.

  When `VEE_CONFIG` names a missing file, every review or request that
  depends on the pins is refused: an Azure, Vertex or `OPENAI_API_KEY`
  credential, or any Bedrock provider, since its region pin is optional. A
  mistyped path therefore never drops its pins without a word. Other
  providers still run, and `vee init` can still write the file. A user
  config Vee cannot check (for example, no permission) is an error. Without
  `VEE_CONFIG`, a missing default user config just sets no pins.

  The first source that sets a pin wins, for that pin alone. A flag is
  the most specific choice for one run, and the environment is how CI
  passes it; the user config is the machine's default. An empty value sets
  nothing.
- **The GitHub Action** has an input for each pin (`azure-openai-endpoint`,
  `vertex-project`, `vertex-project-number`, `bedrock-region`,
  `openai-endpoint`). An input sets the matching variable for the review
  step and overrides the job's value. The workflow file comes from the
  base branch for `pull_request_target`, so a pull request cannot change
  it.
- **Never from the repository.** `.vee.yaml` has no `pins` key and is
  rejected if it has one. Pins read from a user config inside the
  repository under review, for example `VEE_CONFIG` pointing into the
  checkout, are refused: the repository could set them.
- **Refused before any request.** When a review starts, each selected
  reviewer's provider is checked against the pins. A provider whose
  endpoint names a different target than the pin, or that needs a pin the
  operator has not set, fails the review before any provider is probed or
  called. The error names the provider, the target and where the pin came
  from (`--azure-openai-endpoint`, `AZURE_OPENAI_ENDPOINT` or
  `pins.azure_openai_endpoint in <path>`). The same check runs again as
  each request is sent, for every path that sends one.
- **One snapshot per review.** A review resolves the pins once, as it
  starts, checks them there, and sends every request with that snapshot.
  A user config that changes or appears while the review runs is not read.
  A request sent outside a review resolves the pins as it is sent and
  refuses them, too, when they come from a user config inside its working
  directory.
- **Checked against the credential that is sent.** The check at review
  start looks at the credential the request would carry, the first one in
  the provider's `env_allowlist` that is set, as the send path does. A
  provider that would send no credential needs no pin.
- **The pins:**
  - Azure: required for an Azure credential; same scheme, host and port
    (ADR 0069).
  - Vertex: required for a Vertex token; the project ID or number (ADR
    0072).
  - OpenAI: `OPENAI_API_KEY` goes to `https://api.openai.com` and to a
    loopback server without a pin. Any other server must be the one in
    the OpenAI pin, compared by scheme, host and port.
  - Bedrock: optional. When set, the endpoint's region must equal it.
    Unset, the configured region is used, as before.

## Consequences

- An operator can keep the pins in their user config instead of exporting
  variables in every shell, and pass them as Action inputs.
- **Breaking:** a `.vee.yaml` that sends `OPENAI_API_KEY` to a server
  other than `api.openai.com` or loopback now needs the operator to pin
  that server. Before 1.0, minor versions may change configuration
  contracts; the error says which pin to set.
- The pins guard the HTTP providers (`openai_compatible`, `bedrock`). A
  `cli` provider or an MCP server receives the variables its
  `env_allowlist` names and runs commands the configuration chose; ADR
  0066 refuses those in fork mode, and the pins do not extend to them.
- `vee init` writes the Azure resource, the Vertex project (its ID, else
  its number) and the Bedrock region from the same pins, in the same
  order, so the provider it writes is one a review accepts. The Action's
  `bedrock-region` input counts as the region. Without a Bedrock pin it uses `AWS_REGION`, as
  before.
