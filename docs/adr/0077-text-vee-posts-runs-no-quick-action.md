# ADR 0077: Text Vee posts runs no quick action

- **Status:** Accepted
- **Date:** 2026-12-18
- **Extends:** [ADR 0065](0065-the-drafted-description-on-the-pull-request.md)

## Context

GitLab runs a quick action (`/merge`, `/approve`, `/assign_reviewer`,
`/close`) written on its own line of a note or a merge request
description. It runs as the note's author, which for text Vee posts is
Vee's token user. That user can usually approve, and often merge.

Vee posts much text it did not write:
- finding rationales, which are model output;
- answers to `@vee ask` and `@vee explain`, and fix summaries;
- reasons people gave when they dismissed or resolved a finding;
- error text;
- the drafted description in the summary comment's walkthrough;
- the description Vee rewrites, which includes the author's own text.

A diff, which the change's author controls, steers the model. Before this
change, only the drafted description guarded against a line-leading `/`
(ADR 0065). The comment path (`pr_commands::neutralize`) broke `@`
mentions and Vee's markers but left `/merge` live (issue #127). Finding
threads and the walkthrough guarded against nothing but markers.

How GitLab reads a note, from its source
(`lib/gitlab/quick_actions/extractor.rb` and
`lib/banzai/filter/quick_action_filter.rb`):
- `\r` is deleted first.
- Only top-level Markdown paragraphs whose rendered text starts with `/`
  are searched. Code blocks, block quotes, list items and HTML blocks are
  not.
- In those paragraphs, a raw line matching `^/<command>` runs, with the
  command name case-insensitive.
- A character reference (`&#47;merge`) never runs, because the match is on
  the raw text. It shows as `/merge`, though.
- On a description or a note, GitLab removes the commands it ran from the
  text and leaves the rest. A command the author could not run stays in
  the text. When someone saves the text again, current GitLab runs only
  commands that were not already in the earlier text
  (`execute_with_original_text`), so an author's leftover line does not
  run when Vee saves the description. Older versions ran it again, as the
  saving user.
- An edited note runs the quick actions that the edit added.

Older GitLab versions searched every line, not only paragraphs.

## Decision

1. One guard, `vee_hosting::inert_quick_actions`, puts a zero-width space
   before every `/` that starts a line and is followed by a letter. Every
   command name starts with one, so `//`, `/*` and `/1` stay as written,
   and code samples copy as they are. The guard reads lines more broadly
   than GitLab does:
   - after `\n`, `\r`, NEL, LINE SEPARATOR or PARAGRAPH SEPARATOR;
   - after leading whitespace, Unicode whitespace included;
   - after block-quote, list, task-list and ordered-list markers.

   Nothing is removed, and the text reads the same.
2. **Application layer, every host.** `posted_text::neutralize` decodes
   character references (as in #111), defuses Vee's markers, breaks `@`
   mentions, applies the guard, and makes references nested too deep
   inert. Text Vee did not write goes through it before it is posted:
   - `pr_commands` replies;
   - finding rationales and resolution reasons in threads;
   - the walkthrough's drafted title and body.

   The description sanitizer uses the same guard.
3. **GitLab adapter, every body it sends.** The guard runs inside the
   adapter's transports: `post_note` (replies, the summary, approval
   notes), discussion replies, `put_note` (edits, thread updates, the note
   on a moved finding's old discussion), `create_discussion` and the
   description update. Text cannot reach GitLab without passing it,
   whichever caller built the text. A file path, which the pull request's
   author chooses and which Git lets hold newlines, is one example. The
   note on a moved finding also shows the path with control characters
   escaped, in a code span no backtick in the name can close. Vee does not
   reject such a path: that would let anyone stop Vee from publishing a
   review by adding one file. In a description the guard also covers the
   author's own lines. Current GitLab would not run them again, but older
   versions would, as Vee.
4. **Code blocks are neutralized too.** GitLab skips them, but where a
   block ends depends on parsing that hostile text can make Vee and GitLab
   disagree on: an unclosed fence, a `~~~` fence, indentation, or a fence
   inside a list. A zero-width space inside a model's code sample costs
   little: it is invisible, and only a line starting with `/` gets one.
5. **A suggestion is posted exact or not at all.** A suggestion is code
   that a person applies, so the guard must not change it. When the guard
   would change a line of it, the adapter leaves the suggestion out and
   posts the thread without it. Otherwise the guard leaves it as it is.
   Nothing in a note is exempt from the guard. An earlier version of this
   decision exempted the suggestion block, on the grounds that its fence
   cannot be closed early. That holds for the suggestion alone, but the
   thread's text before it could open a block (`~~~`, `<pre>`, `<!--`, a
   longer fence) that swallowed the suggestion's opening fence. Then the
   suggestion's own text closed that block, and its remaining lines were
   read as top-level paragraphs.
6. **The thread's text leaves no block open.** Before the suggestion and
   Vee's markers are appended, `disarm_open_blocks` puts a zero-width space
   before any fence, `>>>` quote or HTML block (`<pre>`, `<script>`,
   `<style>`, `<textarea>`, `<!--`, `<?`, `<!X`, `<![CDATA[`) that is still
   open where the text ends. The suggestion then renders as a suggestion,
   and the markers stay hidden. This is for rendering only. Decision 5
   does not depend on it.

## Consequences

- Tests model GitLab: comrak parses the note as GitLab Flavored Markdown,
  only top-level paragraphs whose text starts with `/` are searched, and
  GitLab's line pattern is applied to their raw lines. The model checks
  every note the adapter sends, including the review's shapes that ran
  `/approve` before this change.

- No text Vee posts on GitLab can merge, approve, close, assign or label
  as Vee, however the text spells the line.
- A model's code sample with a line that starts with `/` and a letter (a
  path such as `/usr/bin`) carries an invisible zero-width space, which a
  copy keeps. A suggestion with such a line is left out on GitLab.
- Vee decodes character references in the text it did not write before
  it neutralizes it, inside code spans and blocks too. A model's
  `` `&amp;` `` then shows as `` `&` ``, and `@` in code (`@Override`,
  `@app.route`) carries a zero-width space after it. The text reads the
  same, but a copy of such code holds the extra character.
- An author's description line that starts with `/` and survived GitLab's
  own pass gets a zero-width space when Vee rewrites the description. It
  reads the same.
- GitHub, Gitea, Bitbucket, Azure DevOps and Gerrit run no commands
  written in comments. The application-layer guard still applies there,
  so bots that act on line-leading `/commands` in comments, such as Prow
  (`/approve`, `/lgtm`), do not act on Vee's text either. On GitHub the
  host's own risks are `@` mentions, which now break in finding threads
  too, and closing keywords, which act only in descriptions and commit
  messages (ADR 0065).

## Alternatives considered

- **Neutralize only GitLab's exact syntax** (raw `^/` in top-level
  paragraphs). It touches the least text, but it depends on GitLab's
  version and on parsing Markdown exactly as GitLab does.
- **Wrap posted model text in a code block.** It would stop quick actions
  but lose formatting, and hostile text can try to close the block.
- **Guard only in the GitLab adapter.** That covers GitLab by
  construction, but other hosts' bots and `@` mentions need the
  application-layer pass anyway, and so does decoding references before
  the guard.
