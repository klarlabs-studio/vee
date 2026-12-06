# ADR 0062: End-to-end test generation in the repository's own framework

- **Status:** Accepted
- **Date:** 2026-12-06

## Context

`vee tests generate` drafts unit tests for a change. It is snapshot-bound,
checked in an isolated copy, saved as a proposal, and applied only on
explicit approval. Two things limit it for end-to-end tests:

- **No end-to-end tests.** Unit tests do not cover a user flow through the
  running application.
- **No new files outside unit-test paths.** A proposal may only touch
  unit-test paths, so a Maestro flow in `.maestro/checkout.yaml` would be
  refused.

Hosted reviewers now test flows end to end. Greptile's TREX, for example,
starts the pull request's application in a sandbox and uses it like a user
([TREX overview](https://www.greptile.com/docs/trex/overview)). Running the
application is a separate decision (ADR 0063). This ADR covers writing the
tests.

Vee must not pick a framework for the team. A suite in a second framework
is a suite nobody maintains.

## Framework evaluation

Usage of end-to-end tools, by professional respondents in the
[State of JavaScript 2024 testing survey](https://2024.stateofjs.com/en-US/libraries/testing):

| Tool | Used at work |
|---|---|
| Playwright | 3,674 |
| Cypress | 3,603 |
| Puppeteer | 1,865 |
| Selenium | 1,130 |
| WebdriverIO | 310 |

- **Playwright and Cypress are about even and lead.** They come first.
- **Selenium is used less in new JavaScript projects,** but it has the
  largest installed base across languages, often in Python and Java.
- **WebdriverIO is smaller,** but it is the common runner for Appium-based
  mobile suites.
- **Puppeteer is a browser automation library, not a test framework,** so
  Vee does not generate for it.

For mobile apps:
- Detox is the established runner for React Native.
- Maestro's YAML flows are what agent tooling increasingly writes: its MCP
  server's `run` tool executes flows, and the flows stay in the repository
  for CI ([Maestro MCP](https://docs.maestro.dev/get-started/maestro-mcp)).

**Supported in this release:** Playwright, Cypress, WebdriverIO, Selenium,
Detox and Maestro. All six come in the first release because detection is
cheap. If one has to be dropped, Playwright and Cypress cover most web
repositories.

## Decision

### The flags

`vee tests generate --e2e` drafts end-to-end tests for the user flows the
change affects, in the framework the repository already uses.
`--framework NAME` chooses one when the repository has several.

### Detection

Detection reads the review snapshot, never the working tree. It looks for
the evidence each framework leaves:

| Framework | Evidence |
|---|---|
| Playwright | `playwright.config.*`, or `@playwright/test` in a `package.json` |
| Cypress | `cypress.config.*` or `cypress.json` |
| WebdriverIO | `wdio.*conf.*` or `@wdio/cli` |
| Detox | `.detoxrc*` or `detox` |
| Maestro | flows in a `.maestro/` directory |
| Selenium | `selenium` in `package.json`, `requirements*.txt`, `pyproject.toml`, `pom.xml` or Gradle, plus existing tests that use it |

When Vee finds no framework, the command fails and names the frameworks it
looked for. When it finds several, it asks for `--framework`. When it finds
a framework that no test uses yet, such as Selenium named only as a
dependency, it refuses: it would not know where the tests go.

### Where tests may go

Each framework gets a set of directories its tests live in:
- Playwright's `testDir`;
- otherwise the framework's conventional directories that already hold
  files (`cypress/e2e`, `test/specs`, `e2e`, `tests`, `.maestro`);
- otherwise the first conventional directory.

For Selenium, the directories are those of existing tests that use it.

A generated patch may create or change only files under those directories
whose names end the way the framework's tests do (`.spec.ts`, `.cy.ts`,
`.yaml` and so on). `node_modules` and `..` are refused.

### What the drafting model sees

The model gets:
- the usual snapshot and impact context;
- the framework's configuration;
- up to three existing tests as examples, each capped at 6 KB.

It is told to follow their helpers, selectors and layout, and to leave out
flows it cannot reach from what it was shown. The repository's text is
untrusted data.

### Proposals

Proposals keep their contract:
- checked in an isolated copy;
- saved under `.vee/proposals/` with `end_to_end` recording the framework,
  its evidence and its directories;
- never applied or run by generation.

`vee tests apply` and `vee tests refine` detect the framework again from the
current snapshot before trusting a path. Editing the saved record therefore
cannot widen what a patch may touch.

## Consequences

- Teams get end-to-end tests in the framework they already run, through
  the same approval path as unit tests.
- Vee does not start the application or run the tests. The team's trusted
  verification profile (`vee tests run`) or its CI does. ADR 0063 proposes
  an advisory agent that drives the running application.
- Detection uses file names, manifests and a quoted `testDir`.
  Configurations computed in code fall back to the conventional
  directories.
- Without a `testDir`, Playwright looks for tests anywhere under the
  configuration's directory. Vee is deliberately narrower: it writes only
  under `tests` or `e2e`, so a patch cannot place a "test" beside the
  source.
