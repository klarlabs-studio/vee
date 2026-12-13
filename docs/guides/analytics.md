# Analytics and feedback

Vee keeps everything it measures in the repository's `.vee/` directory. No
server is involved, and no person is ranked.

## Repository analytics

Run `vee analytics` for repository-local counts of saved reviews, each review's latest gate decision, finding lifecycle/severity, persisted verification outcomes by profile, recognized test failure/retry/flaky events in saved verification logs, explicit reviewed feedback labels, provider adapter latency, and token usage. Provider latency reports sample counts and nearest-rank p50/p95 wall-clock duration over the latest 500 reviews; it excludes cached outcomes, review preparation, and policy evaluation, and does not represent model compute time. Provider-reported token counts are aggregated when available (currently OpenAI-compatible API, Gemini CLI, Claude CLI, and Codex CLI JSONL responses). Optional user-maintained per-model token prices in `.vee.yaml` enable informational USD estimates; estimates require explicit input/output usage and a matching model rate, exclude cache-tier pricing and billing adjustments, and never affect review gates. Test event totals are observations from saved artifacts, not complete CI denominators or a flaky-test rate. JSON also reports observed finding-accuracy and actionability rates among uniquely labeled finding/snapshot pairs. Contradictory labels are excluded from each denominator and counted as disputed; these rates describe only reviewed occurrences and are not population estimates. Use `vee analytics --output json` for the versioned [quality-analytics-v9](../../schemas/quality-analytics-v9.schema.json) contract.

For a whole team, run `vee analytics aggregate <files or directories>` over the JSON of `vee analytics`, `vee ci approvals` and `vee rules effectiveness` collected from several repositories, for example as CI artifacts. It sums the counts and recomputes each rate from the summed numerator and denominator, and shows both. It covers gate outcomes, finding accuracy, approval agreement and override, cost, and rule effectiveness. No person is named. `--html report.html` also writes the report as one self-contained page. JSON follows [team-analytics-v1](../../schemas/team-analytics-v1.schema.json) ([ADR 0044](../adr/0044-team-analytics-without-a-server.md)).

Configure prices using the exact model identifier recorded by the provider adapter; Vee does not fetch or update rates:

```yaml
providers:
  codex:
    kind: codex_cli
    executable: codex
    pricing:
      model-id-from-provider:
        input_usd_per_million: 2.5
        output_usd_per_million: 10
```

Record explicit feedback separately from lifecycle state with `vee findings feedback set FINDING_ID --snapshot SNAPSHOT_ID --label confirmed|false-positive|actionable|not-actionable --reason "..." --reviewer "..."`; retrieve it later with `vee findings feedback list [--finding FINDING_ID]`. The snapshot must be one where the finding occurred; repeating the exact same label is idempotent. Feedback labels are attributed records, not authenticated identities or gate inputs. MCP clients can use `record_finding_feedback`; analytics count the labels but do not infer precision/recall from them. JSON for each saved record follows [finding-feedback-v1.schema.json](../../schemas/finding-feedback-v1.schema.json).

## The local UI's Insights view

The local UI's **Insights** view charts saved reviews using each review's latest gate decision and showing reviews without a gate separately. Provider latency compares measured adapter p50/p95 durations and daily history across the latest 2,000 reviews with measured, unmeasured, and failed sample counts; exports include the selected date/provider measurements and history coverage. These values exclude cached outcomes, preparation, and gate evaluation and do not represent model compute time. Choose the 7 or 14 latest active dates, or set a custom inclusive start/end date range. Save named filter and date-range views in the current browser profile for this local Vee instance. Gate trend date filters apply to the available latest 500 saved reviews; exports record the date bounds and completeness state. Finding severity shows current unique findings; feedback is shown only as explicit label counts. Export JSON or CSV from Insights to retain the displayed gate trend window alongside full severity/feedback counts and completeness notes. The dashboard never treats unlabeled findings as accepted/rejected feedback or presents those counts as a quality rate.
