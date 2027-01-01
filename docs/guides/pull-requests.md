# Reviews on every pull request

Vee can review each pull request in your CI, on your runner, with your model
key, and publish a check and one thread per finding. Nothing is hosted by
Vee, and your code goes only to the model you choose
([ADR 0019](../adr/0019-reviews-on-pull-requests-run-in-the-teams-ci.md)).

## What local use and CI need

**Local use** — `vee init`, `vee review`, the `pre-push` hook from `vee hooks
install`, and the agent plugins — needs only a provider: a model CLI you are
logged in to, such as Codex or Claude Code, a local model, or a model key.
It never needs a GitHub token or any permission on the repository, and Vee
asks for none. `vee doctor` says whether the configured reviewers can run.

**CI** — `vee ci run` from the workflow `vee init --ci github` writes — needs:

- a model key as a repository secret, since CI has no interactive login;
- `checks: write` for the check, and `pull-requests: write` and
  `issues: write` for finding threads, the summary and labels;
- `contents: write` to resolve the thread of a fixed finding: GitHub lets a
  token resolve a review thread only with it. The generated review job has
  it, and its checkout keeps no credentials (`persist-credentials: false`),
  so no later step finds the token on disk; Vee passes the job's token to
  its own fetches from `origin` in their environment only. Without
  `contents: write` a fixed finding's thread stays open, and the job log and
  the check say so.

The workflow for pull requests from forks (`--forks`) keeps `contents: read`:
it runs with the base's secrets on text anyone can write, so fixed findings'
threads there stay open until someone resolves them.

## GitHub

1. In a repository with `.vee.yaml` (run `vee init` first), write the
   workflow:

   ```sh
   vee init --ci github --provider anthropic-api --model <model> --effort medium
   ```

   `--provider` is `anthropic-api`, `openai-api` or `gemini-api`; agent CLIs
   need an interactive login, which CI does not have. See
   [best results](best-results.md) for choosing a model and effort.
2. Add the model key as a repository secret, for example
   `ANTHROPIC_API_KEY`.
3. Commit `.github/workflows/vee.yml`. The next pull request gets a "Vee"
   check, and a thread on each finding on a changed line. A thread that says
   "Not blocking: this rests on …" names code its reviewer relied on that is
   not in the change's version of the file, or that Vee did not show it.

The workflow checks out the pull request's head with full history and uses
the Vee action at the release that wrote it. The action installs that
release, checking its checksum, sets up the provider and runs `vee ci run`
with the workflow's own `GITHUB_TOKEN`. Pull requests from forks are skipped,
because GitHub gives them no secrets. To review them too, see the next
section.

### Pull requests from forks

`vee init --ci github --forks` writes a workflow that reviews every pull
request, from forks too, on `pull_request_target`
([ADR 0066](../adr/0066-reviewing-pull-requests-from-forks.md)). That event
runs the base branch's workflow with the repository's secrets, so the
workflow and Vee make sure nothing from the pull request runs:

- **The checkout is exactly the base commit.** The workflow checks out
  `github.event.pull_request.base.sha` and fetches the pull request's
  commits (`refs/pull/N/head`) without checking them out. Vee refuses to
  run on any other commit (the head, the merge commit `refs/pull/N/merge`,
  a newer base), when a tracked file differs from the base, or when the
  base has no committed `.vee.yaml`. Otherwise a pull request could bring
  its own configuration, for example an endpoint that collects the model
  key.
- **Configuration comes from the base.** `.vee.yaml`, reviewer
  instructions, policy and standards come from the checkout, so a pull
  request cannot change how it is reviewed.
- **The change is read from Git objects.** The review covers the commits
  from the merge base to the head. The pull request's files are never
  written to disk.
- **Nothing from the pull request runs:**
  - Only `openai_compatible` and `ollama_native` reviewers may review. The
    Action's `anthropic-api`, `openai-api` and `gemini-api` are all
    `openai_compatible`.
  - Agent CLIs, `cli` providers and reviewers with MCP servers stop the run
    as a configuration error (exit 3).
  - Verification profiles do not run. A policy that requires them leaves the
    gate incomplete.
  - Language servers are not started, so impact analysis falls back to
    syntax and names.

- **Vee never approves.** Under `pull_request_target`, `--approve` and
  `--approval` are ignored, with a note. The author may be anyone, and the
  diff can steer the model towards a clean review.
- **Each review has a token budget.** Every reviewer sends one request
  (effort `low`, one sample, the whole change at once), whatever its
  `samples`, `min_effort` or `strategy` says. The review sends at most `--fork-input-tokens` input tokens in
  all (Action input `fork-input-tokens`, default 60,000), split evenly
  over the enabled reviewers as their `max_input_tokens`. The total is
  hard: a budget below 1,024 tokens per enabled reviewer stops the run
  (exit 3). A change that
  does not fit is not sent whole: the review is incomplete, the job fails,
  and nothing is published as a pass.
- **Outsiders wait for a maintainer, every time.** GitHub does not ask you
  to approve `pull_request_target` runs from first-time contributors.
  - Owners', members' and collaborators' pull requests are reviewed on
    every push.
  - Anyone else's are reviewed once each time a maintainer adds the
    `vee:review` label, which needs triage access. The job removes the
    label first, so a later push needs a new one.
  - Other labels start no review.
  - To gate every run on a person instead, put the job in a GitHub
    environment with required reviewers.
- **One review at a time.** A newer push or label cancels a review of the
  same pull request that is still running.
- **Only the default branch.** The job reviews pull requests into the
  repository's default branch, so a fork cannot target an older branch to
  pick that branch's configuration or workflow.
- **No description is drafted** under `pull_request_target`, since it
  would be one more model request outside the budget.

Comment commands that need the head (`review`, `explain`, `ask`, `fix`,
`steward`, `waive`) are still refused on forks.

Do not change this workflow's checkout `ref:`, and do not add build or
test steps to it. Either would run the contributor's code, or read their
configuration, with your secrets.

To add Vee to an existing workflow instead, check out the head with full
history and add the action:

```yaml
- uses: actions/checkout@v4
  with:
    ref: ${{ github.event.pull_request.head.sha }}
    fetch-depth: 0
- uses: klarlabs-studio/vee@v0.2.0-alpha.10
  with:
    provider: anthropic-api        # or openai-api, gemini-api
    model: <model>
    effort: medium                 # low, medium, high, or auto (by the change's risk)
    api-key: ${{ secrets.ANTHROPIC_API_KEY }}
    # approval: true               # also publish the approval verdict
```

