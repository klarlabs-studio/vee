# Changelog

All notable changes to Vee are recorded here. Vee follows
[Semantic Versioning](https://semver.org/); before 1.0, minor versions may
change configuration and output contracts.

## Unreleased

### One setting for how strict Vee is

- `mode: advisory`, `regular` or `strict` in `.vee.yaml`, stricter ones per folder with `modes`, and `--mode` for one run
  ([ADR 0089](docs/adr/0089-one-setting-for-how-strict-vee-is.md)). `advisory` stops on no finding, `regular` on high and
  critical ones, `strict` also on medium ones and on a file nobody reviewed. Single settings only add to a mode. A
  configuration without one behaves as before; `vee setup` writes `mode: regular`.
- The gate says which mode applied, what another would have stopped on, and which high or critical findings only their
  confidence let through. A pass that only a mode below `regular`, or a lowering `--mode`, gives is never approved without
  a person, and `vee ci` ignores a lowering `--mode` unless the base branch sets `ci_may_lower_mode`.

### Added

- `vee clean` says whether exactly this version was reviewed and nothing is left (exit 0, 1 or 2), from the saved reviews
  ([#231](https://github.com/klarlabs-studio/vee/issues/231), [ADR 0087](docs/adr/0087-review-until-clean.md)).

### The gate's settings come from the base branch

- Where the trusted ref has a `.vee.yaml`, the gate's settings are taken from it: the policy and its profiles, the review
  filters and limits, the base's reviewers and their instruction files, the approval guards and the committed
  `.vee/policy.yaml` ([ADR 0088](docs/adr/0088-the-gates-settings-come-from-the-base-branch.md)). A stricter value in a
  change applies at once, a looser one once it is merged, and the output names each difference. The policies of a pack the
  base pins count until a new pin is merged.
- Offline mode, the steward's limits and the hosting login follow the same rule. What the trusted ref has and cannot be
  read leaves the review incomplete. The output names a rules document the change edits; its text comes from the base.

### Moving to this version

- **Most old dismissals come back once.** A dismissal or waiver now counts only for the finding it was made about. For one given before this version, Vee can read what was decided only from its own thread, and only if that thread was not changed since. Vee changes a thread whenever it stops showing a finding or shows another one there, so most old dismissals on open pull requests cannot be read, and their findings are reported again. Dismiss them once more where the reason still holds.
- The review store moves to schema 17. A copy from before the upgrade is kept beside it, for the older version.
- **Severities change, so a blocking threshold may stop more changes than before, or fewer.** Vee now decides the severity from
  the reviewer's answers. In a trial over 44 findings, 27 or 28 were critical or high, against 18 when they were first
  reported, so a policy that blocks on `critical` and `high` can stop more changes. A wrong result, a missed check or a crash
  that needs a rare condition is `medium` and does not block by default. Recorded findings keep their severity, and reviews
  made with the old instructions are not reused. If the gate is too strict or too loose for you, look at
  `policy.block_severities` and `policy.severity_floors`.

### Changes

- `vee review` and the pre-push hook say what changed since the last review of the branch, and give the hint below,
  from the reviews saved locally ([#169](https://github.com/klarlabs-studio/vee/issues/169)).
- When three reviews of a pull request brought new findings of one category in one function, the summary suggests once
  to narrow what the code claims ([#169](https://github.com/klarlabs-studio/vee/issues/169)). Only medium and lower
  findings count, and nothing about the gate changes. `hosting.narrow_claim_after_rounds` sets the number or turns it off.
- A finding's severity is decided from the reviewer's answers to closed questions, not picked by the reviewer
  ([#226](https://github.com/klarlabs-studio/vee/issues/226), [#173](https://github.com/klarlabs-studio/vee/issues/173),
  [ADR 0085](docs/adr/0085-severity-is-decided-from-facts.md)). Recorded findings keep their severity. A severity is lowered
  because the same party could do the harm directly only in a test, a build script or a workflow, and says what it was
  and why. A review request is somewhat longer.

### Fixes

- A dismissal or waiver no longer hides another problem reported at the same place ([#237](https://github.com/klarlabs-studio/vee/issues/237)). It was matched by the finding's identity, which is made from the place. Now the finding also has to say the same: it has to share at least 30% of its wording with the dismissed or waived one, a new setting, `review.decision_same_wording`.
- `review.sample_same_wording` and `review.decision_same_wording` are read from the trusted configuration, as the settings that start programs are, not from the checkout: a change under review can no longer hide a finding with them ([#237](https://github.com/klarlabs-studio/vee/issues/237)). A value that is only in your working tree has no effect until it is on the trusted ref.
- Answers of one reviewer that name different problems at one place are different findings ([#237](https://github.com/klarlabs-studio/vee/issues/237)). A reviewer with `effort: medium`, or with more than one sample, had its answers joined by place, whatever they said, and only one text was kept. Now they are joined only when they share at least 15% of their wording, and a joined text that says it in other words stays readable. `review.sample_same_wording` changes the limit; the result shows it under `sample_joining`, with the number of reports kept apart. A review can list more findings than before, and a problem that only one of three answers named no longer blocks on the agreement of the other two.
- A release no longer fails when the registry takes a moment to show the new image ([#242](https://github.com/klarlabs-studio/vee/issues/242)).

## 0.2.0-alpha.10 — 2026-12-28

A review now says what it did not look at, and findings that were fixed no
longer stay until a full review.

### Moving to this version

- From 0.2.0-alpha.9 or 0.2.0-alpha.8 there is nothing to do, and the review
  store stays as it is. Each open pull request gets one full review, because
  Vee does not reuse reviews of another version.
- From an older version, read the notes of 0.2.0-alpha.8 first.
- A review can list more findings than before: two different problems at one
  place are now two.
- `vee gate approval` has a new stage, `coverage`. With `approval.mode:
  enforce`, Vee no longer approves a change without a person when no reviewer
  got one of its files, also when `review.include` or `review.exclude` leaves
  that file out.

### Fixes

- A result says which changed files nobody looked at ([#228](https://github.com/klarlabs-studio/vee/issues/228)). A file outside `review.include` was missing from the terminal output, the pull request comment, the hooks and the gate, so a pass could stand for a file, or a whole change, that no reviewer had seen. Now each of them counts and names such files; files that `review.exclude` names are only counted. The gate itself judges as before.
- A file nobody looked at no longer counts as covered by an earlier review ([#228](https://github.com/klarlabs-studio/vee/issues/228)). A second run said "Reused: this change was reviewed", and the record on the pull request listed the file as reviewed.
- A finding is no longer just repeated when its cause was fixed in another file ([#230](https://github.com/klarlabs-studio/vee/issues/230)). Vee takes over the findings on files that did not change. Now it asks the reviewer that reads the other changes whether they fix such a finding, in the same request, and drops it when the reviewer quotes a changed line that Vee finds. Terminal, pull request comment, hooks, SARIF, JSON (`carried.finding_ids`) and the web page name the findings taken over and say that a full review settles them.
- `vee doctor` says what `vee doctor --live` really costs ([#229](https://github.com/klarlabs-studio/vee/issues/229)): two small paid requests to each Claude Code provider that a usable reviewer names, and one to every other provider. The hint and the notes of 0.2.0-alpha.9 said one.
- Two different problems at one place are two findings ([#225](https://github.com/klarlabs-studio/vee/issues/225)). Findings with the same category, file and line became one, whatever they said, and the second was shown only as an additional rationale, without an ID. Now they are joined only when they share at least 40% of their wording.
- A fix that only removes lines can settle an earlier finding too ([#233](https://github.com/klarlabs-studio/vee/issues/233)). It had no line to quote, so the finding stayed until a full review. Now a reviewer that is asked about earlier findings also gets the lines removed from its files since then, and may quote one. A line that still stands in a changed file, moved or wrapped, is not sent and proves nothing.
- An incomplete review in CI says why ([#238](https://github.com/klarlabs-studio/vee/issues/238)). The job ended with "cannot publish an incomplete review" and nothing else. Now the error, the terminal, the JSON and the summary of the GitHub job name each cause: which reviewer or which limit, with its value, which files, and what helps. A review that blocks and is incomplete names its causes too. When Vee can tell before the first request that a review cannot be complete, `vee ci run` stops there and asks no model, and a local review says so before it starts.
- Two local reviews saved in the same second keep their order. The older one could count as the newest, so the next review built on the wrong one: it compared with an earlier state of the change. The reviews in which a finding was seen are listed in the right order too.
- Release archives and the container image hold `THIRD-PARTY-NOTICES.txt` ([#217](https://github.com/klarlabs-studio/vee/issues/217)): every package built into Vee and its web page, with its licence. CI fails when it is out of date or when a package has a licence nobody has accepted.
- On Windows, stopping a provider or a verification also stops the programs it started ([#221](https://github.com/klarlabs-studio/vee/issues/221)). A tool installed with npm runs as the child of a shell, so it went on after Vee had reported a timeout. Only what a program starts in the very instant of its own start can still get away.

## 0.2.0-alpha.9 — 2026-12-27

**Do you review with Claude Code (`claude_cli`)?** Update: with 0.2.0-alpha.8,
every review can end as incomplete ("agent web-fetch").

### Moving to this version

- From 0.2.0-alpha.8 there is nothing to do, and the review store stays as it
  is. Each open pull request gets one full review, because Vee does not reuse
  reviews of another version.
- From an older version, read the notes of 0.2.0-alpha.8 first.
- `vee doctor` says "set up, session not checked" instead of "ready to review"
  for a Claude Code reviewer. Its exit code and `ready` in its JSON stay as
  they were. `vee doctor --live` checks the session with one small paid
  request.

### Fixes

- A review with Claude Code no longer stops because Claude Code brings an agent of its own that Vee does not know ([#224](https://github.com/klarlabs-studio/vee/issues/224)). Which agents it brings depends on its version and the account. Vee now turns them all off and refuses any agent that is still listed, also one of the repository that carries the name of a built-in one.
- `vee doctor` no longer promises a review from a Claude session that it did not check ([#224](https://github.com/klarlabs-studio/vee/issues/224)).
- Stopping a program also stops a child that it was starting at that moment. On macOS such a child could get away, and Vee then waited until it ended by itself: in 39 of 1,200 runs measured, for up to 6 s ([#220](https://github.com/klarlabs-studio/vee/issues/220)). Vee now waits at most 2 s for output that is still open and reports it as an error, so cut output is never taken for a complete answer or a passed check.
- The GitHub Action and the GitLab template install the version they belong to, never `latest`. An action pinned to a commit, and a GitLab pipeline without `VEE_VERSION`, got 0.1.0, which is affected by [GHSA-3qh6-hm5w-65g9](https://github.com/klarlabs-studio/vee/security/advisories/GHSA-3qh6-hm5w-65g9). When the version cannot be told, they stop and say so.

## 0.2.0-alpha.8 — 2026-12-27

**Copy `.vee/vee.sqlite` before you update** (with `VEE_STORE=main`: the one in
the main repository). An older Vee cannot read the review database after the
first start of this version.

**Do several accounts of one machine share a review database?** On macOS and
Linux only its owner can read it from this version on, and the others lose
access. Give each account its own.

### Moving to this version

- The review store moves to schema version 16 on first use, and an older Vee
  refuses it ("newer than supported"). Vee keeps a copy from before the
  upgrade next to it, `.vee/vee.sqlite.v15.bak`, and says so. To go back, put
  the copy in place of `.vee/vee.sqlite`; what was stored since is not in it.
  On macOS and Linux only its owner can read the copy, and only the newest
  is kept. It needs as
  much free space as the store; without the copy Vee does not upgrade.
- In a clone of a hosted repository, nothing to do: `origin/HEAD` names the
  default branch. If `git symbolic-ref refs/remotes/origin/HEAD` fails, run
  `git remote set-head origin --auto`, or set
  `trusted_base: { ref: origin/main }` in your user configuration.
- In a repository without a remote, run `vee init`: it trusts what is
  committed on the repository's default branch, for that repository only
  (`repositories.<path>.trusted_base: { ref: main }` in your user
  configuration), and says so. With no commit yet, or no clear default
  branch, it writes nothing and prints the line to add.
- `trusted_base` can be set for every repository, or per repository under
  `repositories`. `trusted_base: working-tree` trusts the checkout itself;
  Vee never writes it, `vee ci`, `vee hosting webhook-serve` and
  `vee mcp serve` refuse it, and it lets the change under review decide
  what Vee starts.
- If a repository uses a relative provider path, change it to an absolute
  path or move the provider into your user configuration.
- If `XDG_CONFIG_HOME` is empty or a relative path, Vee now ignores it and
  reads `~/.config/vee/config.yaml`, as the XDG standard says. The same goes
  for a relative `HOME` or `APPDATA`. `VEE_CONFIG` is unchanged.
- An `antigravity_cli` reviewer no longer runs until your user
  configuration lists its provider, for example
  `unchecked_session_tools: [agy]`. Its sessions get the account's own MCP
  servers and plugins, and Vee cannot see them; consider a provider that
  calls an API instead.

### Fixes

- A file that only loses lines no longer looks unchanged to the reviewer. Every file in a request says what the change does to it (added, changed, only deletions, deleted, renamed, only another mode, not changed) and which lines it removes. Such a file led to a wrong blocking finding about a test the same change had removed. (#212)
- A finding that rests on code outside its own line cites it, and Vee looks the line up. When none of the lines it cites is in that version of the file and was shown to the reviewer, the finding stays visible but does not block. The summary, the gate's reasons and the JSON (`held_by_citations`) count and name every such finding ([ADR 0081](docs/adr/0081-a-finding-must-rest-on-code-that-is-there.md)). (#212)
- The GitHub Action downloads Vee's installer before it runs it, tries up to five times, and says so when the download fails.
- A provider that Vee calls directly over an API (`openai_compatible`) gets no request while the API key it names is not set. Vee used to send the change first and then report the provider's refusal. The reviewer now fails with the variable's name, and no source leaves the machine. A local program such as `claude` or `codex` still runs without the key, on its own login.

### Changes

- Findings of one review that name the same cause now merge by default (`review.finding_grouping: subject`): same file, same category and at least 40% shared wording between rationales of at least 8 meaningful words, wherever they sit in the file. Two different defects on one line stay apart. On saved reviews with judged findings, this merged 10 of 38 duplicates and no distinct real finding; `meaning` merged 7 and joined 15 distinct real findings, so it stays opt-in. `review.finding_grouping: fingerprint` keeps the former behavior ([ADR 0080](docs/adr/0080-findings-that-name-the-same-cause-merge.md)).
- A finding label says who gave it: a person (`--reviewer`) or an agent
  (`--agent`), declared, never both. MCP's `record_finding_feedback` takes
  `source: agent`. Quorum calibration, rule mining, rule suspension and the
  category history learn only from people's labels; analytics count
  agents' labels apart (`agent_feedback_by_label`). (#165)
- Two labels: `duplicate`, with `--duplicate-of` naming the finding it
  repeats, and `not_worth_changing`, for a true finding not worth a change.
  Neither counts as accepted or rejected. (#165)
- `vee findings feedback batch --input <file|->` stores several labels of
  one review together, up to 500, or none; an invalid entry is named by
  its position and finding. (#165)
- The settings in `.vee.yaml` that start a program, name a host that gets
  a token, pass environment variables, or give a review session tools are
  read from the committed `.vee.yaml` at the tip of a trusted ref, not from
  the checkout being reviewed: providers, verification profiles, MCP
  servers, `work_items`, `documentation`, the hosts and token variables of
  `hosting`, `review.exploration`, and each reviewer's `web_search` and
  `mcp_servers`. The trusted ref is, in order: in `vee ci`, the base of the
  CI event; `VEE_TRUSTED_BASE`; `trusted_base` in your user configuration,
  for this repository or for all (a ref, optionally `{ ref, remote_url }`,
  or `working-tree`); else
  `origin/HEAD`. Without any of them, only your user configuration sets
  these. Everything else in `.vee.yaml` (reviewers, instructions, policy,
  limits) still comes from the checkout. Vee says which settings it did not
  take, and from where it took them; `vee doctor` probes only the trusted
  programs. A short ref name means a branch, never a tag of the same name:
  `main` is `refs/heads/main`, and `origin/main`, for an existing remote
  `origin`, is `refs/remotes/origin/main`, even when a local branch has that
  name; a full `refs/...` name or a full commit ID is taken as given. A ref
  that does not exist under that full name trusts nothing.
- The trusted ref decides which programs start and with which arguments,
  not the files they read: an absolute program from the trusted ref whose
  arguments name files in the checkout (`node tools/x.js`) runs the
  checkout's copy of those files, which is the branch's. Verification
  profiles run the branch's code by design.
- A review session has only the tools Vee's configuration names, and Vee
  checks that from what the session reports. `claude_cli` reviews read the
  CLI's event stream (`--output-format stream-json`): a tool or MCP server
  outside the set at the session's start, or a call to one, fails the
  reviewer and nothing from the session is used. Nothing of the account gets
  into the session: no plugins, skills, commands, agents, hooks, settings,
  `CLAUDE.md`, memory or output style, and no transcript is kept. Vee checks
  that before it sends the change: each `claude_cli` review starts with a
  short message that holds nothing of the repository, and the change goes to
  the same session only when its report is clean. That is one extra short
  call. For `codex_cli` and `gemini_cli`, which do not report what a
  session starts with, every call is checked. Each reviewer outcome records
  `session_tools` (allowed, enforced by, checked, observed, calls), and
  `vee doctor` says per reviewer what is allowed and how far it is checked.
  A start report without its lists of tools and MCP servers, or an event
  that starts like JSON but does not parse, means the session cannot be
  checked, and nothing from it is used. Claude's server and MCP tool blocks
  count as calls; Codex calls count from the moment they start, and an item
  type Vee does not know is recorded as not checked rather than failing.
  Generic `cli` providers run as before, recorded as `not_checked`.
  `antigravity_cli` reviewers, whose sessions cannot be checked, run only
  when your user configuration lists the provider under
  `unchecked_session_tools` (never read from a repository); a provider that
  calls an API needs no such step.
- A provider in your user configuration now wins over a repository
  provider of the same ID (before, the repository's won).
- A relative `executable` or MCP `command` in the repository's
  configuration is not used; name an absolute path or put the provider in
  your user configuration.
- Vee's own git calls run without the checkout's fsmonitor and hooks, with
  the clean, smudge and process filters that the repository's own
  configuration defines turned off, and without textconv in patches.
  Filters from your global configuration, such as Git LFS installed with
  `git lfs install`, still apply.
- A record of another version of Vee carries nothing, so the first review of an open pull request after an update of Vee covers the whole change.

### Additions

- `vee review` and Vee's hooks do not send a changed file again when a saved review covered the same content, before and after the change. A new commit message, a rebase or a new worktree (with `VEE_STORE=main`) no longer costs a new review, also with an API provider. The output says when and by which Vee the change was reviewed, and whether the base has moved since. Another configuration, model or version of Vee is always a new review, and so are `--full` and reviewers that use documentation pages, MCP servers or web search ([ADR 0083](docs/adr/0083-reuse-a-local-review-of-the-same-content.md)).
- A later review of a pull request says what changed since the last one: how many findings are new, fixed, not raised again and still there. "Fixed" needs a proof Vee checked; a finding that is only gone is "not raised again". The numbers are for reading and change neither the gate nor an approval. `vee ci run --output json` has them as `since_last_review`. Vee's record on the pull request also counts the new findings of each review (ADR 0082). (#169)

### Privacy

- On macOS and Linux, only its owner can read the review database now: a new one, and an existing one at the next start. Vee also creates `.vee/` for its owner only. When several accounts of one machine used the same database, the others lose access; give each its own.

### License

- Vee is now licensed under the Apache License 2.0. Releases up to 0.2.0-alpha.7 stay under the MIT License.

### Documentation

- The README says how to keep a script or test away from the real user configuration: `VEE_CONFIG`, because `XDG_CONFIG_HOME` goes before `HOME` where it is set. (#204)

## 0.2.0-alpha.7 — 2026-12-24

A seventh alpha of 0.2.0. Review sessions get only Vee's MCP servers,
Gemini sessions no MCP servers and no extensions, and `vee doctor` names
what `agy` sessions get; a Claude CLI review's input drops from about 65k
to about 8k tokens in the session measured. Reviewers get a bounded diff
and at most 64 KiB of references by default, the pull request's own title
and description, and the description of a tool the change touches. A
carried finding's thread closes only when a reviewer shows it fixed, and
says which line fixed it. A review names each cause when it is incomplete,
records where its time and input go, and can keep a linked worktree's
reviews with the main repository.

### Security

- Review sessions were offered the tools of the operator's own MCP
  servers and connectors (`claude_cli` on a plain review, a fix or a live
  check; `gemini_cli` on every review), next to a change that may come
  from someone the operator does not trust. No case of misuse is known;
  whether a reviewer could call such a tool was not tested. Fixed in this
  release for `claude_cli` and `gemini_cli` (the latter per the Gemini
  CLI's documentation, not checked in a session); the Antigravity CLI has
  no switch for it, and `vee doctor` warns for each `agy` reviewer.
  `codex_cli` is not affected according to its documentation; not checked
  in a session. Affected: 0.1.0 to 0.2.0-alpha.6. See the security
  advisory "Review sessions were offered the tools of the operator's own
  MCP servers and connectors" on the repository's Security page.

### Changes

- When a change touches a declaration that a tool's, command's or
  endpoint's description names (its handler, its result type, or a tool of
  that name), reviewers get that description, with a few lines around it,
  and a note asking whether it still says what happens: agents read the
  description, not the code. At most 6 KiB per review; a change that
  touches nothing a description names sends nothing more. Without a
  model: on mnemos#622 as it was reviewed, the request now holds
  `recall_at_time`'s description, which no longer described its result
  (about 2,900 of 137,500 input tokens); about 320 on the synthetic tool
  case, none on the other two cases or on mnemos#620, about 1,100 and 330
  on vee #187 and #190. Whether it finds more is not measured yet (#174).
- Three synthetic benchmark cases (`benchmarks/context-174`) of defects
  that need context the change does not touch: the table definitions
  behind a query (a foreign-key lock that deadlocks), the description of a
  changed tool, and whether two merged inputs share items. A script builds
  their repository deterministically to the pinned commits, and the
  acceptance check confirms that every labeled line was changed and the
  needed context is untouched. No measurement has been run on them yet
  (#174).
- A reviewer may say the base branch has the same defect: `known` with
  kind `in_base` and the line of the base version that has it. Vee keeps
  the claim only when that line is in the base version of the file, has at
  least eight characters with a letter or digit, and occurs there fewer
  than three times. The claim never changes the gate: it only lists a
  finding of medium or lower that does not block in the summary, without a
  thread; a blocking finding blocks and opens its thread whatever the
  claim says. No model run measured it yet (#169).
- Reviewers now get the pull request's own title and description, as
  untrusted text, and may mark a finding as a limit it states (`known`,
  kind `stated_limit`, with the words that state it; additive in
  provider-findings-v1 and the finding). Such a finding is listed in the
  summary on its own and opens no thread, but only when it is medium or
  lower, does not block, and the quoted words are in the title or
  description. A blocking, high or critical finding opens its thread
  whatever the text says (#169).
- `hosting.min_thread_confidence`, off by default: with the base branch's
  `.vee.yaml` setting it, a finding of medium or lower that does not block
  and whose stated confidence is below it opens no thread on a pull
  request, where one open thread can hold up a merge. High and critical
  findings, and findings without a confidence, always open one. The
  summary lists the others collapsed, with their count, so a value can be
  chosen from real runs. In CI the value is read from the base commit
  through Git, never from the pull request's own `.vee.yaml` (#169).
- A dismissal on a pull request now also holds back the same complaint
  raised again elsewhere in the code the person judged. A later finding is
  held back, opening no thread, only when it is medium or lower and does
  not block, has the dismissed finding's category, file and function, names
  lines unchanged since the head the dismissal was given on, and the line
  the person judged is still in the function, unchanged. A finding on new
  or changed lines, or a high or critical one, comes back; only its exact
  fingerprint dismisses those, as before. The summary lists each finding
  held back, collapsed, with its severity, line, first sentence and the
  dismissal it leans on. Only Vee's own record counts; a missing, foreign
  or damaged one holds nothing back, and neither do dismissals acknowledged
  before Vee recorded their head, which it now does. Reviewers also get the
  dismissed findings and their reasons as untrusted text, and begin the
  rationale of a finding that is the one judged earlier with "Judged
  earlier:" (#169).
- `VEE_STORE=main`, set in the environment, keeps a linked Git worktree's
  reviews in the main worktree's `.vee/vee.sqlite` (the Git directory's
  `vee/` in a bare repository), so removing the worktree no longer removes
  them and analytics and rule mining see every worktree's reviews. It is
  meant for long-lived worktrees that get deleted when their work is done,
  not for throwaway sandboxes or benchmarks. The default is unchanged: each
  checkout keeps its own `.vee`, and `.vee.yaml` cannot change that. The
  main store is found only through Git's own files and only when they agree
  (a real Git directory that lists the worktree); otherwise, or for an
  unknown value, Vee says so on stderr and in `vee doctor` and uses the
  checkout's own `.vee`. `vee doctor` names the store in use, as
  `review_store` and `review_store_warning` in doctor-report-v1 (additive).
  The historical-review benchmark removes `VEE_STORE` from the environment
  it gives Vee (#165).
- The severity rule says that a defect gives an outside party nothing when
  that party could do the same directly: a pull request that could just
  change the test, the build script or the workflow with the defect, such
  as a test helper following a link in its own fixture. Such a defect is
  low at most; the reviewer still reports it, and leaving it out stays the
  gate's or the user's choice. A trusted job that runs a pull request's files with secrets
  or write access, or outside a sandbox, keeps the full severity. Prompt
  and findings schema change in the same words, so cached reviews are not
  reused once (#173).
- `review.context.references: excerpts` sends each impact reference as
  excerpts instead of the whole file: its header, the top-level declaration
  around each line that uses a symbol changed in that reviewer's files, with
  the comment directly above it, and an outline of its other
  declarations, with the file's own line numbers. Excerpts are charged by
  the bytes sent. The reviewer context reports such a reference as
  `excerpt`, a new value of the file status in `review-output-v2`, additive
  as in #155. Off (`whole`) until measured (#164). The effective value is
  part of the configuration digest, so a review made with excerpts is not
  taken for one made with whole references.
- Reviewers now get a bounded diff of each changed file and at most 64 KiB
  of impact references by default, in place of whole files before and after
  the change. On 16 historical defect cases, 3 repeats each, this found the
  same labeled defects (32 against 31 of 57) with 52% fewer input tokens and,
  on a quiet machine, 20% less wait per review. The earlier request stays available:
  `review.context.changed_files: whole` with `max_reference_bytes` no
  smaller than `max_context_bytes` (such as 524288 with the default budget).
  Measured with one provider and setting; see #164 for the limits.
- The effective review configuration digest now covers the effective
  `review.context` values, not only what `.vee.yaml` spells out. After this
  upgrade every saved review counts as made under another configuration
  once: a gate re-check reports it stale, and its findings are not carried
  into the next review. Review again to refresh them (#164).
- The historical-review benchmark counts a labeled file as supplied when a
  reviewer got it as a bounded diff whose hunks contain every labeled line,
  not only when it got the whole file, and reports such reviewers in the
  new `diff_reviewer_ids` of `historical-review-report-v1`. Without this,
  every case came out incomplete under the new default (#164).

- `review.context.changed_files` (`whole`, `head_and_diff` or `diff`) and
  `review.context.max_reference_bytes` choose how much of a change and its
  surroundings reviewers receive. Before, a changed file went in whole,
  before and after the change, and impact references filled the context
  budget, which kept a review's input near the budget whatever the change's
  size (#164). Their defaults are below.

- A reviewer whose include and exclude leave it no changed file is no
  longer asked. Every enabled reviewer used to get a request, even with
  nothing in it; replaying Vee's last nine pull requests under its own
  configuration, 51 of 72 requests held no changed file, each a full model
  run. Such a reviewer's outcome is `no_changed_files`, shown neutrally and
  never as passed; for `required_reviewers` it counts as done, like a
  carried reviewer.
- The review JSON says how long each stage took, in `stage_timings`:
  provider version probes, impact analysis, building the requests, the
  provider runs, and the work after them. With an instant provider, a
  review of a small change took 8 to 26 s before any model answered; the
  stages show where (#164). The field is additive to `review-output-v2`,
  as `model_runs` was in #155.
- The review JSON says where a reviewer's time and input go. Each outcome
  lists its provider runs under `samples`, with start, duration and usage,
  so samples that ran at the same time show as such; `input_parts` splits
  the request by part, in bytes; and usage carries the cached share of the
  input and the number of tool calls where the provider reports them: Codex,
  OpenAI-compatible endpoints and Gemini for the cached share, Codex for
  tool calls (#164). The fields are additive to `review-output-v2`, as
  `model_runs` was in #155; a consumer that validates against an older copy
  of the schema, whose reviewer outcomes and usage allow no other fields,
  rejects them until it takes the new copy.
- Severity also weighs who can trigger a defect, judged by whose code or
  data it is rather than where it runs. What a pull request's code or
  build, a scanned project or a sandboxed program can reach keeps the full
  severity, even on the same machine. A defect only someone already in
  control of the machine or account can trigger, such as through its own
  git configuration or a race against its own processes, is at most high
  (#154).

### Fixes

- Review sessions get only Vee's MCP servers. A `claude_cli` session now
  always gets `--strict-mcp-config` with Vee's own servers or an empty
  configuration, also on a plain review, a fix or a live check, where it
  got none before; a `gemini_cli` session allows no MCP server
  (`--allowed-mcp-server-names` with a name no configuration uses) and no
  extension (`-e none`). The Antigravity CLI has no such switch for one
  session, so `vee doctor` and the README say what `agy` sessions get. A
  `claude_cli` review's input drops with it: 65,007 to 7,820 tokens in
  one measured session.
- A thread Vee closes because a reviewer showed its carried finding fixed
  now says so and names the file, the line and the quoted line that
  proved it, so a wrong closure is easy to notice; other closures keep
  the general text. The quote is untrusted: at most 200 characters, in a
  code span it cannot leave, mentioning no one. The saved review records
  these fixes as `carried_fixes`. ADR 0079 is accepted (#194).
- A finding fixed elsewhere in the same file can now have its thread
  closed. An incremental review carried a finding when its hunk was the
  same as before, without asking a reviewer again, so a fix further down
  the file left the thread open where every conversation must be
  resolved. Reviewers are now asked about carried findings in the same
  request; Vee drops one only when a reviewer answers `fixed` with a quote
  Vee finds itself on a line changed since the earlier review. No answer,
  `unsure` or an unverified quote keeps it carried, as before, and a
  request without carried findings is unchanged. A fix in another file
  still leaves the thread open (ADR 0079, proposed; #188).
- An incomplete review names each cause next to its status, in the text
  output and in the stderr summary of `--output json`: `Incomplete:
  reviewer correctness did not complete (rate_limited)`, or `Incomplete:
  verification profile security has not run on this snapshot (vee verify
  --profile security)`. A review whose reviewers all completed no longer
  reads as a failed model review. The gate now lists every incomplete
  cause: a review that did not complete and also lacks a required
  verification gives both reasons, not only the first (#168).
- The Claude CLI adapter counts the whole input: Claude Code's
  `usage.input_tokens` leaves out what was read from or written to the
  prompt cache, so a mostly cached review recorded a handful of input
  tokens for a request of several hundred kilobytes. Vee now adds
  `cache_read_input_tokens` and `cache_creation_input_tokens`, and reports
  the cache reads as `cached_input_tokens`, as the Codex adapter does. Cost
  estimates still price all input at `input_usd_per_million`, so Claude
  estimates rise to what the full input costs at that rate; cache reads
  cost less at Anthropic, so they are now an upper bound (#167).
- A reviewer that sees only part of a change is told which changed files
  it does not see, and why: outside its include and exclude, excluded by
  the repository's review filter, carried from an earlier review, or left
  out by a context limit. A note says their absence is not evidence that
  anything is missing there. A reviewer scoped to one crate had reported a
  change as missing that was in another crate's file. The list is grouped
  by reason, each group with its count; it names at most 4 KiB of paths and
  counts the rest, and its paths are marked untrusted like every other
  path. It never costs the review: over the provider's input budget, its
  paths go first and the counts and note stay. A focused review names, in
  each request, the changed files of the change that request doesn't
  show (#179).
- A review that covered no changed file says so in its last line, so it
  never reads as a passed review. A bare `vee review` covers uncommitted work
  only; on a branch with a clean tree it reviewed nothing and looked like a
  pass. Its last line now also names `--base` for a branch's commits. Exit
  codes and the JSON document are unchanged; with `--output json` the line
  goes to stderr (#175).
- A review against `--base` that finds no merge base says why and what to
  do, instead of only naming the failed git command. In a shallow clone,
  which CI checks out by default, it says to fetch the history with
  `git fetch --unshallow` or `fetch-depth: 0`. A base that isn't in the
  clone, or that shares no history with `HEAD`, is named as such (#161).
- The lock file moves off yanked releases: serde, serde_core and
  serde_derive 1.0.229 to 1.0.230, and pin-project-lite 0.2.17 to 0.2.19,
  which fixes a soundness bug in its macro. No advisory is published for
  either.

## 0.2.0-alpha.6 — 2026-12-23

A sixth alpha of 0.2.0. Reviews with Codex work, and every OpenAI-compatible
endpoint except Anthropic's gets a strict output schema. `vee ci run` says
what it asked the model and what it carried over. A thread GitHub refuses
to resolve is no longer silent, and the generated workflow lets the review
job resolve one. `vee doctor --live` checks that a provider answers a real
review request.

### Changes

- `vee init --ci github` gives the review job `contents: write`, so Vee can
  resolve the thread of a fixed finding, and checks out with
  `persist-credentials: false`, so no later step finds the token on disk.
  Vee authenticates its own fetches from `origin` (signed reviews, a missing
  base commit) with the job's token, passed to git in the environment and
  scoped to the remote's URL. A failure to fetch signed reviews is now a
  warning instead of a silently skipped reuse. The `--forks` workflow keeps
  `contents: read`, and says what that costs (#148).
- `vee doctor --live` sends each configured provider one small real review
  request (a one-line sample and the reviewer's instructions) and is ready
  only when the answer is a valid review, so "ready" means a review can
  run. It is opt-in, because it uses the provider's quota or key, and says
  so when it starts (#149).
- `vee ci run` says what it asked the model: one line in the job log and
  at the top of the check's summary, counts first, with the model runs, the
  files reviewed now, the files carried over from an earlier review, and
  the changed files no reviewer received (excluded by configuration, or left
  out by the context limit). A run that asked nothing says so ("0 model
  runs; everything carried over from …"), so a pass never reads as a fresh
  review. The
  JSON result has the same figures as `review_scope`, and a review records
  its `model_runs` (#144).

### Fixes

- A thread GitHub refuses to resolve is no longer silent. Without
  `contents: write`, GitHub leaves the thread of a fixed finding open, and a
  repository that requires resolved conversations blocks the pull request;
  the job log said only `Vee gate: pass`. `vee ci run` now warns in the job
  log (an annotation on GitHub Actions), and the check's summary starts with
  how many threads stayed open and the permission that would resolve them
  (#148).
- The comment of a fixed finding whose lines a push rewrote now says
  "Resolved finding", as the comment of a finding fixed in place does. It
  kept its old text, so it still read as an open finding (#148).
- Reviews with a `codex_cli` provider no longer always end incomplete. Codex
  sends the output schema as a strict one and refused Vee's: an optional
  property (`suggestion.end_line`) was not in `required`, and `const` and
  `enum` schemas named no type. Every output schema sent to Codex, and to
  the OpenAI-compatible endpoints other than Anthropic, which are sent the
  schema with `strict: true` too, is now made strict: all properties
  required, the optional ones nullable, every schema with a type. The nulls
  this allows come off the answer before Vee checks it. A test checks every
  output schema against the rules of each provider it goes to (#149).

## 0.2.0-alpha.5 — 2026-12-22

A fifth alpha of 0.2.0. It fixes a review that failed when a push rewrote the
lines of an earlier finding.

### Fixes

- A push that rewrites the lines of a finding no longer fails the review. The
  host then reports Vee's comment without a line, and Vee refused to publish
  anything: the check, the other threads and the summary were lost with
  "review thread has invalid identity or snapshot binding". The thread of a
  finding that is fixed is now resolved (#145).
- A review thread that cannot be published is named in the error, with its
  path, its line and the condition it failed.

## 0.2.0-alpha.4 — 2026-12-22

A fourth alpha of 0.2.0. It fixes `vee ci run` when a pull request's update
leaves nothing new to review.

### Fixes

- `vee ci run` no longer ends `incomplete` when there is nothing new to
  review: a rerun on the same commit, or a push that only merges the base
  branch. The gate did not count a required reviewer whose files an earlier
  review of the pull request had covered, and gave no reason beyond "required
  review did not complete". `vee init` makes its reviewer required, so most
  repositories were affected. Findings from the earlier review still block.
- A required reviewer that answered on trimmed context (`context_limited`)
  completes the gate, as ADR 0076 decided. Changed files that reached no
  reviewer still leave it incomplete.

## 0.2.0-alpha.3 — 2026-12-22

A third alpha of 0.2.0. It fixes `vee ci run` on pull requests that touch
Vee's own configuration, and makes the GitHub Action say why a review failed.

### Fixes

- A pull request that adds or changes `.vee.yaml` or a committed file under
  `.vee/` is reviewed with that change, and its review can be published. Vee
  left those files out of the review without saying so, and `vee ci run` then
  failed with "captured worktree content differs from the committed PR diff".
  Untracked files there, which Vee writes, are still left out.
- The GitHub Action says why a review was blocked or failed. Its step stopped
  at Vee's exit code, before it printed the gate or the error and before it
  set the `gate` and `review-id` outputs.
- A prerelease publishes its container image again (#138).

## 0.2.0-alpha.2 — 2026-12-21

A second alpha of 0.2.0. It fixes reviews with `anthropic-api`, which every
earlier version, 0.1.0 included, fails with HTTP 400.

### Fixes

- Reviews with `anthropic-api` no longer fail with HTTP 400 (#133). The
  endpoint refuses size and range keywords such as `minLength` and `minimum`
  in a strict response schema, so Vee leaves them out of the schema it sends
  to `api.anthropic.com` and still checks those limits on the answer. Other
  endpoints get the full schema.

### Releases

- Prereleases are no longer signed or notarized (ADR 0078). Checksums and
  build provenance attestations still cover them. Final releases still need
  both signatures.

### Operator pins for credential targets

- The pins that decide where a cloud credential may go can now come from
  CLI flags (`--azure-openai-endpoint`, `--vertex-project`,
  `--vertex-project-number`, `--bedrock-region`, `--openai-endpoint`), the
  environment, `pins:` in the user config, or the GitHub Action's inputs of
  the same names. A flag wins over the environment, and the environment
  over the user config. `.vee.yaml` cannot set them, and a review whose
  provider names another target fails before any request (ADR 0074).
- **Breaking:** `OPENAI_API_KEY` goes to a server other than
  `api.openai.com` or loopback only when the operator pins it with
  `--openai-endpoint`, `VEE_OPENAI_ENDPOINT` or `pins.openai_endpoint`.
- `--bedrock-region` (or `VEE_BEDROCK_REGION`, `pins.bedrock_region`)
  keeps Bedrock reviews in one region.
- `vee init --provider vertex-api`, `azure-openai` and `bedrock` take the
  project, resource and region from the same pins, so
  `vee init --provider vertex-api --vertex-project <id>` or
  `pins.vertex_project` alone is enough.
- A review resolves the pins once, as it starts, and sends every request
  with that checked snapshot.
- When `VEE_CONFIG` names a missing file, a review that needs the pins
  (Azure, Vertex, `OPENAI_API_KEY` or Bedrock) is refused instead of
  running without them; an unreadable user config is an error.

### Vertex AI reviews longer than an hour

- With `VEE_VERTEX_TOKEN_FROM_GCLOUD=true`, Vee mints
  `GOOGLE_VERTEX_ACCESS_TOKEN` with `gcloud auth print-access-token` and
  mints it again once it is 45 minutes old, checked as each request is
  sent, so requests queued in a long review carry a live token, and only
  after the endpoint passes the project pin. gcloud gets 30 seconds, after
  which it and its children are ended (`gcloud.cmd` on Windows). `vee init --provider vertex-api` and the Action accept it in
  place of a token (ADR 0071).

### Bitbucket Pipelines

- `vee ci run` reviews Bitbucket Cloud pull requests in a `pull-requests`
  pipeline. It reads the Bitbucket Pipelines variables, resolves the
  destination's short hash, and publishes a build status and inline
  comments. `vee init --ci bitbucket` writes the `bitbucket-pipelines.yml`
  step (ADR 0070).

### Amazon Bedrock

- `kind: bedrock` reviews with a model on Amazon Bedrock through the
  Converse API. Requests are signed with AWS Signature Version 4 from
  `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` and `AWS_SESSION_TOKEN`, sent
  only to the configured `https://bedrock-runtime.<region>.amazonaws.com`
  endpoint, and their token usage is recorded. `vee init --provider
  bedrock`, `vee doctor` and the Action's `provider: bedrock` (with
  `aws-actions/configure-aws-credentials`) support it (ADR 0067).
  `max_output_tokens` caps each answer (Converse `maxTokens`; `vee init`
  writes 4,096), China
  regions (`.amazonaws.com.cn`) are supported, and `HTTPS_PROXY` is
  honored for Bedrock.

### Review defaults

- `vee init` writes new correctness reviewer instructions and scaffolds the
  `consistency` reviewer with `enabled: false`. Scoring every displayed
  finding, one correctness run with the new instructions measured +11.4
  F1 (+3.6 to +18.3) over correctness plus consistency on the benchmark's
  held-out half, run once as pre-registered, with precision +19.0 and
  recall not significantly different (−3.3, −12.1 to +4.8).
  Existing repositories are unchanged (ADR 0073).

### Google Vertex AI

- `openai_compatible` providers may forward `GOOGLE_VERTEX_ACCESS_TOKEN`, a
  short-lived Google Cloud access token, but only to a Vertex AI
  OpenAI-compatible endpoint whose host and path name the same location.
  `vee init --provider vertex-api` builds that endpoint from
  `GOOGLE_CLOUD_PROJECT` and `GOOGLE_CLOUD_LOCATION`, and the Action's
  `provider: vertex-api` takes the token from `google-github-actions/auth`
  (ADR 0068). The token goes only to the project in the operator's
  `GOOGLE_CLOUD_PROJECT` (or the number in `GOOGLE_CLOUD_PROJECT_NUMBER`);
  an endpoint in `.vee.yaml` that names another project is refused before
  any request (ADR 0072).

### Azure OpenAI and Foundry

- `openai_compatible` providers may forward `AZURE_OPENAI_API_KEY` (sent in
  the `api-key` header) or `AZURE_OPENAI_ACCESS_TOKEN` (a Microsoft Entra ID
  bearer token), but only to an Azure OpenAI v1 endpoint,
  `https://<resource>.openai.azure.com/openai/v1/chat/completions`, or its
  `.services.ai.azure.com` and `.cognitiveservices.azure.com` forms, on
  the resource the operator set in `AZURE_OPENAI_ENDPOINT`.
  `vee init --provider azure-openai --model <deployment>` builds it from
  `AZURE_OPENAI_ENDPOINT`, and the Action accepts `provider: azure-openai`
  (ADR 0069).

### The drafted description on the pull request

- `vee ci run --describe body` (Action input `describe: body`, GitLab
  `VEE_DESCRIBE: body`) writes the drafted description into a marked
  section of the pull request's description on GitHub and GitLab, and sets
  the title only when it is a placeholder. Text outside Vee's markers is
  kept byte for byte, a re-run on the same head changes nothing, and
  `<!-- vee:description:off -->` keeps Vee out. The drafted text mentions
  nobody, closes no issue and runs no GitLab quick action, and a run whose
  head was superseded while drafting writes nothing. `--describe` alone
  still means `comment`. It is opt-in everywhere (ADR 0065).

### Fixed

- Text Vee posts but did not write can no longer run a GitLab quick action
  (`/merge`, `/approve`, `/assign_reviewer`) as Vee. Before, only the
  drafted description was guarded. Answers, fix summaries, finding
  rationales, resolution reasons and the walkthrough's drafted
  description were not. Vee now puts a zero-width space before every `/`
  that starts a line, after any line break, list or quote marker, in code
  blocks, and however the text spells the slash with character
  references. Only a `/` followed by a letter is changed, so `//` and
  `/*` in code stay as they are. The GitLab adapter applies the same
  guard to every note, edit, reply and description it sends. A thread's
  suggestion is posted exactly as written, or left out when GitLab could
  run a line of it. A block the thread's text leaves open is closed off
  before the suggestion. In threads and the walkthrough, `@` mentions no
  longer notify anyone either. Character references in such text are
  decoded, inside code too, so `@` in code carries an invisible
  zero-width space (ADR 0077, #127).
- A review whose reviewers were `context_limited` is no longer incomplete
  when every changed file reached a reviewer as source or diff. Trimmed
  supplemental or full-file context made large changes end incomplete
  though findings were produced. Completeness now follows
  `unreviewed_paths`: changed files that reached no reviewer are named in
  the review's reasons. A `context_limited` outcome's `detail` says how
  many files were left out and which limits did it (ADR 0076, #120).
- A review whose blocking finding cites a line next to a changed line is no
  longer `incomplete` when its analysis completed. The finding's source
  evidence is anchored to the nearest changed line at most three lines
  away, spans both lines, and counts as observed, so the gate blocks on the
  finding. Findings further from any change still leave the gate
  incomplete (ADR 0075, #117).
- The drafted pull request description, and text Vee posts in pull request
  comments, can no longer mention someone, close an issue or run a GitLab
  quick action by spelling it with HTML character references
  (`&#99;loses #12`, `&commat;user`, `&amp;#64;user`). Vee decodes numeric,
  hex and named references, nested ones included, before it neutralizes
  the text (#111).
- TypeScript semantic impact no longer falls back to lexical matches, and
  marks coverage incomplete, because tsserver started slowly. Starting the
  server and loading a project took longer than the first query's own time
  limit on cold or busy machines (Windows CI runners in particular), so
  that query timed out. Vee now waits for the project to load, bounded by
  the total time limit, before it times a reference or definition query
  (#116).
- A commit or commit-range review of a change that adds, moves or removes a
  submodule pointer is no longer incomplete. The commit capture recorded the
  pointer as a deleted file, so no reviewer received it and the default
  `on_unreviewed: block` marked the whole review incomplete. Reviewers now
  see the pointer as `git diff` shows it (`Subproject commit <oid>`), on
  both sides of the change.

### Pull requests from forks

- `vee init --ci github --forks` writes a workflow that reviews pull
  requests from forks on `pull_request_target`. Under that event, `vee ci
  run` reviews the change from Git objects, with configuration, reviewers,
  policy and standards from the checked-out base branch. Nothing from the
  pull request runs. Only HTTP providers may review. Agent CLIs, `cli`
  providers and reviewers with MCP servers are refused (exit 3).
  Verification profiles and language servers do not run. Vee runs only
  on a checkout of exactly the base commit, unchanged and with a committed
  `.vee.yaml`. It never approves, sends one request per reviewer (one
  sample, whole change, whatever the configured sampling) within a token
  budget (`--fork-input-tokens`, default 60,000, a hard total), and drafts
  no description. The generated job reviews only pull requests into the
  default branch, cancels a review still running when a newer one starts,
  and reviews an outsider's pull request once per `vee:review` label, which
  it removes (ADR 0066).

### Grouping restated findings

- `review.finding_grouping: meaning` merges findings of one review that
  restate one defect, across reviewers and within a run, by ADR 0046's
  rule. The merged finding keeps its most severe report, lists every
  reporting reviewer, and names the merged findings in the new
  `restated_fingerprints` field of the review output. The gate still
  decides on every reviewer's own reports. Opt-in; the default
  `fingerprint` is unchanged (ADR 0064).

### Historical review benchmark

- The report sorts displayed findings into distinct valid findings,
  duplicates of an already matched label, and false positives. Each
  finding keeps its blocking or advisory standing from the review's own
  gate. Duplicates no longer count as false positives, and recall is
  unchanged.
- A corpus case can pin its quality-benchmark split with `split`. A case
  marked `regression_only` must use the `development` split. The runner
  refuses it otherwise.
- Three pinned Ghostline regression cases from #96, all in the
  `development` split, live in `benchmarks/ghostline-96`: a stale async
  copy status, a test assertion scored as a coverage gap, and a Bash
  cleanup negative control.

## 0.2.0-alpha.1 — 2026-12-12

An alpha of 0.2.0. Its new features are tested against HTTP fixtures and
fake providers; real-account acceptance beyond GitHub is still open (see
`docs/release.md`).

### End-to-end test generation

- `vee tests generate --e2e` drafts end-to-end tests for the affected user
  flows in the repository's own framework (Playwright, Cypress,
  WebdriverIO, Selenium, Detox or Maestro), detected from the snapshot;
  `--framework` chooses when there are several. Patches may touch only
  that framework's test files, which `vee tests apply` checks again
  (ADR 0062). ADR 0063 proposes an advisory local agent that drives the
  running application, for after the alpha.

### MCP servers for reviewers

- `mcp_servers` in `.vee.yaml` defines MCP servers a Claude Code reviewer
  may call, with an explicit tool list; a reviewer opts in by name. Secrets
  pass through the environment by name, and the review cache keys on the
  servers and their variables (ADR 0061).
- The repository config schema now describes `web_search` on reviewers.

### Kiro power

- `plugins/vee/` is also a Kiro power: Kiro imports it from GitHub or a
  folder and reads its MCP server, skills, and a new `dev.kiro/` overview
  and steering that has the agent review with Vee before finishing.

### Trace export and a weekly report

- `vee telemetry export` sends a saved review as an OpenTelemetry trace
  (OTLP/HTTP JSON) to the standard `OTEL_EXPORTER_OTLP_*` endpoint, or
  writes it with `--file`: a review span and a span per reviewer with
  model, duration and token counts, and no source or finding text
  (ADR 0060, `trace-export-v1`).
- `vee analytics pull-requests --markdown FILE` appends the report as
  Markdown; `integrations/github/vee-report.yml` runs it every Monday into
  the job summary.

### Author self-review on GitHub

- `self_review: true` adds a box to Vee's summary that the pull request's
  author ticks to confirm they read the findings. Only the author's tick
  counts (GitHub names the editor); anyone else's is put back. A
  "Vee self-review" check turns green on the author's confirmation for the
  current head, and `approval.require_self_review` makes Vee's approval
  wait for it. `vee init --ci github` now listens for edited comments
  (ADR 0059).

### ast-grep preset

- `vee init` sets up ast-grep as a trusted analyzer for a repository with
  an ast-grep project (`sgconfig.yml`): `ast-grep scan --format sarif`,
  local, with `error` rules on changed lines blocking the gate. It is not
  part of the `security` and `regulated` profiles (ADR 0029).

### Approval seats per path

- `approval.seats` asks for a number of people (1 to 10) per path, and
  optionally which users or teams count, before Vee gives its own
  approval in `vee ci run --approve`. Vee's approval never fills a seat;
  hosts where Vee cannot read reviews refuse the setting (ADR 0058).

### Rules mined from merged pull requests

- `vee rules mine --pull-requests OWNER/REPO` reads the review comments
  people wrote on recently merged pull requests and asks a configured
  reviewer's model for the conventions reviewers keep asking for, steered
  by `rule_mining.instructions` or `--instructions`. A proposal must cite at
  least two of the comments Vee sent, on two pull requests; it appears as a
  `mined_candidates` entry in `vee rules candidates` and takes effect only
  through `vee rules approve` (ADR 0057, `rule-mining-v1`).

### Gitea and Forgejo

- `--provider gitea` (Gitea 1.20 or later, and Forgejo) supports
  `pr-context`, `pr-issues`, `publish`, `publish --approval` and
  `webhook-serve`, with `GITEA_TOKEN` and `VEE_GITEA_WEBHOOK_SECRET`. The
  token goes only to a host you name. Publication edits Vee's comments in
  place; Gitea's API cannot resolve a conversation, so fixed findings are
  marked **Fixed** and listed under `resolution_refused` (ADR 0056).

### Figma frames as review context

- `vee review --context-page` also reads a Figma frame
  (`https://www.figma.com/design/KEY/Name?node-id=12-34`) with `FIGMA_TOKEN`
  once `.vee.yaml` has `documentation: { figma: {} }`: its layer names and
  text, as untrusted context. The token goes only to `api.figma.com`. The
  best-results guide gives an advisory design reviewer that checks a UI
  change's copy and structure against the frame (ADR 0055).

### Monday.com work items

- `work_items: { provider: monday }` reads a Monday.com board item by ID
  (`--work-item 1234567890`) with `MONDAY_API_TOKEN`: its name, long-text
  columns, status and tags. The gate reads it again and stops an earlier
  decision when it changed (ADR 0033).

### Confluence and Notion pages as review context

- `vee review --context-page URL` (up to five) reads a Confluence (Cloud or
  Data Center) or Notion page named under `documentation` in `.vee.yaml`
  and sends its text to reviewers as untrusted context. Pages on other
  hosts are refused before any request; the review records each page's
  URL, title and digest under `documentation_context` (ADR 0055).
- `.vee.yaml`'s `documentation` may only name allowlisted credential
  variables, and a Confluence token is sent only once the person running
  Vee lists the site in `VEE_HOSTING_HOSTS`, as for Jira.

### Web search during review, opt-in and cited

- `web_search: true` on a reviewer lets a Claude Code or Codex reviewer
  use its own web search (Claude Code's `WebSearch`/`WebFetch` tools,
  Codex's `--search`). It is off by default, refused for other providers
  and in offline mode, and part of the configuration digest (ADR 0054).
- Reviewers cite the pages a finding relies on in `sources`; Vee keeps up
  to five distinct `https` URLs per finding, and pull request threads list
  them. Sources never affect the gate.

### Review sessions: reading order, notes and HTML

- `vee reviews session` adds `reading_order`: blocking changes first, then
  incomplete or moved ones, then by risk tier and open findings.
- `--note REVIEW=TEXT` attaches a note to a change, and `--html FILE`
  writes the session as one self-contained page.

### Pull requests with screenshots

- The pull request guide shows how to keep screenshot evidence out of the
  review scope with a narrow `review.exclude`, so a change with source and
  screenshots completes while source stays in scope (#95). A test covers a
  mixed change, `incomplete` by default and passing with the exclude.

### Goal presets in `vee init`

- `vee init --goal velocity|precision|recall|balanced` sets the review
  effort measured for that goal in `docs/guides/best-results.md`: low,
  medium, high, or auto (effort follows risk). It works with `--ci` too,
  and conflicts with `--effort`. The guided `vee init` names each effort
  choice by its goal.

### Topics and review time

- The walkthrough (`--describe`) names the change's topics from its
  changed paths (source, tests, docs, dependencies, ci, migrations,
  configuration) and an estimated review time from the changed lines, at
  a stated 300 lines an hour.
- `--labels` also keeps one `vee:topic:*` label per topic.

### Rule analytics from pull requests

- `vee rules effectiveness --pull-requests OWNER/REPO` adds, for each
  approved rule, Vee's findings in its category on the last closed pull
  requests: detected, gone by merge time, and merged while still reported
  (`merged_with_open_violation`).

### A local cross-repository index

- `vee repos index --repo <path> …` indexes the public definitions of
  related local checkouts at their heads into `.vee/repository-index.json`
  (`repository-index-v1`). `vee repos search <name>` lists where a name is
  defined and used across them (`repository-search-v1`) and marks
  checkouts that moved since.
- While an index exists, reviewers get the other checkouts' uses of the
  names a change defines or removes, as untrusted context, and the review
  records `repository_index_digest`. Nothing leaves the machine (ADR 0053).

### Analytics from pull requests, by repository or author

- `vee analytics pull-requests --repository OWNER/REPO …` reads the last
  closed pull requests of each repository and counts how people acted on
  Vee's findings: accepted (fixed by merge time or a thumbs-up), rejected
  (dismissed or a thumbs-down), and the acted-on and accepted rates with
  their denominators. Rows are per repository; `--by author` groups them
  by pull request author, the one opt-in analytics view that names people
  (ADR 0052). JSON follows `pull-request-analytics-v1`.

### Triage across repositories

- `vee triage --repository OWNER/REPO …` lists the open pull requests of
  one or more GitHub or GitLab repositories as a queue: who acts next,
  priority (from Vee's gate and risk labels and the review SLA), age,
  and whether the SLA (`--sla-hours`, default 24) is breached or the pull
  request is inactive (`--stale-hours`, default 72). It reads the host with
  your token and stores nothing. JSON follows `triage-v1` (ADR 0051).

### More standards sources and repository skills

- Reviewers and `vee standards` read `.windsurfrules` and
  `best_practices.md` at the root, `.windsurf/rules/*.md`, and
  `.github/instructions/*.instructions.md`, which apply only when their
  `applyTo` globs match a changed path.
- Repository skills, `.claude/skills/<name>/SKILL.md` and
  `.agents/skills/<name>/SKILL.md`, are review standards too
  (`repository_skill` in `vee standards`).

### Linked pull requests and issues as context

- `vee ci run --linked-context` (Action input `linked-context`, GitLab
  `VEE_LINKED_CONTEXT`) reads the pull requests and issues the
  description links to (`#12`, `owner/repo#12`, or their URLs on the same
  host; up to five) and gives them to reviewers as untrusted background.
  The review records each one's reference, title and digest under
  `linked_context`. They never affect the gate (ADR 0050).
- A GitHub work item may be a pull request: `--work-item OWNER/REPO#N`
  accepts the `/pull/N` page GitHub's issues API returns for one.

### How earlier findings fared

- Each finding in a review carries `finding_history`: how many earlier
  findings in its category people accepted (confirmed, actionable,
  resolved, fixed) or rejected (false positive, not actionable, refuted,
  dismissed), and a relevance of high, medium, low or unknown (fewer than
  three handled). It comes from this checkout's `.vee/` and, with `vee ci
  run --history-pull-requests <N>` (Action input `history-pull-requests`,
  GitLab `VEE_HISTORY_PULL_REQUESTS`), from Vee's threads on the last N
  closed pull requests. Published threads say it in one line. It never
  affects the gate.

### Guidance remembered from pull request comments

- `@vee remember <guidance>` from a person with write access notes a
  convention for this repository's reviews. Vee acknowledges it and changes
  nothing else. `vee rules candidates --pull-requests` lists it as a
  `pull_request_remember` candidate, which reviewers see only after a
  person approves it with `vee rules approve`. In a finding's thread it
  takes the finding's category (ADR 0031).

### Effort chosen by the change's risk

- `auto` effort, for this machine (`vee init --effort auto`, the Action's
  `effort: auto`) or for one review (`vee review --effort auto`, `vee ci
  run --effort auto`, MCP and the local UI's API), reviews a change that `vee
  risk` rates low, elevated or high at `low`, `medium` or `high` effort. A
  change whose risk cannot be measured is reviewed at `high`. The review
  records the tier and effort under `effort_routing`, and a gate check
  reapplies them.

### Questions in pull request comments

- `@vee ask <question>` answers a question about the pull request from
  the configured model. In a thread on a line it reads the code there
  (and the finding, in Vee's own threads); elsewhere it reads the pull
  request's diff, up to 32 KiB. Write access is required, forks are
  refused, the model gets no tools, and the answer never affects the gate
  (ADR 0049).

### Publishing to GitHub works against the real API

The first run of the GitHub hosted acceptance runbook found faults the
local fixtures could not:

- Requests now send a `User-Agent`. GitHub refused every request without
  one, which Vee reported as an authorization failure.
- A pull request's revision is its base and head commits. It included
  GitHub's ETag, which changes with any field of the pull request, so
  every publication failed as stale.
- Vee finds the review thread it just created: GitHub's GraphQL API names
  an App's bot without the `[bot]` its REST API adds.
- GitHub resolves a review thread only for a token with Contents write.
  When it refuses, Vee now updates the comment, leaves the thread open,
  finishes the publication and lists the thread under
  `resolution_refused`, instead of failing. The next publication tries
  again, so the thread is resolved once the permission is granted.
- A GraphQL error is reported with GitHub's message instead of a count.

### A consistency reviewer by default

- `vee init` adds a blocking `consistency` reviewer that reads the change
  line by line for copy-paste slips, callers not updated after a change,
  and comments or messages that contradict the code. It runs three times,
  and a finding blocks only when all three report it. Existing
  repositories are unchanged.
- `min_effort` on a reviewer skips it when this machine's effort or
  `vee review --effort` is below that level, and otherwise keeps the
  reviewer's own `samples` and `sample_quorum`. The consistency reviewer
  sets `min_effort: medium` (ADR 0048).

### Bitbucket Data Center

- `hosting.provider: bitbucket-data-center` (and `--provider
  bitbucket-data-center`) connects Vee to a self-hosted Bitbucket Data
  Center or Server, 8.9 or later. It needs `--host`; the token is read
  from `BITBUCKET_DC_TOKEN`.
- Pull request context, review issues, publication and webhooks work as
  for Bitbucket Cloud. Publication writes a build status, a summary
  comment and inline comments, and edits them in place when published
  again.
- `vee hosting publish --approval` gives and withdraws Vee's approval as
  a participant. Webhooks are verified with `X-Hub-Signature` at
  `/api/webhooks/bitbucket-data-center` (ADR 0047).

### The agent Stop hook in Codex

- The plugin's `SessionStart` and `Stop` hooks now run in Codex as well as
  Claude Code. `vee hooks run agent-stop` always prints a JSON object, `{}`
  when it has nothing to say, as Codex requires.

### Grouping sampled findings by meaning

- `sample_grouping: meaning` on a sampled reviewer matches its runs'
  reports by category and rationale wording as well as by location. It is
  opt-in; the default stays `location`.

### Measured agreement quorums

- `vee analytics quorum` recommends each sampled reviewer's
  `sample_quorum` from the findings people labelled. For every possible
  quorum it shows how many confirmed and rejected findings would block.
  It changes nothing, and gives no recommendation below 10 labels.

### Reasoning effort for providers

- `providers.<id>.reasoning_effort: low|medium|high` sets a reasoning
  model's effort: Claude CLI's `--effort`, Codex CLI's
  `model_reasoning_effort`, the OpenAI-compatible `reasoning_effort` field,
  or Ollama's `think` level. It is refused for
  provider kinds without such a setting, and it keys the review cache.

### Team analytics without a server

- `vee analytics aggregate <paths>` combines the JSON of `vee analytics`,
  `vee ci approvals` and `vee rules effectiveness` from several repositories
  into one report.
  - It covers gate outcomes, finding accuracy and actionability, approval
    agreement and override, cost, and rule effectiveness.
  - Rates are recomputed from summed counts and shown with their
    denominators.
  - Per-pull-request cases are left out, so no person is named.
- `--html <file>` writes the report as one self-contained page, with no
  script or external resources. JSON follows `team-analytics-v1`
  (ADR 0044).

### Review once, reuse in CI

- `vee reviews share <review> --private-key <key> --key-id <id>` signs a
  complete local review of committed changes and stores it as a Git note
  on its head (`refs/notes/vee-reviews`).
- `vee ci run` reuses it when the base branch's new `review_signers` lists
  the key. Files whose content is unchanged keep their findings with no
  model call. CI still runs its required verifications and decides the
  gate. The run's `reused_review` names the review and its signer
  (ADR 0043).

### The steward

- `vee steward --base <ref>` fixes what keeps the current branch from
  passing its gate: a merge conflict with the base, required verifications
  that fail, and blocking findings. The configured reviewer's model
  proposes each fix. Vee commits it and keeps it only when a new review is
  complete, adds no blocking finding, breaks no verification that passed,
  and shows the problem solved; otherwise it resets the branch to before
  the fix.
- A merge resolution is kept only when a required verification passes on
  the merged result. Kept fixes stay on the branch, unpushed, each with
  how to undo it.
- `steward.max_fixes` (default 5) bounds a run. The MCP tool `run_steward`
  needs `steward.agents: true`. JSON output follows `steward-run-v1`
  (ADR 0042).
- `@vee steward` on GitHub and GitLab runs the steward on the pull
  request's head. It also addresses review comments on lines from people
  with write access, pushes the fixes the reviews accept, and answers in
  each addressed thread with how to undo the commit.

### Approval on Bitbucket, Azure DevOps and Gerrit

- `vee hosting publish --approval` with `approval.mode: enforce` gives
  Vee's own approval on Bitbucket Cloud (an approval), Azure DevOps (a
  reviewer vote of 10) and Gerrit (a `Code-Review` vote at the highest
  value its account may give). It withdraws that approval from a change
  that no longer qualifies, and in observe mode. `--approval` is no longer
  refused on Gerrit. The receipt's `approval` field reports `given`,
  `kept`, `withdrawn` or `not_given`. `approval.require_owner_approval`
  and `approval.max_per_day` can't be evaluated on these hosts, so either
  one stops Vee from approving there (ADR 0041).

### Fixes

- Bitbucket pull requests report abbreviated commit hashes; Vee now
  resolves them, so publishing to Bitbucket no longer fails because the
  reviewed head never matches.
- `vee review --effort` now decides which reviewers run. A reviewer that
  this machine's lower effort skipped for being below its `min_effort`
  runs again when the review asks for that effort, with its own runs and
  agreement rule. A reviewer the configuration disabled stays off (#94).

### Signed and notarized macOS binaries

- Release builds sign the macOS binaries with a Developer ID and the
  hardened runtime, and notarize them with Apple, so Gatekeeper accepts a
  binary downloaded in a browser. `scripts/notarize-macos.py` checks every
  macOS archive's binary and fails the release when it is unsigned or Apple
  rejects it (ADR 0040).

### Releases signed with a maintainer key

- `scripts/release-signature.py sign` signs a published release's
  `sha256.sum` with a maintainer's SSH key, on the maintainer's machine,
  after checking every archive's digest and build provenance, and uploads
  `sha256.sum.sig`. `verify` checks the signature against
  `.github/release-signers` and then the archives' digests (ADR 0039).

### HTTPS for the webhook server

- `vee hosting webhook-serve --tls-cert --tls-key` serves HTTPS, and with
  `--allow-network` it may bind beyond loopback, including a wildcard
  address. Plaintext beyond loopback stays refused. A private key that
  other users can read is refused. The webhook server's `/api/health` now
  answers `{"status":"ok"}` on any host name and no longer names the
  repository path (ADR 0038).

### Reverted merges in the approval report

- `vee ci approvals` counts a pull request merged at a head Vee called
  eligible and reverted later as `reverted_after_eligible`, an override
  rather than agreement. Reverts are found in merged revert pull requests
  (`Reverts owner/repo#N`, `This reverts merge request !N`) and, in a clone,
  in `This reverts commit` messages on the checked-out branch. Cases name
  the reverting pull request or commit (ADR 0037).

### Findings carried on unchanged hunks

- In a file a push changed, hunks whose content is the same as at the last
  review keep their findings, moved with the hunk, and new findings there are
  dropped. Reviewers still get the whole file, with `carried_line_ranges`
  marking what was covered, and `changed_line_ranges` lists only the rest.
  Vee's record on the pull request keeps each file's hunks, and the review
  output's `carried.partial_paths` names such files (ADR 0036).

### Natural-language approval conditions

- `approval.conditions` names conditions, such as "changes the
  authentication flow", that a reviewer's model checks for each change.
  One that holds, or a missing answer, sends the change to a person; the
  gate is unaffected. The answer is stored with its model and digest
  (`condition-classification-v1`, storage schema 15) and carried in Vee's
  record on the pull request, so approval replays. `vee gate conditions`
  classifies locally (ADR 0035).
- The approval eligibility schema lists the `owner_approvals` and
  `conditions` stages.

### Owner approval before Vee approves

- `approval.require_owner_approval: true` makes Vee approve only once, for
  every changed file `CODEOWNERS` on the base assigns, one of its owners
  has approved the current head; team owners are checked for membership.
  `vee ci run` also runs on `pull_request_review`, so an owner's approval
  is picked up (ADR 0034).

### Jira and Linear work items

- `work_items` in `.vee.yaml` names Jira (Cloud or Data Center) or Linear,
  and `vee review --work-item PROJ-123` reads the issue from it. Issues are
  digest-bound and revalidated by `vee gate check`; a Jira acceptance field
  feeds acceptance traceability. A Jira site receives a token only once it
  is listed in `VEE_HOSTING_HOSTS` (ADR 0033).

### Pull request walkthrough

- `vee ci run --describe` (Action input `describe`, GitLab `VEE_DESCRIBE`)
  adds a walkthrough to Vee's summary: the risk tier, a Mermaid graph of
  what the change reaches with each edge labelled measured or heuristic, and
  a drafted description marked as unverified. It never affects the gate
  (ADR 0032).

### Learning from pull request feedback

- `vee rules candidates --pull-requests OWNER/REPO` reads closed pull
  requests on GitHub or GitLab. Dismissals, findings no longer reported at
  merge, and thumbs-up or thumbs-down on Vee's threads become weak labels.
  Rule candidates from them (`weak_candidates`) carry each signal's
  provenance, need five distinct findings, need a person's approval, and
  never affect the gate.
- A rule whose findings people keep rejecting is suspended automatically,
  with an audit event; `vee rules restore` puts it back. The rule approval
  schemas gain the `suspended` status and the `suspended` and `restored`
  events (storage schema 14).
- `vee rules export [--write REVIEW.md]` renders the active rules as a
  Markdown section that agents and editors read too (ADR 0031).

### GitLab parity

- On GitLab merge requests, `vee ci run` now keeps Vee's summary note with
  its review record, so later pushes are reviewed incrementally, and
  supports `--labels` and `--approve` (approve and unapprove, with the
  approval's history read from system notes).
- `@vee` commands work on GitLab through a Comments webhook that triggers a
  pipeline. Vee reads the comment back from the API instead of trusting the
  payload, and `@vee fix` pushes with `GL_TOKEN`.
- Vee posts as the token's user; `VEE_ACTOR_LOGIN` is no longer needed.
- `vee ci approvals --provider gitlab` reports on GitLab projects (ADR 0030).

### Security scanner presets

- `vee init` finds nox, gitleaks, semgrep and trivy on the machine and writes
  SARIF verification profiles for them, with `security` and `regulated`
  policy profiles that require them. In an existing repository it prints the
  configuration to add. osv-scanner is detected but not used: its SARIF has
  no result lines.
- `policy.automatic_approval: false` makes every change under that policy
  need a person; approval eligibility gains a `policy` stage. Packs can turn
  it off but never back on. The `regulated` profile sets it.
- `vee ci run` runs the verification profiles the policy requires before it
  reviews (ADR 0029).

### Repository standards in every review

- Reviewers now receive the repository's standards with every review:
  `REVIEW.md`, `AGENTS.md`, `CLAUDE.md` and `GEMINI.md` from each changed
  file's directories and the root, `.cursorrules`, Copilot instructions,
  `.cursor/rules/` and `.claude/rules/`, and documents listed under
  `review.standards` (optionally limited to changed paths). They are read
  from the change's base, most specific first, within
  `review.max_standards_bytes` (48 KiB by default; 0 turns this off).
- Each standard sent is recorded in the reviewer context with role
  `repository_standard`; `review-output-v2` gains `standards_digest` and the
  `truncated_source` context status. Incremental review carries nothing
  across a change of standards.
- `vee standards` also lists `REVIEW.md`, `.cursorrules` and configured
  documents (ADR 0028).

### Reviews while you work

- The Claude Code plugin reviews an agent's changes when it finishes a turn:
  its commits since the session started and its uncommitted changes. A
  blocking gate keeps the agent working with the findings, for at most three
  rounds per session; an incomplete review is only reported.
  `VEE_AGENT_REVIEW=off` turns it off
  ([ADR 0021](docs/adr/0021-reviews-at-hand-off-points.md)).
- `vee hooks install`, `uninstall` and `status` manage an optional Git
  `pre-push` hook that reviews the commits a push sends and stops the push
  when the gate blocks. It honours `core.hooksPath` and never replaces
  another tool's hook.
- Claude Code review sessions run with hooks turned off, so a reviewer never
  starts another review.

### Pull requests

- Incremental review after a push on GitHub: Vee's summary comment records
  what each review covered, and the next review sends reviewers only the
  changed files whose change differs. The earlier findings on the others are
  carried over, and the gate still covers the whole change. `vee ci run
  --full`, the Action's `full-review` input and `@vee review` review
  everything ([ADR 0022](docs/adr/0022-incremental-review-after-a-push.md)).
- `vee ci run` posts one summary comment per pull request and edits it after
  each review.
- `@vee fix` in a finding's thread asks the reviewer's model for a fix to the
  finding's file. Vee reviews the fixed head and pushes the fix as one commit
  only when the finding is gone and nothing new blocks, then replies with how
  to revert it ([ADR 0023](docs/adr/0023-fixes-from-pull-request-comments.md)).
  The workflow `vee init --ci github` writes gives the comment job
  `contents: write`.
- `vee ci run --labels` keeps `vee:gate:*` and `vee:risk:*` labels on GitHub
  pull requests. `--approve` approves an eligible head and withdraws Vee's
  approvals that a push or a later review made stale
  ([ADR 0024](docs/adr/0024-approval-and-risk-on-the-pull-request.md)).
- `approval.mode: observe | enforce`. In observe mode, the default, `--approve`
  records Vee's verdict in its summary comment and approves nothing.
  `vee ci approvals --repository OWNER/REPO` compares the verdicts on closed
  GitHub pull requests with what people did, with agreement and override
  rates ([ADR 0025](docs/adr/0025-observe-mode-for-approvals.md)).
- `@vee fix all` fixes up to five open findings in turn. Vee keeps each fix
  the review accepts and pushes the kept fixes together, one commit per
  finding ([ADR 0027](docs/adr/0027-fixing-every-open-finding.md)).
- Approval guards `approval.never_owners`, a new `owners` stage that reads
  `CODEOWNERS` from the base, and `approval.max_per_day`, a limit on Vee's
  approvals in enforce mode
  ([ADR 0026](docs/adr/0026-owner-guards-and-a-daily-limit-for-approvals.md)).

### Fixes

- A failed reviewer's outcome now says why (`detail`, shortened). For the
  Claude Code CLI, that is the reason from its error result, not only its
  exit status.
- The historical benchmark reports a case where no reviewer completed as
  `no_reviewer_completed`, with each reviewer's failure, rather than as a
  context-coverage gap.
- Go and TypeScript language-server queries wait up to 15 seconds each,
  within the 45-second total, so a cold or busy machine does not lose
  semantic references.
- Tests no longer read the developer's own Vee configuration.
- `vee hosting publish` and attestations compare a base-and-worktree review
  with the commit the way git does: only the owner's execute bit counts.
  Before, files left at 0664 or 0600 by the umask (the default on many
  Linux setups) made a fully committed review look uncommitted, so
  publishing was refused and attestations lost their commit subject.
- `vee doctor` shows a reviewer that `.vee.yaml` switches off as
  `disabled` instead of `fails`. It is shown as a problem only when policy
  still requires it.

### Security

- serde_json 1.0.157, which fixes RUSTSEC-2026-0649 (a `RawValue`
  deserialized from a map skipped JSON validation), RUSTSEC-2026-0650
  (stack overflow when parsing untrusted input into a `Value`) and
  RUSTSEC-2026-0659.

## 0.1.0 — 2026-11-25

First release. Install a release binary with the shell or PowerShell
installer attached to the release, use the `ghcr.io/klarlabs-studio/vee`
container image in CI, or build from a checkout with
`cargo install --path crates/vee-cli --locked`; see
[docs/release.md](docs/release.md). Release archives come with checksums and
build provenance.

### Review

- Local review of a change scope (`--base`, `--commit`, `--staged`,
  `--working-tree`) with configured reviewers, saved to a local store with
  snapshot identity, evidence and per-reviewer context provenance.
- AI backends: local Ollama (`ollama_native`) and OpenAI-compatible servers,
  and the Codex, Claude Code, Antigravity (`agy`) and Gemini CLIs, reusing
  their existing logins. `vee providers detect`, `vee init` and `vee doctor`
  set them up and check them.
- Review effort (`effort: low | medium | high`, `vee review --effort`): a
  reviewer runs 1, 3 or 5 times, findings are merged by location, and a
  finding blocks only when a majority of runs reported it
  ([ADR 0008](docs/adr/0008-reviewer-sampling.md)).
- Advisory reviewers (`advisory: true`) whose findings are shown but never
  block, and an opt-in architecture reviewer written by `vee init`
  ([ADR 0009](docs/adr/0009-advisory-reviewers-and-analyzer-split.md)).
- A `focused` strategy for small local models: one file at a time, reasoning
  first, findings located by a quoted changed line
  ([ADR 0007](docs/adr/0007-focused-review-strategy.md)).
- Impact analysis that adds related source to each review, ranked with
  production references before tests. Names are resolved within their scope
  ([ADR 0012](docs/adr/0012-scoped-name-resolution-for-impact.md)), and files
  that changed together in history are a second signal
  ([ADR 0013](docs/adr/0013-co-change-history-as-a-second-impact-signal.md)).
- Snapshot exploration: reviewers on Claude Code can list, read and search
  the unchanged code of the reviewed snapshot through budgeted, read-only
  tools, limited to each reviewer's own paths and a deny list of secrets
  ([ADR 0017](docs/adr/0017-reviewers-explore-the-review-snapshot.md)).
- A fixed finding rubric: one defect per finding, and severity set by
  consequence ([ADR 0018](docs/adr/0018-fixed-finding-rubric-and-severity-floors.md)).
- A guided `vee init` that detects the AI backends on this machine and, in a
  terminal, asks which one, which model and which effort to use, with
  guidance from the measured results
  ([best results](docs/guides/best-results.md)). The provider and effort are
  recorded for this machine, outside the repository.
- An opt-in, advisory task-alignment reviewer that checks a change against
  its linked work item.
- Live progress: the terminal, MCP progress notifications and the dashboard
  show which reviewer runs have finished.
- Usage limits: when a provider reports a usage, quota or rate limit, its
  remaining runs are skipped and recorded as `rate_limited`, and the review
  is incomplete.
- Context for larger changes: every changed file first gets its bounded diff,
  and leftover budget upgrades diffs to full contents, so a few large files
  no longer crowd later files out of the reviewer's context.

### Gates, evidence and policy

- Deterministic gate decisions with replayable inputs, waivers, protected
  policy and policy profiles.
- Changed files that no reviewer received are listed as `unreviewed_paths`
  and, by default, leave the gate `incomplete`; `policy.on_unreviewed: allow`
  only reports them
  ([ADR 0010](docs/adr/0010-unreviewed-changes-leave-the-gate-incomplete.md)).
- Trusted verification profiles, including SARIF analyzers such as security
  scanners, whose results on changed lines can block
  ([ADR 0002](docs/adr/0002-trusted-analyzers-block-the-gate.md)).
- Evidence bundles, Ed25519 signing, and in-toto attestations of gate
  decisions ([ADR 0004](docs/adr/0004-gate-decisions-as-in-toto-attestations.md)).
- Digest-pinned policy packs that can only tighten policy
  ([ADR 0003](docs/adr/0003-policy-packs-pinned-and-tighten-only.md)).
- Severity floors: paths or categories whose findings are evaluated at no
  less than a minimum severity, from the repository, packs or the protected
  policy ([ADR 0018](docs/adr/0018-fixed-finding-rubric-and-severity-floors.md)).
- Change risk as explained tiers (`low`, `elevated`, `high`) with the
  factors behind them
  ([ADR 0014](docs/adr/0014-change-risk-as-explained-tiers.md)).
- Approval eligibility (`vee gate approval`): staged checks of whether a
  passing change may be approved without a person, and an approval check
  published with `vee hosting publish --approval`
  ([ADR 0015](docs/adr/0015-layered-approval-eligibility.md)).
- Review sessions (`vee reviews session`): several saved reviews, such as
  one coding-agent session's commits, even across repositories
  (`REPO:REVIEW_ID`), with a gate per change and one verdict
  ([ADR 0016](docs/adr/0016-review-sessions-keep-per-change-gates.md)).

### Workflows

- MCP stdio server and coding-agent skills for review, context, finding
  resolution, patch proposals, missing-test recommendations and PR drafts.
  A plugin (`plugins/vee`) installs the skills and the MCP server in Claude
  Code and in Codex.
  Every MCP tool declares an output schema, and saved reviews, verification
  runs and finding feedback can be listed over MCP as on the CLI.
- Finding lifecycle, feedback, feedback-mined rule candidates with human
  approval, and local quality analytics. Finding tasks and work packages
  carry the changed hunk around the flagged line.
- Patch proposals: an agent's fix is validated in a sandbox and saved under a
  digest. Applying it needs a person to confirm at a terminal; a patch may
  not change Vee configuration, CI definitions or Git hooks, make a file
  executable, or link outside the repository.
- Local web dashboard on a loopback address, opened with a per-run access
  token that every API request must carry, with a review queue that names
  each review's next action, and a finding drawer showing the reviewed
  source, evidence and verification runs. The drawer copies a snapshot-bound
  work package for a coding agent. Findings a later review of the same base
  no longer reports are marked outdated. Vee keeps the reviewed source of
  files with findings under `.vee/`, so the drawer still shows it after the
  file changes.
- Optional hosting adapters for GitHub, GitLab, Bitbucket, Azure DevOps and
  Gerrit (context and publication). They are tested against mock servers;
  live installation acceptance is still open. A hosting credential goes only to
  the provider's public service or to a host named with `--host`,
  `--api-base` or `VEE_HOSTING_HOSTS`, never to one set only in `.vee.yaml`.
  When a finding moves to another line, its old thread is resolved and a new
  one opens; threads of fixed findings are resolved.

### Pull requests in CI

- `vee ci run` reviews the pull request a GitHub Actions or GitLab CI job
  runs for, publishes the check and finding threads, and exits with the gate
  ([ADR 0019](docs/adr/0019-reviews-on-pull-requests-run-in-the-teams-ci.md)).
- A GitHub Action (`klarlabs-studio/vee`) and a GitLab CI template that
  install a pinned release and run `vee ci run`.
- `vee init --ci github|gitlab` writes a pipeline that uses them, pinned to
  this release, with an API-key provider ([guide](docs/guides/pull-requests.md)).
- Commands in pull request comments on GitHub (`vee ci command`):
  `@vee review`, `status`, `explain`, `dismiss`, `waive` and `help`. Only
  people with write access can run them, waivers also need code ownership
  from the base branch's `CODEOWNERS`, and commands that load the
  repository's configuration are refused on forks
  ([ADR 0020](docs/adr/0020-commands-in-pull-request-comments.md)).
- A reviewer may return a fix with a finding. It is posted as a suggestion
  that can be committed from the pull request on GitHub and GitLab, and as a
  diff on other hosts, after Vee checks that it replaces lines of the diff
  ([guide](docs/guides/pull-requests.md#suggested-fixes)).

### CLI and MCP output

- The CLI and the MCP server run the same operations and show the same view
  of each result ([ADR 0011](docs/adr/0011-shared-presentation-for-cli-and-mcp.md)).
  The terminal gets aligned, colored text; MCP gets that view as Markdown,
  with the full JSON document as structured content.
- `--color auto|always|never` on every command. `auto` colors only a
  terminal and honors `NO_COLOR`, `CLICOLOR` and `CLICOLOR_FORCE`. Status
  symbols (`✔ ✖ ▲ ● ·`) keep the meaning visible without color.
- `--output json` follows the published schemas in [schemas/](schemas/).
  Text output is for people and is not a stable interface.

### Measured quality

On a local historical-defect benchmark (Claude Sonnet through Claude Code),
strict recall was 59% at `low`, 76% at `medium` and 82% at `high` effort,
with no false blocks on 21 presumed-clean changes. The corpus is small (17
private and 9 public defect cases); see
[docs/local-historical-review-benchmark.md](docs/local-historical-review-benchmark.md)
for method and limits.

### Known limitations

- The Antigravity and Gemini CLI adapters pass the prompt as an argument and
  reject review requests over 100,000 bytes.
- A `focused` review cannot split a single file larger than the model's
  input budget.
- Configuration is parsed with `serde_yaml` 0.9, which is no longer
  maintained; a replacement is planned.
- Finding categories are free text, so a category severity floor applies only
  when the reviewer uses the floor's exact category name.
- Review time grows with the number of changed files: Vee runs a Git diff
  and a base read per changed file and reviewer. A 100-file change in a
  5,000-file repository took about 5 s with a release build, excluding
  provider time ([baseline](docs/performance-baseline-2026-11-21.json)).
