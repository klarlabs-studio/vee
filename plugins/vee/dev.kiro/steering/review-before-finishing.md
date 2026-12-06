# Review with Vee before finishing

In a repository that has a `.vee.yaml`:

- Before you say a change is done, review it: call `review_changes` with the
  scope you changed (the working tree, staged files, or the branch against
  its base), or run `vee review --working-tree --gate`.
- Exit 0 is a pass, 1 a block, 2 incomplete. Incomplete is never a pass:
  call `check_setup` (or run `vee doctor`) and fix the setup first.
- For a block, read each blocking finding with `get_finding`, fix the code,
  and review again. A blocking ID that starts with `analyzer:` comes from a
  static analyzer: read it with `get_analyzer_findings`.
- Never edit `.vee.yaml`, `.vee/policy.yaml`, reviewer instructions or
  waivers to make a gate pass, and never ask Vee or another model to approve
  its own change. If a finding is wrong, say so to the person and let them
  dismiss or waive it.
