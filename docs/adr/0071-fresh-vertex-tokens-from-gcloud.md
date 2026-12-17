# ADR 0071: Fresh Vertex AI tokens from gcloud

- **Status:** Proposed
- **Date:** 2026-12-13

## Context

ADR 0068 reviews with Vertex AI using a pre-minted access token in
`GOOGLE_VERTEX_ACCESS_TOKEN`. Google access tokens last an hour by
default. A review that runs longer, such as a large change at high effort
or a slow model, fails partway with a 401. The review of #110 asked for a
refresh.

Vee could refresh tokens itself from Application Default Credentials.
That means three credential types (authorized user, service account key,
and external account for workload identity federation), each with its own
token exchange. Getting them right is a project of its own, and it would
put long-lived credentials in Vee's reach. gcloud already does all of
this, and teams that use Vertex AI usually have it:
`google-github-actions/setup-gcloud` on GitHub, or a signed-in developer
machine.

## Decision

- **Opt-in.** With `VEE_VERTEX_TOKEN_FROM_GCLOUD=true` in Vee's own
  environment, `GOOGLE_VERTEX_ACCESS_TOKEN` comes from
  `gcloud auth print-access-token`, not from the environment. Only the
  operator can set the variable: `.vee.yaml` cannot set environment
  variables.
- **Reuse for 45 minutes, checked when each request is sent.** Vee holds
  the minted token and asks gcloud again once it is 45 minutes old. That
  is well inside the hour, so a request that starts near the limit still
  finishes. gcloud refreshes its own credential.
  - A review prepares all of its requests (every reviewer and sample)
    before it sends any, and they then wait for a worker. The token
    prepared with a request is therefore replaced with the held token at
    the moment the request is sent, minted again if needed. Otherwise a
    request queued past the hour would carry the token minted at the
    start, and get a 401.
  - A mint that fails at send time fails that request with gcloud's
    (redacted) reason; it does not send the old token.
  - The send-time mint runs only after the endpoint has passed the
    operator's pins (ADR 0072). An endpoint in another project is refused
    before gcloud runs, so a repository's endpoint cannot make Vee mint.
- **Bounded.** gcloud gets 30 seconds. It runs under the lock every
  request waits on, so a gcloud that hangs (a credential helper waiting
  for input, a metadata-server probe off Google Cloud) is killed and the
  request fails, rather than stalling the review. The kill ends the whole
  process tree: gcloud runs in its own process group on Unix, and on
  Windows Vee runs the system's `taskkill /T /F`, because `gcloud.cmd`
  starts Python as a child of `cmd.exe` and killing `cmd.exe` alone would
  leave Python, and the thread reading its output, running.
- **Same binding.** The token is still forwarded only through a provider's
  `env_allowlist`, and only to a Vertex endpoint (ADR 0068).
- **Failures are explicit.** If gcloud cannot be run, fails or prints
  something that is not a token, Vee warns and sends no token. The request
  then fails with Vertex's 401, not with a stale token. gcloud's error
  output is dropped, because it can name accounts or paths.
- **Setup.** `vee init --provider vertex-api` accepts the opt-in in place
  of a token. The Action skips `api-key` for Vertex when the step sets the
  variable.

## Consequences

- Reviews of any length work wherever gcloud is signed in.
- Vee runs `gcloud` from `PATH` (`gcloud.cmd` on Windows, where the
  launcher is a batch file). In CI, `PATH` is the operator's, like the
  provider CLIs Vee already runs.
- Without the opt-in, nothing changes: a pre-minted token still lasts an
  hour.
- Minting without gcloud, from Application Default Credentials directly,
  stays possible later if teams ask for it.
