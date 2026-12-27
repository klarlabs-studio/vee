# ADR 0079: Ask about carried findings

- **Status:** Accepted (by the owner, 2026-12-24)
- **Date:** 2026-12-24
- **Amends:** [ADR 0036](0036-carry-findings-on-unchanged-hunks.md)

## Context

ADR 0036 carries an earlier finding on a file whose head changed when the
finding's hunk is the same, and keeps new findings in that hunk out. A
reviewer is never asked about the carried lines again.

On a pull request (#188) a finding pointed at a new enum value without a
case in `String()`. The next push added the case about 60 lines further
down the same file. The finding's hunk was unchanged, so the finding was
carried and its thread stayed open where every conversation must be
resolved. A fix need not touch the lines a finding points at.

Reviewing a changed file again whole would close that thread, but would
drop ADR 0036's gain: model output varies, so a real finding on untouched
lines could vanish by chance and its thread close as if fixed.

## Decision

**Asked in the same request.** When a changed file is sent with carried
findings, its entry lists them (`carried_findings`: id, line, category,
severity, rationale) with a note, and that request's output schema gains
`carried_verdicts`: for each, `present`, `fixed` or `unsure`, and for
`fixed` one line of the changed lines that fixes it, quoted exactly. No
extra model call is made. A request without carried findings is the same
as before, schema included.

**Dropped only when shown fixed.** Vee drops a carried finding, so its
thread closes, only when a reviewer answers `fixed` with a quote that Vee
finds itself in the new head of that file, on a line changed since the
earlier review, with substance: at least eight characters with a letter
or digit, found in the file fewer than three times. A `present` from any
reviewer outweighs it.

"Changed since the earlier review" means the changed lines outside the
carried hunks: a hunk that changed again is not carried, so all of its
lines count, its older lines included, not only the ones this push
touched.

**A bad answer costs only itself.** Vee reads `carried_verdicts` entry by
entry: an entry with an unknown word, an extra field or the wrong shape
counts as no answer, and the findings of the same output are kept.

**Kept otherwise.** No answer, `unsure`, `fixed` without a quote, a quote
that is not found, or one on lines not changed since: the finding stays
carried, as before. No carried finding is dropped because it was not
mentioned.

**Naming the fix.** A thread closed this way says so: it names the file,
the line and the quoted line that proved the fix, so a person can check
it at a glance and reopen the thread if it is wrong (#194). The quote is
the reviewer's untrusted text: at most 200 characters, in a code span it
cannot leave, mentioning no one. A thread closed for another reason keeps
the general text. The saved review records each such fix as
`carried_fixes`, with the finding, the line and the quote, so they can be
counted and checked later; the first ten are checked by hand, and if one
was closed wrongly, suggesting the closure while leaving the thread open
is proposed instead.

**Refined on 2026-12-27: the cause may be in another file
([#230](https://github.com/klarlabs-studio/vee/issues/230)).** A finding on
a file that did not change was repeated word for word after its cause was
fixed elsewhere. Now:

- A reviewer that gets any changed file is also asked about the carried
  findings on unchanged files of its scope (`carried_elsewhere`: the
  finding and at most 41 lines around it). The files are not sent again and
  no model call is added.
- The quote that shows a fix may be on a changed line of any file reviewed
  now, if the reviewer that quotes it was asked about the finding and was
  sent that line. All other rules stay.
- "Changed" is measured against the commit of the earlier review, so a line
  that was there already proves nothing. When the repository does not have
  that commit, as in a shallow clone or after an amended push, nobody is asked
  about other files and the finding stays; in its own file the rule above
  applies.
- Every output names the findings that were taken over, and says that a full
  review settles them.

**Refined on 2026-12-27: a removed line can prove a fix too ([#233](https://github.com/klarlabs-studio/vee/issues/233)).** A fix that only removes lines had no line to quote, so its finding stayed until a full review.

- A reviewer that is asked about carried findings is also sent the lines that were removed from its changed files since the earlier review, within the usual size limits.
- It may quote one of them as the fix. Vee accepts it only when it sent this line to this reviewer, the line stood in the earlier review's commit, and it stands in no changed file any more. White space and line breaks do not count, so a line that only moved or was wrapped proves nothing.
- A finding is still dropped only when a reviewer says it is fixed and a line proves it. Without the earlier commit nothing is sent, and the finding stays.

## Consequences

- A fix in a file that no reviewer of the finding's file gets, or that is no
  longer part of the change, is not seen by it. The finding then
  stays, and blocks if it did before, until its own lines change or a full
  review (`--full`). That is on purpose: a finding is dropped only when a
  reviewer says it is settled and a line proves it.
- The answer is model output about untrusted code; the quote check keeps
  a planted or invented answer from closing a thread with nothing
  changed, but a reviewer that wrongly says `fixed` about a real change
  can still close one.
- Focused review (Ollama) does not ask yet: its carried findings stay
  carried.
