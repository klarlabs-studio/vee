# ADR 0089: One setting for how strict Vee is

- **Status:** Accepted (2027-01-01), the decision; the points under "Chosen here" are proposed
- **Date:** 2027-01-01
- **Issue:** [#245](https://github.com/klarlabs-studio/vee/issues/245)
- **Builds on:** [ADR 0088](0088-the-gates-settings-come-from-the-base-branch.md), [ADR 0085](0085-severity-is-decided-from-facts.md)

## Context

How strict Vee is depends on `policy.block_severities`, `policy.minimum_confidence`, `policy.on_unreviewed`,
`policy.severity_floors` and named `policy_profiles`. A new user has to know all of them to answer one question: how strict
should Vee be here?

## Decision

One setting, `mode`, with three presets made from the settings that exist.

| | `advisory` | `regular` | `strict` |
|---|---|---|---|
| A finding stops the change | never | critical, high | critical, high, medium |
| A file nobody reviewed | reported | reported | stops the change |

- In `.vee.yaml`: `mode: regular`. For one run: `vee review --mode strict`.
- By folder: `modes: [{paths: ["payments/**"], mode: strict}]`.
- **A configuration without `mode` and `modes` behaves exactly as before**, and keeps its digests. `regular` is what
  `vee setup` writes for a new repository.
- **A mode never changes a finding's severity.** It decides only what follows from it.
- **The severity table (ADR 0085) is not configurable.** A `high` means the same everywhere, nobody can lower a finding by
  editing a table, and nobody has to fill in 21 fields. `severity_floors` stay: they raise, never lower.
- Everything else that can stop a change is not part of the mode: an incomplete review, required reviewers and
  verifications, analyzer results and acceptance checks work as before in every mode.

**Where the mode comes from.** It is a setting of the gate (ADR 0088): the base branch's and the change's both count, and
the stricter wins. So a change that adds or raises a mode is judged by it at once; one that lowers or removes it is judged
so once it is merged. A base without a mode counts with its own settings.

**The output** names the mode, per folder where it differs, and what another mode would have done:
`regular: passes; strict would stop on 2 findings`. No model is asked again: the modes differ only in the gate.

## Chosen here

1. **Written settings stay on top, and only add.** With a mode, a single setting that is written in the file is added where
   it is stricter; one that is not written takes the mode's value. So `mode: regular` with `block_severities: [medium]` also
   stops on medium, and `on_unreviewed: block` still blocks. A written `minimum_confidence` counts only if lower than 80.
2. **Confidence is the same in all modes: 80,** as today's default. "Stops on high" means a high finding Vee is at least
   80% sure of.
3. **A folder can only be stricter than `mode`.** Where several entries match, the strictest wins. A repository that wants
   one looser folder sets the looser `mode` and raises the others. A finding is judged by its file's mode; one without a
   file by the strictest mode of any changed file; a renamed file by the stricter of its two names.
   A file counts as renamed when its content is unchanged; one that is moved and edited is a new file.
4. **A policy profile is added on top of a mode** and can only make it stricter. Without a mode, profiles work as before.
5. **The protected policy can set the lowest mode.** A repository and a run can only be stricter than it. A run's `--mode`
   replaces the repository's `mode`, also downwards, as `--policy-profile` does today; folders still apply. A lowering one is
   named in the output (`mode lowered from strict to advisory for this run by --mode`), never approves by itself, and
   `vee ci` ignores it unless the base branch sets `ci_may_lower_mode`.
6. **No automatic approval through a lower mode.** A change that passes only because its mode does not stop on a finding
   that `regular` would stop on is left to a person. This and a lowered run are reasons of the approval document's
   `policy` stage, not stages of their own: `approval-eligibility-v1` names its stages, so a new name would make the
   document unreadable for a reader of that version, and a new version would do the same to every reader at once.

## Limits

- `strict` does not find more than the reviewer finds. It changes what stops a change, not what is looked for.
- A finding rated too low stays below the line of a mode: a `high` rated `medium` passes all but `strict`, one rated
  `low` passes every mode, unless the configuration itself stops on `low`. A floor by path is the remedy.
- Without a trusted ref the checkout's settings decide, as for every gate setting.
