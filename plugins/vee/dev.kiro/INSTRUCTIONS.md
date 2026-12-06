# Vee

Vee reviews code changes with the model the team configured and decides,
deterministically, whether they may merge. It runs on this machine; the
repository's `.vee.yaml` names the reviewers and the policy.

## What it gives you

- MCP tools from `vee mcp serve`: `review_changes` reviews a scope and
  returns the gate, `list_findings` and `get_finding` show what blocks it,
  `get_analyzer_findings` shows a static analyzer's results, and
  `check_setup` says why a reviewer cannot run.
- Skills: `vee-local-review` to review before finishing, `vee-resolve-findings`
  to fix what blocks the gate, `vee-investigate-findings`,
  `vee-codebase-context`, `vee-standards` and
  `vee-requirement-traceability`.

## Where to start

In a repository with a `.vee.yaml`, review a finished change with
`review_changes` (or `vee review --working-tree --gate`) before saying it is
done. Without one, `vee init` sets Vee up. The gate is the stored decision:
a pass, a block, or incomplete, which is never a pass.
