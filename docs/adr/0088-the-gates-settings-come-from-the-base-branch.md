# ADR 0088: The gate's settings come from the base branch

- **Status:** Accepted (2027-01-01, by the owner)
- **Date:** 2027-01-01

## Context

The settings that start programs, name hosts, pass variables or give a session tools are read from the trusted ref
(the base commit in `vee ci`, else `VEE_TRUSTED_BASE`, the operator's `trusted_base`, or `origin/HEAD`). The gate's
settings belong to the same rule: a change is judged by the settings of the branch it is merged into.

## Decision

Where the trusted ref has a `.vee.yaml`, the gate's settings are taken from it, together with what the change makes
stricter. A stricter value in the change applies at once; a looser one once it is merged.

| Settings | Stricter means |
|---|---|
| `policy`: blocking severities, required reviewers and verifications, floors, acceptance | both lists together |
| `policy.minimum_confidence` | the lower value |
| `policy.on_incomplete`, `on_unreviewed`, `automatic_approval` | `block`, `block`, `false` if either says so |
| `policy_profiles` | per profile as above; a profile only the change has also holds the base's `policy` |
| `review.include`, `exclude` | every file either side selects |
| `review.max_context_*` | the higher limit |
| A base reviewer | its whole definition from the base; enabled if either side says so, advisory only if both do, filters and own severities as above. Its threshold is resolved once the policy or profile is chosen: unset means that one's, and the result is never above the base's |
| `approval`, `self_review` | the guard that lets Vee approve less |
| `offline` | on if either side says so |
| `steward.agents`, `max_fixes` | `false`, the lower number |
| `hosting.provider`, `actor_login`, `username` | the base's: they say whose comments are Vee's own |
| `.vee/policy.yaml` | the base's committed file applies besides the local one |

- A base reviewer's instruction file is read at the trusted ref, not from the checkout.
- `review.max_standards_bytes`, `standards`, `finding_grouping` and `context` are the base's.
- A reviewer only the change adds is kept as written.
- The policies of a pack the base pins count besides those of a new pin. Its files on the trusted ref are checked
  against the pinned digest; if they are missing or differ, the review is incomplete.
- Every such difference is named in the output, with the ref the settings came from.
- **What the trusted ref has and cannot be read** (`.vee.yaml`, an instruction file, `.vee/policy.yaml`: Git fails, not
  UTF-8, a symbolic link) is said, and the review is incomplete. The checkout's text never takes its place. A file the
  ref does not have is another matter: the checkout applies as before.
- Each field of the configuration is decided in one place without a wildcard, so a new one does not build until
  somebody says whose value counts.

**Already held before this ADR:** providers with their models and limits, verification profiles, MCP servers, work items,
documentation, snapshot exploration, the two wording limits, the hosting host, API base and variables, each reviewer's
web search and MCP servers; `review_signers` and two hosting thresholds are read from the base commit where they are used.

**Rules documents.** Documents that tell a reviewer how to judge (`REVIEW.md`, `AGENTS.md`, rule folders, skills,
`review.standards`) are read from the change's base since [ADR 0028](0028-repository-standards-in-every-review.md). The output
now names one the change edits. A reviewer's `context_files` describe the code and stay the checkout's.

**A verification profile** is the base's, but what it runs is the checkout: the change's code and tests, as always.

**Without a trusted ref** (no `origin/HEAD` and no `trusted_base`, a first commit, a repository without a remote), or with
`trusted_base: working-tree`, or where the trusted ref has no `.vee.yaml`, the checkout's settings apply as before. The
first two are said in the output, as today. `vee ci` always has a base.

## How a repository notices

- A change that loosens a setting no longer gets the looser value before it is merged. The output names the setting and
  the ref.
- A change that edits a base reviewer's instructions is reviewed with the base's text. To try new instructions before
  merging, run with your own `trusted_base`.
- A repository without changes to these files gets the same result and the same configuration digest as before.

The changelog says so under a heading of its own.

## Open

Packs and the first change that brings in Vee are looked at again in a follow-up.

## Not part of this

`mode` ([#245](https://github.com/klarlabs-studio/vee/issues/245)) builds on this: it is one more setting of the gate.
