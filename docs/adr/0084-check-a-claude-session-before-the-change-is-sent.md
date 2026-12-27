# ADR 0084: Check a Claude session before the change is sent

- Status: Accepted by the owner, 2026-12-27
- Date: 2026-12-27

## Context

A `claude_cli` reviewer runs on the login of a Claude account. Started without care, such a session brings the account along: connectors, plugins, skills, hooks, settings, `CLAUDE.md`, memory and an output style, and it keeps a transcript. A hook gets the whole prompt, which here is the change under review. Vee looked at what a session had loaded only after the change was sent.

## Decision

**1. Nothing of the account.** Vee starts `claude` in an empty folder with `--restricted`, `--disable-slash-commands`, `--strict-mcp-config`, `--no-session-persistence`, hooks turned off, and only the tools and MCP servers its configuration names.

**2. One process, one session, two messages.** The first message is a fixed text that holds nothing of the repository. Vee checks the start report of this process, asks it once more for its MCP servers, and only then writes the change into the same input.

**3. The check.** No tools, servers, plugins, skills, commands, agents, output style or memory beyond Claude Code's own and Vee's configuration, and no hook that runs. A missing list or session ID counts as a refusal. The refusal names what was loaded and says that the change was not sent.

**4. The second start report counts too.** Another session, something new, or no report at all: the answer is not used.

## Consequences

- Each review with a Claude login makes one extra short call. `vee ci` does the same; there is no exception.
- Claude Code's own agents are turned off with `CLAUDE_AGENT_SDK_DISABLE_BUILTIN_AGENTS`, and any agent still listed is a refusal. At first Vee knew them by name; a new one then stopped every review ([#224](https://github.com/klarlabs-studio/vee/issues/224)), and an agent of the repository with such a name would have passed. An unknown agent is not harmless without the agent tool: measured with 2.1.358, one set as the session's main agent has its text in the prompt, and the start report does not say so.
- `vee doctor` cannot know whether a session will pass: Claude Code prints its start report only with a paid request. It says that this was not checked; `vee doctor --live` checks it. With Claude Code that is two paid requests, the start check and a sample; every other provider that a usable reviewer names gets one ([#229](https://github.com/klarlabs-studio/vee/issues/229)).
- What is loaded only after the change was sent is found after the fact. The change is then with the model provider, which gets it anyway; the answer is thrown away.
- Settings an administrator installs for the whole machine still apply. Their hooks are seen; their `CLAUDE.md` is not.
- That nothing of the account gets into a session was measured with the real program, 2.1.358, against a server of our own. **That Vee withholds the change when something is loaded is shown with a stand-in for the program only.**

## Alternatives

- **Check one start and review in the next.** A clean start says nothing about the next one.
- **Only turn everything off.** Nothing would tell when a switch stops working.
