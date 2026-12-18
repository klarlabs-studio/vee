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
- On a description, GitLab removes the commands it ran from the text and
  leaves the rest. A command the author could not run stays in the text.
  It runs when Vee saves the description.

Older GitLab versions searched every line, not only paragraphs.

## Decision

1. One guard, `vee_hosting::inert_quick_actions`, puts a zero-width space
   before every `/` that starts a line. It reads lines more broadly than
   GitLab does:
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
3. **GitLab adapter, a backstop.** Every note, discussion reply, note edit,
   approval note and description the GitLab adapter writes goes through
   the guard. This covers text that reaches the adapter by a path not
   listed above, such as a file path with a newline in it. In a
   description it also covers the author's own lines. Vee saves the
   description as Vee, so they would otherwise run with Vee's rights.
4. **Code blocks are neutralized too.** GitLab skips them, but where a
   block ends depends on parsing that hostile text can make Vee and GitLab
   disagree on: an unclosed fence, a `~~~` fence, indentation, or a fence
   inside a list. A zero-width space inside a model's code sample costs
   little: it is invisible, and only a line starting with `/` gets one.
5. **Vee's suggestion blocks are not touched.** A suggestion is code that
   a person applies, so it must stay exact. Vee writes its fence, longer
   than any backtick run inside, so the block cannot be closed early, and
   GitLab never searches it. The adapter guards only the thread's text
   before the suggestion.

## Consequences

- No text Vee posts on GitLab can merge, approve, close, assign or label
  as Vee, however the text spells the line.
- A model's code sample with a line starting with `/` (a path, a regular
  expression) carries an invisible zero-width space. Copied, that line
  has one extra character.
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
