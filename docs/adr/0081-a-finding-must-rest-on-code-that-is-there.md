# ADR 0081: A finding blocks only on code that is there and was shown

- Status: Accepted by the owner, 2026-12-26, with two safeguards (points 4 and 5)
- Date: 2026-12-26
- Issue: #212
- Builds on: [ADR 0075](0075-findings-next-to-a-changed-line-anchor-to-it.md)

## Context

A review of Nox-HQ/nox#1481 blocked on a finding that was wrong. It said that a test "in the unchanged `core/analyzer_panic_test.go`" still calls a removed function. The same pull request removes that test.

Two things were missing:

- The request showed the file before and after the change, with an empty list of changed lines. The list names lines of the new version, and this file only lost lines, so it looked like a file the change does not touch.
- Vee checks that a finding's own line exists and is near a changed line (ADR 0075). It did not check the other code a finding rests on, here the call in the test.

## Decision

1. Every file in a request says what the change does to it: `added`, `changed`, `only_deletions`, `deleted`, `renamed`, `content_unchanged` (only another mode) or `not_changed` (there as context). It also names the lines the change removes, numbered in the old version. A file counts as renamed only when exactly one deleted file had the same content.
2. A reviewer lists the code outside its finding's own line in `cited_lines`: path, the line copied exactly, and `version: before` for a line of the old version.
3. Vee looks up each cited line. A citation does not hold when that version of the file has no such line, when there is no such file, or when the reviewer was not shown it. A finding that cites code does not block when none of its citations holds. It also does not block when the reviewer was shown nothing of the finding's own file.
4. **Safeguard: one wrong extra citation is not enough.** Vee cannot tell which of several cited lines a finding rests on. So a finding keeps blocking as long as one line it cites, other than its own, holds.
5. **Safeguard: nothing loses its weight unseen.** Every finding that does not block only for this reason is counted and named: in the review's JSON (`held_by_citations`), in the gate's reasons, which the check and the command line show, and directly under the verdict in the pull request summary. It stays in the review with its severity, and its thread says which line did not hold.
6. When several reports of one defect merge, one that may block is enough for it to block.

Vee compares lines, not the wording of the finding. White space does not count, a quote may be part of a line, and copied marks such as `+` or a line number are ignored, so a real finding does not stop blocking over how it was quoted.

## Limits

- The finding of nox#1481 does not block when the removed call is what it cites. Had the reviewer also cited another line that is there, it would still block, by point 4.
- A finding that names other code only in its text, without citing it, is judged as before. The prompt asks for the citation; Vee cannot force it.
- A finding about a wrongly removed line must cite it with `version: before`. Cited as `after`, the line is not found and the finding does not block. It stays visible.
- For a reviewer with its own MCP servers, and for a cached answer of a reviewer that read files itself, Vee does not know everything the reviewer saw. It then checks only that the line exists.
- The per-file strategy for local models does not cite: the step that writes its findings sees one file.

## Alternatives

- Look for words such as "unchanged" in the finding: depends on wording and language.
- Drop the finding: it may still be right, and a person should see it.
- Report the gate as incomplete, as for a finding off the changed lines: a wrong claim would still hold up the pull request.