The job needs `checks: write` and `pull-requests: write` permissions.
GitHub resolves a review thread only for a token that also has
`contents: write`, which the workflow `vee init --ci github` writes gives
the review job ([what local use and CI need](#what-local-use-and-ci-need)).
Without it, Vee still marks a fixed finding's comment as
resolved, leaves the thread open, and lists it under `resolution_refused`
in its output; the job log gets a warning, and the check's summary says how
many threads stayed open. A repository that requires resolved conversations
then blocks the pull request until someone resolves them. The action's outputs are `gate` (`pass`, `block` or `incomplete`) and
`review-id`; it runs on Linux and macOS runners.

### Amazon Bedrock

To review with a model on Amazon Bedrock, sign in to AWS with the
workflow's OIDC token and pass `provider: bedrock`
([ADR 0067](../adr/0067-amazon-bedrock-provider.md)). No API key is stored:

```yaml
permissions:
  id-token: write        # for the AWS role
  contents: read
  checks: write
  pull-requests: write
steps:
  - uses: actions/checkout@v4
    with:
      ref: ${{ github.event.pull_request.head.sha }}
      fetch-depth: 0
  - uses: aws-actions/configure-aws-credentials@v4
    with:
      role-to-assume: ${{ vars.VEE_AWS_ROLE_ARN }}
      aws-region: eu-central-1
  - uses: klarlabs-studio/vee@v0.2.0-alpha.10
    with:
      provider: bedrock
      model: eu.anthropic.claude-sonnet-4-5-20250929-v1:0   # a model ID or inference profile ID
```

The role needs `bedrock:InvokeModel` on the model or inference profile.
Vee calls the Converse API at
`https://bedrock-runtime.<region>.amazonaws.com` and signs each request
with the job's credentials. It sends them to no other host. The model must
support Converse tool use with a forced tool choice, as Anthropic Claude,
Amazon Nova and Mistral Large do: Vee asks for the findings as a tool's
input. On a machine, set `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` (and
`AWS_SESSION_TOKEN`), plus `AWS_REGION`, then run
`vee init --provider bedrock --model <model-id>`.

- **Output cap.** `providers.<id>.max_output_tokens` (1–131,072) caps each
  answer; Vee sends it as the Converse `maxTokens`. `vee init` writes
  4,096, which every supported model accepts; raise it for a model that
  allows more. A cap above the model's limit fails with a 400. Without a
  cap, Bedrock applies the model's own default, which varies by model.
- **China regions.** `cn-north-1` and `cn-northwest-1` use
  `https://bedrock-runtime.<region>.amazonaws.com.cn`; `vee init` picks it
  from `AWS_REGION`.
- **Proxies.** Behind a corporate proxy, set `HTTPS_PROXY` (an `http://` or
  `https://` URL) and, if needed, `NO_PROXY`. Vee tunnels to AWS through
  it, and TLS runs end to end. `HTTP_PROXY` is not used, and neither is
  any other proxy for other providers.
- **Not for forks.** Reviews of pull requests from forks
  (`pull_request_target`) refuse `kind: bedrock` and accept only HTTP
  providers whose endpoint the base configuration pins. Use a separate
  `openai_compatible` provider there.

### Google Vertex AI

To review with a model on Vertex AI, sign in to Google Cloud with the
workflow's OIDC token and pass the short-lived access token as `api-key`
([ADR 0068](../adr/0068-vertex-ai-through-its-openai-compatible-endpoint.md)):

```yaml
permissions:
  id-token: write        # for workload identity federation
  contents: read
  checks: write
  pull-requests: write
steps:
  - uses: actions/checkout@v4
    with:
      ref: ${{ github.event.pull_request.head.sha }}
      fetch-depth: 0
  - id: gcp
    uses: google-github-actions/auth@v2
    with:
      workload_identity_provider: ${{ vars.VEE_GCP_WORKLOAD_IDENTITY_PROVIDER }}
      service_account: ${{ vars.VEE_GCP_SERVICE_ACCOUNT }}
      token_format: access_token
  - uses: klarlabs-studio/vee@v0.2.0-alpha.10
    env:
      GOOGLE_CLOUD_LOCATION: europe-west4   # optional; default global
    with:
      provider: vertex-api
      model: google/gemini-2.5-pro
      api-key: ${{ steps.gcp.outputs.access_token }}
```

The service account needs `roles/aiplatform.user`. Vee calls Vertex AI's
OpenAI-compatible endpoint,
`https://<location>-aiplatform.googleapis.com/v1/projects/<project>/locations/<location>/endpoints/openapi/chat/completions`.
`google-github-actions/auth` exports `GOOGLE_CLOUD_PROJECT`. Vee forwards
`GOOGLE_VERTEX_ACCESS_TOKEN` only to such an endpoint, and only when its
`<project>` is the one in `GOOGLE_CLOUD_PROJECT`
([ADR 0072](../adr/0072-pin-vertex-ai-to-the-operators-project.md)). The
token can usually reach more projects than the one you review with, and a
pull request can change `.vee.yaml`, so the endpoint alone does not decide.
If the endpoint names the project by number, also set
`GOOGLE_CLOUD_PROJECT_NUMBER` to it; Vee cannot look up an ID's number
itself. The pin covers the HTTP endpoint; a `cli` provider or MCP server
that lists the token in its `env_allowlist` receives it from the
repository's configuration, which is why fork mode refuses those. On a machine, run
`export GOOGLE_VERTEX_ACCESS_TOKEN=$(gcloud auth print-access-token)` and
pin the project (`GOOGLE_CLOUD_PROJECT`, `--vertex-project` or
`pins.vertex_project`), then run
`vee init --provider vertex-api --model google/gemini-2.5-pro`. The token
lasts an hour.

**Reviews longer than an hour.** Set `VEE_VERTEX_TOKEN_FROM_GCLOUD=true`
and sign gcloud in instead of passing a token
([ADR 0071](../adr/0071-fresh-vertex-tokens-from-gcloud.md)). Vee then runs
`gcloud auth print-access-token` for its first Vertex request, and again
whenever a request is sent with a token 45 minutes old, including requests
that waited in the queue. gcloud keeps the credential and refreshes it;
it gets 30 seconds to answer. In a workflow:

```yaml
  - uses: google-github-actions/auth@v2
    with:
      workload_identity_provider: ${{ vars.VEE_GCP_WORKLOAD_IDENTITY_PROVIDER }}
      service_account: ${{ vars.VEE_GCP_SERVICE_ACCOUNT }}
  - uses: google-github-actions/setup-gcloud@v2
  - uses: klarlabs-studio/vee@v0.2.0-alpha.10
    env:
      VEE_VERTEX_TOKEN_FROM_GCLOUD: "true"
    with:
      provider: vertex-api
      model: google/gemini-2.5-pro
```

Give the service account only `roles/aiplatform.user`. The token's
`cloud-platform` scope then reaches nothing else, and Vee sends it only to
the Vertex endpoint.

### Azure OpenAI and Foundry

To review with a model deployment on Azure OpenAI or Microsoft Foundry,
pass the resource key, the deployment name and the resource endpoint
([ADR 0069](../adr/0069-azure-openai-through-the-v1-api.md)):

```yaml
- uses: klarlabs-studio/vee@v0.2.0-alpha.10
  env:
    AZURE_OPENAI_ENDPOINT: https://<resource>.openai.azure.com
  with:
    provider: azure-openai
    model: <deployment-name>
    api-key: ${{ secrets.AZURE_OPENAI_API_KEY }}
```

Vee calls the v1 API, `https://<resource>.openai.azure.com/openai/v1/chat/completions`.
`.services.ai.azure.com` and `.cognitiveservices.azure.com` resources work
too. The key goes in the `api-key` header, and only to the resource in
`AZURE_OPENAI_ENDPOINT`. That variable comes from the job's or machine's
environment, never from `.vee.yaml`. A provider whose endpoint names any
other resource gets no credential, even another `*.openai.azure.com` one,
because anyone can create such a resource. So set
`AZURE_OPENAI_ENDPOINT` wherever Vee runs with an Azure credential.
To use Microsoft Entra ID instead of a key, set `AZURE_OPENAI_ACCESS_TOKEN`
to a token for `https://cognitiveservices.azure.com`, for example from
`az account get-access-token --resource https://cognitiveservices.azure.com --query accessToken -o tsv`.
Vee sends it as a bearer token. On a machine, pin the resource
(`AZURE_OPENAI_ENDPOINT`, `--azure-openai-endpoint` or
`pins.azure_openai_endpoint`), set one of the two, then run
`vee init --provider azure-openai --model <deployment-name>`. The model
deployment must support structured outputs.

### Pinning where credentials go

A repository's `.vee.yaml` names each provider's endpoint, and a pull
request can change it. So the operator, not the repository, pins where a
credential may go
([ADR 0074](../adr/0074-operator-pins-for-credential-bound-targets.md)):

| Pin | Flag | Variable | User config | Action input |
|---|---|---|---|---|
| Azure OpenAI resource | `--azure-openai-endpoint` | `AZURE_OPENAI_ENDPOINT` | `pins.azure_openai_endpoint` | `azure-openai-endpoint` |
| Vertex AI project | `--vertex-project` | `GOOGLE_CLOUD_PROJECT` | `pins.vertex_project` | `vertex-project` |
| Vertex AI project number | `--vertex-project-number` | `GOOGLE_CLOUD_PROJECT_NUMBER` | `pins.vertex_project_number` | `vertex-project-number` |
| Bedrock region | `--bedrock-region` | `VEE_BEDROCK_REGION` | `pins.bedrock_region` | `bedrock-region` |
| `OPENAI_API_KEY` server | `--openai-endpoint` | `VEE_OPENAI_ENDPOINT` | `pins.openai_endpoint` | `openai-endpoint` |

A flag wins over the variable, and the variable over the user config.
An Action input sets the variable for the review. The Azure and Vertex
pins are required for their credentials. `OPENAI_API_KEY` goes to
`api.openai.com` and to loopback servers without a pin; any other server
needs the pin. The Bedrock pin is optional and keeps reviews in one region.

`.vee.yaml` cannot set pins. A review whose provider names another target
than the pin fails before any request, and says where the pin came from.
In the user config:

```yaml
version: 1
pins:
  azure_openai_endpoint: https://team.openai.azure.com
  vertex_project: team-prod
  bedrock_region: eu-central-1
```

Keep that file outside the repository: pins from a user config inside the
repository under review are refused.

The workflow `vee init --ci github` writes also answers commands in pull
request comments; see [Commands in comments](#commands-in-comments).

## GitLab

1. Write the pipeline file:

   ```sh
   vee init --ci gitlab --provider anthropic-api --model <model>
   ```

2. Include it from `.gitlab-ci.yml`:

   ```yaml
   include:
     - local: .gitlab/vee.gitlab-ci.yml
   ```

3. Add masked CI/CD variables:
   - the model key, for example `ANTHROPIC_API_KEY`;
   - `GL_TOKEN`, a project access token with the `api` and
     `write_repository` scopes. Vee posts as that token's user.

The written file includes Vee's template,
`integrations/gitlab/vee.gitlab-ci.yml`, at the release that wrote it, and
sets its variables:
- `VEE_VERSION`, `VEE_PROVIDER`, `VEE_MODEL` and `VEE_EFFORT`;
- `VEE_APPROVAL`, to also publish the approval verdict;
- `VEE_LABELS` and `VEE_APPROVE`, as on GitHub;
- `VEE_POLICY_PROFILE`.

The job runs in merge request pipelines, in the Vee container image of that
release, with full history. It publishes a commit status, discussions and a
summary note that carries the review record, so later pushes are reviewed
incrementally ([ADR 0030](../adr/0030-gitlab-parity.md)).

### Commands on GitLab

GitLab does not start pipelines for comments, but a webhook can:

1. Create a pipeline trigger token (Settings → CI/CD → Pipeline trigger
   tokens).
2. Add a project webhook for **Comments** events with the URL
   `https://<gitlab>/api/v4/projects/<project id>/ref/<default branch>/trigger/pipeline?token=<trigger token>`.

GitLab then starts the template's `vee-command` job with the comment in
`TRIGGER_PAYLOAD`. Anyone with the trigger token can start such a pipeline,
so Vee takes only the comment's IDs from the payload and reads the comment,
its author and its text back from the API before acting. `@vee fix` pushes
to the merge request's branch with `GL_TOKEN`.

### Quick actions in text Vee posts

GitLab runs a quick action such as `/merge` or `/approve` written on its
own line, as the note's author, which here is `GL_TOKEN`'s user. Vee posts
text it did not write: finding rationales, answers, fix summaries,
reasons people gave, the drafted description. So Vee puts a zero-width
space before every `/` that starts a line and is followed by a letter,
in any note, edit, reply or description it writes on GitLab, and the line
shows as text. This applies after list and quote markers, after any line
break, and in code blocks too. A suggested change is posted exactly as
written, or left out when GitLab could run one of its lines. The guard
also covers lines in your description that start with `/`, because Vee
saves the description as its own user
([ADR 0077](../adr/0077-text-vee-posts-runs-no-quick-action.md)).

## What `vee ci run` does

1. Reads the pull request from the CI environment.
2. Refuses to run unless the checkout is the pull request's head.
3. Runs the verification profiles the policy requires, such as security
   scanners, on the change. Install those tools on the runner first; a
   profile that cannot run leaves the review incomplete.
4. Reviews from the pull request's base with your `.vee.yaml` and policy.
5. Publishes the check and threads. A finding that moves to another line
   gets a new thread; a fixed finding's thread is resolved.
6. Posts a summary comment, or edits the one it posted before.
7. Exits 0 when the gate passes, 1 when it blocks and 2 when the review is
   incomplete, so the job's status is the gate.

With `--linked-context` (Action input `linked-context`, GitLab
`VEE_LINKED_CONTEXT`), Vee reads what the pull request's description links
to: `#12`, `owner/repo#12`, or a pull request, merge request or issue URL on
the same host, up to five. Reviewers get each one's title and description as
untrusted background, and the review records its reference and digest under
`linked_context` ([ADR 0050](../adr/0050-linked-pull-requests-as-review-context.md)).
It uses the same token as the rest of the run and never affects the gate.

With `--history-pull-requests <N>` (Action input `history-pull-requests`,
GitLab `VEE_HISTORY_PULL_REQUESTS`), Vee reads what people did with its
threads on the last N closed pull requests: a fix by merge time or a
thumbs-up accepts a finding, a dismissal or a thumbs-down rejects it. Each
new finding's thread then says how earlier findings in its category fared,
for example "History here: 1 of 4 earlier `style` findings people handled
were accepted (relevance: low)". The review records the counts under
`finding_history`. Relevance needs three handled findings, and it never
affects the gate. It costs a few API calls per closed pull request, so it is
off by default.

On GitHub and GitLab, a later push is reviewed incrementally
([ADR 0022](../adr/0022-incremental-review-after-a-push.md)). The summary
comment records what the last review covered. A changed file whose change is
the same as then is not sent to reviewers again, and its findings are
carried over. In a file the push changed, each hunk that is the same as
before keeps its findings, moved to where the hunk is now, and reviewers are
pointed at the other changed lines
([ADR 0036](../adr/0036-carry-findings-on-unchanged-hunks.md)). In the same
request reviewers are asked whether those findings are still there; one is
dropped, and its thread closed, only when a reviewer shows it fixed by
quoting a line the push changed in that file, which Vee checks
([ADR 0079](../adr/0079-ask-about-carried-findings.md)). Such a thread
names the file, the line and the quoted line that showed the fix, so a wrong
closure is easy to spot; reopen it then. A fix in
another file leaves the thread open for a person to resolve. The gate
still covers the whole change. A changed `.vee.yaml`,
reviewer instructions or provider version makes the next review a full one,
as does `--full`, `full-review: true` in the Action, or an `@vee review`
comment.

From the second reviewed push on, the summary says in one line what changed:
"Since `1a2b3c4`: 2 new finding(s), 1 fixed, 1 not raised again, 3 still
there." `--output json` has the same numbers as `since_last_review`
([ADR 0082](../adr/0082-what-changed-between-two-reviews.md)).

- *Fixed* means that a reviewer showed the fix and Vee found the line it
  quoted. *Not raised again* means that the finding is gone and nothing proves
  why. The next review may bring it back.
- Vee recognizes a finding by its category, its file and the text of the line it
  names. When one of these changes, for example because the line was edited, the
  same finding counts as one new and one not raised again. The numbers tell you
  where to look. They decide nothing: neither the gate nor an approval uses
  them.
- An incomplete review and a second review of the same commit have no such
  line.

Vee also keeps, in the hidden record of its summary comment, how many findings
were new in each review, and the file, function and category of those of medium
or lower severity. Anyone who can read the pull request can read this record, as
they can read the findings in it. On a public pull request it is public.

Every run says what it asked the model, in one line in the job log and at
the top of the check's summary, counts first, for example
`1 model run; 1 file reviewed now, 2 files carried over from review rev_… at 4c4bdd3`.
A file counts as reviewed when a reviewer received it, as full source or as
a bounded diff. Changed files no reviewer received are counted apart, as
excluded by the include and exclude rules or left out (the context limit, or
metadata only): `3 model runs; 2 files reviewed now, 1 not reviewed
(excluded)`. A run that asked nothing says so: `0 model runs; everything
carried over from review … at …`, or `0 model runs; nothing was sent to the
model: …` with what it was instead, so a passing check never reads as a
fresh review. `--output json` gives the same figures as `review_scope`.

Add `--approval` to also publish whether the change may be approved without
a person ([ADR 0015](../adr/0015-layered-approval-eligibility.md)).

Add `--describe` (Action input `describe`, GitLab `VEE_DESCRIBE`) to add a
walkthrough to Vee's summary comment
([ADR 0032](../adr/0032-pull-request-walkthrough.md)):
- the change's risk tier and the factors that raised it;
- its topics, from the changed paths: source, tests, docs, dependencies,
  ci, migrations and configuration;
- an estimated review time from the changed lines, at 300 lines an hour
  (the 200 to 400 lines an hour of the SmartBear/Cisco code review study),
  rounded to a bucket. A change over an hour suggests splitting it;
- a Mermaid graph from impact analysis of what the changed files reach.
  Solid edges were measured by parsing or a language server; dotted edges
  are heuristic, from name matches, packages or history;
- a description drafted by the first reviewer's model, folded away and
  marked as unverified. This is one more model call per review.

The walkthrough never affects the gate. When the summary would exceed the
host's comment limit, the description is dropped first, then the graph.

`--describe body` (Action input `describe: body`, GitLab
`VEE_DESCRIBE: body`) puts the drafted description in the pull request's own
description instead, on GitHub and GitLab
([ADR 0065](../adr/0065-the-drafted-description-on-the-pull-request.md)).
It is opt-in: `vee init --ci` does not turn it on. `--describe` alone, or
`comment`, keeps the description in Vee's summary.
- Vee writes only between its markers, `<!-- vee:description:start … -->`
  and `<!-- vee:description:end -->`, and adds the section after the
  author's text the first time. Text outside the markers is kept byte for
  byte.
- On each push Vee rewrites the section once. A run on the same head
  changes nothing and makes no model call.
- The title is set only when it is empty or a placeholder such as `WIP`
  or `Draft: Update`; a host's `Draft:` prefix is kept.
- To keep Vee out of one pull request's description, write
  `<!-- vee:description:off -->` anywhere in it. Vee also leaves the
  description alone when its markers are not one ordered pair.
- Linked context (`--linked-context`) reads only the author's text, never
  Vee's section.
- The drafted text follows the diff, which the author controls, so Vee
  makes it inert where the host would act on it. Without changing how it
  reads, Vee makes sure that:
  - `@` mentions notify nobody;
  - closing keywords (`Fixes #12`, `Closes group/project#3`) close nothing
    on merge;
  - a line starting with `/`, also after list or quote markers, is not a
    GitLab quick action
    ([ADR 0077](../adr/0077-text-vee-posts-runs-no-quick-action.md)).

  These hold however the text spells them with HTML character references,
  such as `&#99;loses #12` or `&commat;user`. To get there, Vee decodes
  the drafted text's character references, inside code spans too, so a
  model's `` `&amp;` `` shows as `` `&` ``. Like HTML, it decodes the legacy
  names `amp`, `lt`, `gt` and `quot` without a semicolon, a little more
  often than CommonMark does (`&amplifier` shows as `&lifier`).
- If the pull request gets a new head while Vee drafts, Vee leaves the
  description to the run for the new head.

Add `--policy-profile NAME` (Action input `policy-profile`) to gate with a
policy profile, such as the `security` and `regulated` profiles `vee init`
writes when it finds security scanners
([ADR 0029](../adr/0029-security-scanner-presets.md)). Under a policy with
`automatic_approval: false`, every change needs a person's approval.

On GitHub and GitLab, two more flags put Vee's verdict where the host's own tools use
it ([ADR 0024](../adr/0024-approval-and-risk-on-the-pull-request.md)). Both
have matching Action inputs, `labels` and `approve`.

- `--labels` keeps a `vee:gate:pass|block|incomplete` label, a
  `vee:risk:low|elevated|high` label and one `vee:topic:*` label per topic
  (`source`, `tests`, `docs`, `dependencies`, `ci`, `migrations`,
  `configuration`) on the pull request.
- `--approve` decides on every review whether the head is eligible for
  approval without a person, and records the verdict in Vee's summary
  comment.
  - With `approval.mode: observe`, the default, Vee approves nothing.
  - With `approval.mode: enforce`, Vee approves an eligible head. It
    withdraws its approval when a push or a later review makes it stale.
    For this to work, allow GitHub Actions to approve pull requests in the
    repository's Actions settings; branch protection decides whether the
    approval counts.

### Reuse a review made before the push

If you reviewed the change locally, CI can reuse that review instead of
paying for it again ([ADR 0043](../adr/0043-review-once-reuse-in-ci.md)).

1. Make a signing key once, and list its public key in `.vee.yaml` on the
   base branch:

   ```sh
   vee reviews keygen --private-key ~/.config/vee/review.key --public-key review.pub
   base64 < review.pub
   ```

   ```yaml
   review_signers:
     - id: alice-laptop
       public_key: <the base64 output>
   ```

2. Review the committed change, share the review, and push the note with
   the branch:

   ```sh
   vee review --base main
   vee reviews share <review-id> --private-key ~/.config/vee/review.key --key-id alice-laptop
   git push origin HEAD refs/notes/vee-reviews
   ```

`vee ci run` checks the signature against the base branch's
`review_signers`, so a pull request cannot add its own key. It then reuses
the findings on every file whose content is the same as in the signed
review, and asks the reviewers about the rest. CI still runs its required
verifications and decides the gate. The run's `reused_review` shows what
was reused.

Reuse needs the same effective configuration as CI: the same reviewers,
providers, models and provider versions. Any difference gets a full
review, with a warning.

### Bitbucket Pipelines

`vee init --ci bitbucket --provider anthropic-api --model <model>` writes
`bitbucket-pipelines.yml` with a `pull-requests` pipeline that reviews
every pull request on Bitbucket Cloud
([ADR 0070](../adr/0070-bitbucket-pipelines.md)). Define two secured
repository variables:
- the model key, for example `ANTHROPIC_API_KEY`;
- `BB_TOKEN`, a repository access token with **Repositories: Read** and
  **Pull requests: Read**. Per Atlassian's scope tables, a build status
  needs read access to the repository, and comments, resolving them and
  approving need read access to pull requests. Vee never pushes, merges or
  edits the pull request.

If the repository already has a `bitbucket-pipelines.yml`, `vee init`
refuses to overwrite it; copy the step into your `pull-requests` section
instead.

The step does the following:
1. Clones the full history.
2. Checks out the pull request's own head (`$BITBUCKET_COMMIT`), because
   Bitbucket builds the pull request merged into its destination.
3. Installs this version of Vee, checking its checksum.
4. Runs `vee ci run`.

`vee ci run` reads `BITBUCKET_PR_ID`, `BITBUCKET_REPO_FULL_NAME`,
`BITBUCKET_COMMIT` and `BITBUCKET_PR_DESTINATION_COMMIT`. It resolves the
destination's short hash in the clone, reviews the change from its base,
and publishes a build status and inline comments. The step's exit code is
the gate: 0 pass, 1 block, 2 incomplete.

For now, each push reviews the whole change. Comment commands, the
summary comment and its incremental record are GitHub and GitLab only.

**Who controls the review.** Bitbucket runs no `pull-requests` pipeline
for pull requests from forks, so outsiders' pull requests are not
reviewed here, and they never see the variables. For a branch in the
repository, both `bitbucket-pipelines.yml` and `.vee.yaml` come from the
pull request's branch. Anyone who can push a branch can therefore change
the reviewers, the policy or the step itself, and can read the secured
variables. This is Bitbucket's model for every pipeline, and the same as
`pull_request` on GitHub. So the review is a check on the change, not a
boundary against people with write access. Protect the destination
branch with a required build and a human approval.

`VEE_BITBUCKET_API_URL` points Vee at another Bitbucket API, for example a
proxy. It must use `https://`, except on this machine.

### Bitbucket, Azure DevOps and Gerrit

Azure DevOps and Gerrit have no `vee ci run` integration yet. On these
hosts and on Bitbucket,
`vee hosting publish --approval` gives Vee's own approval
([ADR 0041](../adr/0041-approval-on-bitbucket-azure-devops-and-gerrit.md)):

| Host | Vee's approval |
| --- | --- |
| Bitbucket Cloud | An approval from the token's account |
| Bitbucket Data Center | The token's user approves as a participant ([below](#bitbucket-data-center)) |
| Gitea and Forgejo | An `APPROVED` review at the checked head; withdrawn by dismissing it ([below](#gitea-and-forgejo)) |
| Azure DevOps | A reviewer vote of 10 ("approved") |
| Gerrit | A `Code-Review` vote at the highest value the account may give, so the project's access rules decide between +1 and +2 |

- In enforce mode, Vee approves an eligible head, keeps an approval that
  still holds, and withdraws one from a change that no longer qualifies.
  In observe mode, it withdraws any approval it gave and gives none.
- Each host refuses the approval when the pull request's head is no longer
  the reviewed one.
- `approval.require_owner_approval`, `approval.seats` and
  `approval.max_per_day` can't be evaluated on these hosts yet. When any is
  set, Vee approves nothing there and a person approves.
- These approvals carry no commit. A later push leaves them standing until
  Vee publishes again, unless the host resets approvals on a push:
  - **Bitbucket:** turn on resetting approvals when the source branch changes
    (on Data Center, the pull request setting that resets approvals when
    the source branch is modified);
  - **Azure DevOps:** turn on the branch policy that resets votes on new pushes;
  - **Gerrit:** don't copy `Code-Review` votes to new patch sets.
- Bitbucket and Azure DevOps still get the separate "Vee approval" check.
  On Gerrit, the vote's message carries the verdict.

Two more guards apply ([ADR 0026](../adr/0026-owner-guards-and-a-daily-limit-for-approvals.md)):

- `approval.never_owners: ["@acme/security"]` keeps every change to code
  those owners own, per `CODEOWNERS` on the base, for a person.
- `approval.max_per_day: 10` caps Vee's approvals in any 24 hours in enforce
  mode. Past the limit, an eligible head is left to a person.

With `approval.require_owner_approval: true`, Vee approves only once a code
owner has approved each changed file that has one
([ADR 0034](../adr/0034-owner-approval-before-vee-approves.md)). Vee's
approval then adds to the owners' approval and never replaces it.

- Owners come from `CODEOWNERS` on the base, so a change cannot edit its
  own owners.
- An `@user` owner counts when that person's latest review approves the
  current head.
- An `@org/team` owner counts when such an approver is a member of the
  team.
- Email owners cannot be matched to an approval, so their files always wait
  for a person.
- Bots and Vee's own approvals don't count. A push makes every earlier
  approval stale.

`approval.seats` asks for a number of people per path
([ADR 0058](../adr/0058-approval-seats-per-path.md)):

```yaml
approval:
  seats:
    - { paths: ["src/payments/**"], approvals: 2, from: ["@acme/payments"] }
    - { paths: ["**"], approvals: 1 }
```

Vee approves only once every rule a changed file matches has that many
people whose approval of the current head stands, counted as for owners
above. `from` limits who counts to those users and team members. Vee's
approval is the last one and never fills a seat.

On GitHub, add `pull_request_review` to the workflow's triggers, so Vee
looks again when an owner or a seat's approver approves. A re-run whose files haven't changed
carries the earlier findings and makes no model calls:

```yaml
on:
  pull_request:
  pull_request_review:
    types: [submitted, dismissed]
```

GitLab doesn't start a pipeline when someone approves; write `@vee review`
or re-run the pipeline.

`approval.conditions` sends a change to a person when a reviewer's model says
it does something you name
([ADR 0035](../adr/0035-natural-language-approval-conditions.md)):

```yaml
approval:
  conditions:
    - { id: auth_flow, when: changes the authentication flow }
    - { id: migration_without_rollback, when: adds a database migration without a rollback }
  condition_reviewer: correctness   # optional; the review's first reviewer by default
```

- **How it's checked.** `vee ci run --approve` asks the model once per
  change, stores the answer with the model and a digest of its output, and
  adds a `conditions` stage to the approval verdict. A condition that holds,
  or a missing answer, means a person approves.
- **Replay.** The answer is kept in Vee's record on the pull request, so a
  later run on the same head reads it instead of asking again. Rewording a
  condition asks again.
- **Locally.** `vee gate conditions --review ID` classifies a saved review,
  or shows the stored answer, and exits 1 when a condition holds.
- **Never the gate.** Conditions never pass or block the gate.
- **Not a security boundary.** The model reads the change, and a change can
  try to talk it out of a condition. Use `never_paths` and `never_owners`
  for what must always reach a person; conditions catch what paths can't
  name. `vee gate approval` outside CI cannot see the pull
request, so it reports owner approval as not yet checked.

Before switching to `enforce`, see how Vee's verdicts compared with what
people did ([ADR 0025](../adr/0025-observe-mode-for-approvals.md)):

```sh
GH_TOKEN=... vee ci approvals --repository OWNER/REPO
```

It reads the latest 100 closed pull requests and counts those with a head
Vee called eligible:

- merged at that head (agreement);
- merged at that head and reverted later;
- changed afterwards;
- sent back by a person;
- closed without merging.

Reverts are found in merged revert pull requests, the kind the hosts'
Revert buttons open, and in `git revert` commits on the checked-out branch
when you run it in a clone. Use a full clone (`fetch-depth: 0`) in CI so
the history is there
([ADR 0037](../adr/0037-detecting-reverted-merges.md)).

## Large pull requests

Vee sends one request per reviewer. Files that do not fit whole are sent as
a diff with 40 lines around each change. When even the diffs do not fit into
`review.max_context_bytes` (default 524288), some files are left out, the
review is incomplete, and nothing is published: Vee does not pass what it did
not see. The error names the limit and the files, and
the job stops before any model is asked, so it costs nothing. Then:

- **raise the limit**, if the model takes a request of that size (about one
  token for every three bytes):

  ```yaml
  review:
    max_context_bytes: 1048576
  ```

- **or split the pull request**, which also helps the people who read it;
- **or name files that need no review** in `review.exclude`, such as generated
  code.

## Pull requests with screenshots

Vee reviews text. A changed image inside the review scope cannot be read,
so it is listed in `unreviewed_paths`, and the gate is `incomplete`
([ADR 0010](../adr/0010-unreviewed-changes-leave-the-gate-incomplete.md)).
That is deliberate: Vee does not pass what it did not see.

When a team attaches screenshots as evidence for UI or release work, keep
them out of the code review scope, as narrowly as possible:

```yaml
review:
  include: ["**"]
  # One directory that holds only screenshots.
  exclude: ["docs/assets/screenshots/**"]
```

or, for a single file:

```yaml
review:
  exclude: ["docs/assets/copy-full-sha.jpg"]
```

- Name a directory that holds only images, or the exact files. A broad
  pattern such as `docs/**` or `**/*.png` also drops files reviewers
  should read, such as an SVG with script or a generated document.
- Source in the same pull request is still in scope, so a reviewer that
  cannot finish still leaves the gate `incomplete`.
- The screenshots stay in the pull request for people to look at; Vee
  only stops treating them as code it failed to read.

The test `a_screenshot_bearing_change_completes_with_a_narrow_exclude` in
`crates/vee-cli/tests/cli.rs` covers both cases: a source change with a
screenshot is `incomplete` by default, and passes with the narrow exclude.

## Triage across repositories

`vee triage` lists the open pull requests of one or more repositories as a
queue, read from the host with your token; nothing is stored and no service
runs ([ADR 0051](../adr/0051-pull-request-triage-without-a-server.md)):

```sh
vee triage --repository acme/api --repository acme/web --sla-hours 24
```

For each pull request it shows who acts next (the author is drafting, the
author has changes to make, the review must run again, ready to merge,
waiting on the reviewers asked, or needs a reviewer), a priority, its age,
and Vee's gate. A pull request is high priority when Vee's gate blocks or
its risk is high, and medium when its risk is elevated or it has waited
longer than `--sla-hours` (default 24) for a review by a person. One with no
update for `--stale-hours` (default 72) is marked inactive. Gate and risk
come from the `vee:gate:*` and `vee:risk:*` labels that `vee ci run
--labels` keeps. On GitLab pass `--provider gitlab --api-base
https://gitlab.example.com/api/v4/ --token-env GITLAB_TOKEN`. JSON follows
[triage-v1](../../schemas/triage-v1.schema.json); schedule it in CI to post
or store the queue.

## Analytics from pull requests

`vee analytics pull-requests --repository acme/api --repository acme/web`
reads the last 100 (`--limit`) closed pull requests of each repository and
counts how people acted on Vee's findings: accepted (fixed by merge time or
a thumbs-up), rejected (dismissed or a thumbs-down), the acted-on rate and
the accepted rate, each with its denominator. Rows are per repository;
`--by author` groups them by pull request author instead
([ADR 0052](../adr/0052-analytics-by-repository-and-author.md)). It is the
only analytics view that names people, it is opt-in on each run, and it
ranks no one: a rate says how Vee's findings fared on those pull requests,
not how good their author is. JSON follows
[pull-request-analytics-v1](../../schemas/pull-request-analytics-v1.schema.json).

### A weekly report

`--markdown FILE` also appends the report as Markdown to a file. Copy
[`integrations/github/vee-report.yml`](../../integrations/github/vee-report.yml)
to `.github/workflows/` to get the report by repository and by author in
the job summary every Monday, read with the workflow's token and without a
model call ([ADR 0060](../adr/0060-trace-export-and-scheduled-reports.md)).

## Traces in your observability stack

`vee telemetry export` turns the newest saved review (or `--review ID`)
into an OpenTelemetry trace: a `vee.review` span with the gate status and
finding counts, and a `vee.reviewer` span per reviewer with its status,
model, duration and token counts under the GenAI names
(`gen_ai.request.model`, `gen_ai.usage.input_tokens`,
`gen_ai.usage.output_tokens`). It sends the trace as OTLP/HTTP JSON to
`OTEL_EXPORTER_OTLP_TRACES_ENDPOINT`, or `OTEL_EXPORTER_OTLP_ENDPOINT` with
`/v1/traces`, with headers from `OTEL_EXPORTER_OTLP_HEADERS`; `--file PATH`
writes it instead. Run it after `vee review` or `vee ci run` in the same job:

```sh
export OTEL_EXPORTER_OTLP_ENDPOINT=https://otel.example.com:4318
export OTEL_EXPORTER_OTLP_HEADERS="x-api-key=$OTEL_KEY"
vee telemetry export
```

A trace holds counts, identifiers, models, statuses and durations, never
source, finding text or paths. Nothing is exported unless the command runs,
and offline mode allows only a file or a loopback collector. JSON output
follows [trace-export-v1](../../schemas/trace-export-v1.schema.json)
([ADR 0060](../adr/0060-trace-export-and-scheduled-reports.md)).

## Bitbucket Data Center

Vee talks to a Bitbucket Data Center (or Server) instance as the
`bitbucket-data-center` provider
([ADR 0047](../adr/0047-bitbucket-data-center.md)). It needs Data Center
8.9 or later.

1. Create an HTTP access token for the repository or project, or a
   personal access token for a bot user, with write access to the
   repository. Store it as `BITBUCKET_DC_TOKEN`.
2. Name the server. Vee sends the token only to a host named with
   `--host`/`--api-base` or listed in `VEE_HOSTING_HOSTS`:

   ```sh
   export VEE_HOSTING_HOSTS=git.example.com
   vee hosting publish --provider bitbucket-data-center --host git.example.com \
     --repository PROJ/service --number 42 --review <review-id> --approval
   ```

   The repository is `PROJECT/repo-slug`. A server on a non-standard
   port includes it in the host (`--host git.example.com:7990`). When the
   server runs under a context path, pass it:
   `--api-base https://example.com/bitbucket/`. HTTPS is required.
3. Optionally, set the provider and host in `.vee.yaml`:

   ```yaml
   hosting:
     provider: bitbucket-data-center
     host: git.example.com
   ```

A publication writes:

- a build status named "Vee" on the head commit: successful, failed, or
  unknown for a neutral result;
- one summary comment with the gate's reasons;
- an inline comment on each finding's added line.

Publishing again edits these comments rather than adding new ones. A fixed
finding's thread is resolved, and reopened if the finding returns. Vee only
touches comments its own user wrote.

`vee hosting pr-context` and `vee hosting pr-issues` read the pull request
and its comments the same way.

### Webhooks

Run `vee hosting webhook-serve --provider bitbucket-data-center --host
git.example.com --repository PROJ/service`, with the secret in
`VEE_BITBUCKET_DC_WEBHOOK_SECRET`. In the repository's webhook settings:

- set the URL to `https://<your-proxy>/api/webhooks/bitbucket-data-center`;
- set the same secret, so Data Center signs each request (`X-Hub-Signature`);
- choose the pull request events **Opened**, **Source branch updated** and
  **Modified**.

Vee reviews an opened pull request, a push to its source branch, and a
change of its target branch. It acknowledges other events without
reviewing.

## Author self-review

With `self_review: true` in `.vee.yaml`, Vee's summary on a GitHub pull
request ends with a box for the pull request's author
([ADR 0059](../adr/0059-author-self-review.md)):

> - [ ] @ana: I read Vee's findings for `abc1234`.

- Ticking it edits Vee's comment. The `vee-command` job (`issue_comment`
  with `types: [created, edited]`, as `vee init --ci github` writes it)
  checks that GitHub names the pull request's author as the editor, records
  the confirmation for that head, and turns the **Vee self-review** check
  green. Anyone else's tick is put back.
- A push asks again: the confirmation is for the head it was given on.
- Make **Vee self-review** a required check in branch protection to require
  it before merging.
- `approval.require_self_review: true` also makes Vee's own approval wait
  for it.

Self-review never changes the gate.

## Gitea and Forgejo

Vee talks to a Gitea (1.20 or later) or Forgejo server as the `gitea`
provider ([ADR 0056](../adr/0056-gitea-and-forgejo-hosting.md)).

1. Create an access token for a bot user with write access to the
   repository's issues, pull requests and commit statuses (scopes
   `write:repository` and `write:issue`, and `read:user`). Store it as
   `GITEA_TOKEN`.
2. Name the server. Vee sends the token only to a host named with
   `--host`/`--api-base` or listed in `VEE_HOSTING_HOSTS`:

   ```sh
   export VEE_HOSTING_HOSTS=git.example.com
   vee hosting publish --provider gitea --host git.example.com \
     --repository team/service --number 42 --review <review-id> --approval
   ```

   The repository is `owner/repo`. When the server runs under a context
   path, pass it: `--api-base https://example.com/gitea/`. HTTPS is
   required.
3. Optionally, set `provider: gitea` and the host under `hosting` in
   `.vee.yaml`.

A publication writes:

- a commit status named "Vee" on the head commit: success, failure, or
  warning for a neutral result;
- one summary comment with the gate's reasons;
- the new findings as inline comments, in one review.

Publishing again edits these comments rather than adding new ones. Gitea's
API cannot resolve a conversation, so a fixed finding's comment starts with
**Fixed** and the publication lists it under `resolution_refused`; resolve
it by hand. Vee only touches comments its own user wrote.

With `--approval`, Vee submits an approving review at the head it checked.
Withdrawing it dismisses that review, which Gitea allows only to repository
administrators; give the bot user that role, or Vee reports the refusal.

### Webhooks

Run `vee hosting webhook-serve --provider gitea --host git.example.com
--repository team/service`, with the secret in `VEE_GITEA_WEBHOOK_SECRET`.
Add a **Gitea** (or **Forgejo**) webhook to the repository:

- set the URL to `https://<your-proxy>/api/webhooks/gitea`, content type
  `application/json`;
- set the same secret, so the server signs each request
  (`X-Gitea-Signature` or `X-Forgejo-Signature`);
- trigger on **Pull Request** and **Pull Request Synchronized** events.

Vee reviews an opened or reopened pull request and a push to its branch. It
acknowledges other events without reviewing.

## Commands in comments

On GitHub, people with write access can talk to Vee in a pull request's
comments ([ADR 0020](../adr/0020-commands-in-pull-request-comments.md)).
Write the command on its own line:

| Command | What Vee does |
|---|---|
| `@vee review` | Reviews the pull request's head again and publishes the result. |
| `@vee status` | Replies with its findings on the pull request and the waivers and dismissals in effect. |
| `@vee explain` | Replies in the finding's thread with an explanation from the configured model. |
| `@vee ask <question>` | Answers a question about the pull request from the configured model ([ADR 0049](../adr/0049-questions-in-pull-request-comments.md)). In a thread on a line it reads the code there, and the finding in Vee's own threads; elsewhere it reads the pull request's diff, up to 32 KiB. The question goes to the model as untrusted data, the model gets no tools, and the answer never affects the gate. |
| `@vee fix all` | Fixes up to five open findings in turn, keeps each fix the review accepts, and pushes the kept fixes together ([ADR 0027](../adr/0027-fixing-every-open-finding.md)). |
| `@vee steward` | Runs the steward on the head ([ADR 0042](../adr/0042-the-steward.md)). It takes on a conflict with the base, failing required verifications, blocking findings, and review comments on lines from people with write access. It keeps each fix a new review accepts and pushes the kept fixes together. A conflict is resolved only when a required verification passes on the result. Each addressed comment gets a reply with the commit and how to undo it; whether the change does what was asked is for the commenter to judge. `steward.max_fixes` (default 5) bounds a run. |
| `@vee fix` | Asks the configured model for a fix to the finding's file, reviews the result, and pushes it as one commit only if the finding is gone and nothing new blocks ([ADR 0023](../adr/0023-fixes-from-pull-request-comments.md)). |
| `@vee dismiss <reason>` | Records the finding as a false positive and resolves its thread. A finding that blocks keeps blocking. Later reviews show the reviewer the finding and the reason as untrusted text, and hold back a medium or lower finding of the same category in the same function, on lines unchanged since the dismissal, while the dismissed line is still there unchanged; the summary lists each one held back with the dismissal it leans on. High and critical findings come back unless their exact finding was dismissed. A dismissal counts only for a finding that shares at least 30% of its wording with the dismissed one (`review.decision_same_wording`; 0 counts by the finding's identity alone): another problem at its place, or in that function, is shown unless its wording is that close. That is a test of wording, not of meaning: two different problems described alike can still be taken for one ([ADR 0080](../adr/0080-findings-that-name-the-same-cause-merge.md)). A waiver does too, except one on an analyzer's finding, which counts by identity alone. For one given before Vee stored the finding's text, Vee reads its own thread only if the thread was not changed since; otherwise the finding is reported again. |
| `@vee remember <guidance>` | Notes guidance for this repository's reviews, such as a convention the team follows. It changes no review: `vee rules candidates --pull-requests` lists it as a candidate, and it applies only once a person approves it with `vee rules approve`. In a finding's thread it takes the finding's category. |
| `@vee waive <days>d <reason>` | Waives the finding on the current head, for 1 to 90 days, and reviews again so the check shows the new verdict. |
| `@vee help` | Lists the commands. |

With `hosting.min_thread_confidence` set on the base branch, a finding of
medium or lower that does not block and is less confident than that opens no
thread; the summary lists and counts those instead. High and critical
findings always open a thread. Vee reads the value from the base commit,
never from the pull request.

When three reviews of a pull request each brought new findings of one category
in one function, the summary says once that the code may claim more than it can
hold, names the function and the reviews, and suggests narrowing what it
promises instead of adding another special case. Only findings of medium or
lower severity count. It changes no finding and no gate, and asks no model.
`hosting.narrow_claim_after_rounds` on the base branch sets the number of
reviews (2 to 50) or turns it off (0). A function is known by its name and
file, so two functions of one name in one file count as one. A pull request
so long that its record had to drop rounds gets no hint.

`vee review` and the pre-push hook say both for the branch you are on: what
changed since its last review, and the hint. They work it out from the reviews
saved on your machine and the branch's reflog, store nothing more and send
nothing ([ADR 0086](../adr/0086-say-when-findings-keep-landing-in-one-function.md)).

Write `explain`, `fix`, `dismiss` and `waive` as a reply in the finding's thread, or
name the finding anywhere: `@vee waive find_0123456789ab 7d accepted for the
hotfix`.

What Vee checks:

- **Write access.** Vee asks GitHub for the commenter's access to the
  repository each time. Comments from bots are ignored.
- **Code ownership for waivers.** When `CODEOWNERS` on the base branch
  assigns the finding's file, only those owners can waive it. To accept team
  owners, give the action a `github-token` that can read the organization's
  teams; the workflow's own token cannot, so Vee treats team owners as
  unconfirmed and refuses.
- **No forks for `review`, `explain`, `ask`, `fix` and `waive`.** These load the
  repository's configuration, which names programs Vee runs, so Vee refuses
  them on pull requests from forks. It fetches the head itself, after these
  checks.
- **The comment is data.** It selects one of these commands, and no part of
  it reaches the model.

A waiver applies to the head it was given on, like `vee waivers create`: a
new push needs a new waiver. Every later run reads the pull request again
and applies a dismissal or waiver only if its command is unedited and its
author still has the access it needs, so Vee's own replies grant nothing by
themselves.

On GitLab, commands run in a pipeline a Comments webhook triggers; see
[Commands on GitLab](#commands-on-gitlab).

## Suggested fixes

When a reviewer is sure of a small fix to the lines a finding points at, it
returns the replacement text with the finding, and the thread shows it as a
suggestion:

- On GitHub and GitLab it is a suggestion block that a person with write
  access can commit from the pull request page. Vee never commits it.
- On Azure DevOps, Bitbucket and Gerrit it is a diff in the comment, to copy
  by hand.

Vee checks a suggestion before posting it, and posts the finding without it
when the check fails. The replaced lines must all be on the new side of one
hunk of the pull request's diff, so they are lines the reviewer saw. The
replacement must change them and stay within 30 lines and 4 KiB. A
suggestion is not part of a finding's identity: a later run that suggests
something else, or nothing, updates the same thread.
