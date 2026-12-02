# GitHub hosted acceptance: first run, 2026-12-01 to 2026-12-02

The first run of [the GitHub hosted acceptance runbook](github-hosted.md).
All six steps pass with the fixes listed below. The repository owner is
redacted as `<owner>`.

## Setup

- **Vee:** built from this branch, `vee 0.1.0`, release binary SHA-256
  `bee7fd70d99821cfba375d823850a0ac5a1c811261ef643d3d6dbe2c8ffd52cd`.
- **Repository:** `<owner>/vee-acceptance-github`, private, synthetic code only.
  Base `main` at `3f5f35c`.
- **GitHub App:** `kl-vee`, with Checks: read and write, Pull requests: read and
  write, and Metadata: read. No webhook. Installation tokens were minted per step
  and limited to the test repository.
- **Reviewer:** a deterministic command provider that reports one high-severity
  finding on the line containing `ACCEPTANCE_DEFECT`, and nothing otherwise.

## Results

| Step | Result | Evidence |
|---|---|---|
| 1. Publish a blocked review | Pass | PR #1, head `5f72b05`. Review `rev_8995ba87cf73_1796156756083294000`. Failed check `142971559713` at the head; one inline thread `PRRT_kwDOWCyLpM6-R6iZ` by `kl-vee[bot]` at `src/lib.rs:2`. |
| 2. Repeat the same publication | Pass | Identical receipt; still one Vee check and one comment. |
| 3. Resolve the finding | Pass | Fix at `268eb0d`: review `rev_ee866a3e9c66_1796157642965364000` passed, new check `142975632575` succeeded on the new head, and the step-1 review stayed readable. After `vee findings set-status find_98bcf599c5ea --status resolved` and a review at `7696681` (`rev_710a494bd543_1796197764557719000`), the comment was updated to "Resolved finding". Without Contents write, GitHub refused to resolve the thread; the publication succeeded and listed it under `resolution_refused`. |
| 4. Reject a stale review | Pass | Review saved at `268eb0d`, head advanced to `7696681`, publication refused: "reviewed head does not match the current pull request head". No check or comment on the new head. |
| 5. Permission diagnostics | Pass | PR #2. A token minted with Checks: read was refused with "GitHub authorization failed: Resource not accessible by integration; API requires checks=write". The token appeared in neither stdout, stderr nor `.vee/`. With full permissions, the same review published (check `142995409065`, one thread). |
| 6. Local-data independence | Pass | With no credentials set, `vee reviews list` listed the saved reviews and `vee reviews show` read the step-1 and step-3 reviews. |

## Faults found and fixed

The local fixtures had passed; the real host found these:

1. **No `User-Agent`.** GitHub refuses requests without one (403); Vee reported
   every publication as an authorization failure.
2. **The revision included the ETag.** GitHub's ETag for a pull request changes
   with any field, such as `mergeable`, so two reads of an unchanged pull request
   disagreed and every publication failed as stale. The revision is now the base
   and head commits.
3. **GraphQL names a bot without `[bot]`.** Vee never found the thread it had
   just created. The fixtures had used the REST form in GraphQL responses.
4. **Resolving a thread needs Contents write.** GitHub refuses
   `resolveReviewThread` for an App without it, and Vee failed the whole
   publication after posting the check and the comment. It now reports the
   thread under `resolution_refused` and finishes.
5. **GraphQL errors were reported only as a count.** They now carry GitHub's
   message.

## Not covered

- Thread resolution with Contents: read and write granted.
- A thread whose resolution was refused was not retried by a later
  publication. Since fixed: `vee hosting publish` keeps the thread in its
  ledger and tries again, and `vee ci run` reads Vee's open threads back from
  the pull request on every run.
- The webhook case.
