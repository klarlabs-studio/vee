# ADR 0049: Questions in pull request comments

- **Status:** Accepted
- **Date:** 2026-12-05

## Context

Commands in pull request comments (ADR 0020) select one of a fixed set of
operations, and no part of the comment reaches a model. People reviewing a
change also ask questions about it: why a line changed, what calls a
function, whether a finding still holds after a fix. Hosted reviewers answer
such questions in the pull request; Vee's only answer is `@vee explain`, which
covers one published finding.

The steward (ADR 0042) already sends a person's review comment to a model as
untrusted data, when another person with write access asks for it.

## Decision

`@vee ask <question>` answers a question about the pull request in a reply.

- **Who may ask:** a person with write access, checked with the host on
  every use, as for every other command. Bots and Vee's own comments are
  ignored. Pull requests from forks are refused, as for `explain`, because
  Vee checks out the head to read its source.
- **What the model sees:** the question, marked untrusted, and source from
  the head that Vee chose:
  - in one of Vee's finding threads, the finding as Vee published it and
    the code around its line;
  - in another thread on a line, the code around that line;
  - elsewhere, the pull request's diff from its base to its head, capped
    at 32 KiB.
  The question cannot name files or commands for Vee to run; the model
  gets no tools.
- **Who answers:** the reviewer that answers `explain` and `fix`, through
  the provider the repository configured, so the question goes only to the
  model the team chose.
- **What the answer is:** a reply, labelled with the reviewer and model,
  that says it does not affect the gate. Its text is neutralised like any
  text Vee posts, so it cannot carry Vee's markers or mention people.
- **What it never does:** change the gate, a finding, a waiver or a label.

ADR 0020's rule that no comment reaches a model now has two exceptions:
the steward's review comments (ADR 0042) and `ask`.

## Consequences

- Reviewers can ask about the change where they read it, with the answer
  grounded in the head they are looking at.
- Each question costs one model run, paid by the team's own key.
- A question can try to steer the model. The model has no tools, the
  answer changes nothing in Vee, and it is posted as the model's answer,
  so the worst outcome is a wrong reply in the thread.
- Free conversation across several turns is not supported: each `ask`
  stands alone.
