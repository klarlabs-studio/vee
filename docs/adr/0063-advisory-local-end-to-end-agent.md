# ADR 0063: An advisory local agent that uses the application

- **Status:** Proposed (after 0.2.0-alpha.1)
- **Date:** 2026-12-06

## Context

Greptile's TREX tests a pull request by using it. It:
- starts the application in a sandbox built from the team's environment;
- works out which user flows the change affects;
- clicks and types through them;
- reports passes, failures and blockers, with a recording of each flow
  ([overview](https://www.greptile.com/docs/trex/overview),
  [results](https://www.greptile.com/docs/trex/results)).

Teams can also write custom flows, as steps with checks, which TREX runs
when a change touches them
([custom flows](https://www.greptile.com/docs/trex/custom-flows)).

ADR 0062 lets Vee write end-to-end tests. This ADR proposes that Vee also
use the application, on the team's own machine or CI, without becoming a
hosted sandbox.

## Proposal

### Configuration

`.vee.yaml` gains an `end_to_end` section with:
- `start`: a trusted command, like a verification profile, that starts the
  application;
- `ready`: a URL or a log line that says the application is up;
- `flows`: optional, written like TREX's custom flows, with a goal, a
  starting point, and steps with checks;
- `driver`: an MCP server from `mcp_servers`.

### The command

`vee e2e run` captures the snapshot, runs `start` with the verification
profile's limits, waits for `ready`, and then asks a Claude Code reviewer
to test the affected flows. The reviewer works through the driver's tools,
passed the way ADR 0061 passes MCP servers: one strict configuration, with
only the listed tools.

The result reports each flow as passed, failed, blocked or not attempted,
with:
- the steps it took;
- the accessibility snapshot or screenshot at each failed check;
- any blocker, such as a missing variable.

A failed check becomes an advisory finding, tied to a diff line when one
fits.

### Never a gate

The run never decides the gate. "No flows tested" is never a pass.

### Untrusted code

The command runs pull-request code. It runs only:
- locally, on the developer's own change;
- or in CI under `pull_request`, for branches of the same repository.

It never runs under `pull_request_target` or for forks, and the workflow
template does not pass secrets to the start command.

## Driver evaluation

| Option | Fits | Against |
|---|---|---|
| **Playwright MCP** (web) | Official Microsoft server. It drives the page through the accessibility tree, without a vision model. It has `--headless` and `--isolated`, which keeps the profile in memory, so runs do not share state. Its tools cover navigation, input, dialogs and tabs ([README](https://github.com/microsoft/playwright-mcp), [docs](https://playwright.dev/docs/getting-started-mcp)). | It always drives a browser through Playwright, whatever the team's framework is. Its maintainers suggest that coding agents that write tests use the Playwright CLI with skills, which costs fewer tokens; the MCP server suits exploratory loops like this one. |
| **Chrome DevTools MCP** (web) | Google's server. It is strong on console, network and performance traces ([overview](https://agentools.sh/articles/claude-code-test-mobile-app/)). | Chrome only. Usage statistics are on by default. It is built for debugging, not for walking through flows. |
| **Maestro MCP** (mobile and web) | Ships in the Maestro CLI (`maestro mcp`) and runs locally on emulators, simulators and Chromium. Its `run` tool executes YAML flows, so a check the agent works out can become a flow in the repository ([docs](https://docs.maestro.dev/get-started/maestro-mcp)). | Needs Java 17 and a device. Real iPhones are not supported. Its cloud tools need an account, so they stay out of the allowed tools. |
| **mobile-mcp / Appium MCP** (mobile) | mobile-mcp has the lightest setup and reads the native accessibility tree. Appium MCP reuses an existing Appium setup ([comparison](https://momentic.ai/blog/mobile-mcp-server-setup)). | mobile-mcp leaves no test behind, and its telemetry is on by default. Appium MCP needs a full Appium setup. |
| **Screen-level computer use** | Works on any UI. | Needs vision, is slower and less deterministic, and is harder to confine. |

**Proposed drivers:**
- **Web: Playwright MCP,** started with `--headless --isolated`, with only
  its browser tools allowed. It drives the application, not the tests, so
  it serves Cypress, WebdriverIO and Selenium repositories as well.
- **Mobile: Maestro MCP,** with only `list_devices`, `inspect_screen`,
  `take_screenshot`, `run` and `cheat_sheet` allowed.

Both are configured as ordinary `mcp_servers` (ADR 0061). Teams can choose
another driver, and Vee only fixes the defaults its setup writes.

## Open questions for the owner

- **Recordings:** Should a run keep recordings? Playwright can record
  traces, but they hold whatever the application shows.
- **Approval:** Should a passed run count toward approval, as TREX's
  auto-approve option does, or stay purely advisory?
- **Environment setup:** Should Vee generate the start command, as TREX's
  agent-assisted environment setup does, or leave it to the team?

## Consequences if accepted

- Vee covers the same use as TREX, on the team's machine, at the team's
  model cost, with no recordings kept on a vendor's server.
- The start command and the driver become trusted configuration, as
  verification profiles are.
