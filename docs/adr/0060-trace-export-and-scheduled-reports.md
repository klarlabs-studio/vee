# ADR 0060: Trace export and scheduled reports

- **Status:** Accepted
- **Date:** 2026-12-06

## Context

Teams watch their review tooling where they watch everything else: in an
OpenTelemetry backend, and in a regular report. Hosted reviewers export
traces of their runs and send scheduled analytics. Vee kept its timings and
token use in the review it saves, and printed analytics on request, but
exported nothing and ran nothing on a schedule.

## Decision

**`vee telemetry export`** turns one saved review (the newest by default,
or `--review ID`) into an OTLP/HTTP JSON trace:

- a `vee.review` span with the gate status, finding counts, changed files
  and whether the analysis completed;
- one `vee.reviewer` child span per reviewer, with its status, provider,
  model and token counts under the OpenTelemetry GenAI names
  (`gen_ai.request.model`, `gen_ai.usage.input_tokens`,
  `gen_ai.usage.output_tokens`), and an error status when it failed.

The trace ID and span IDs derive from the review ID, so exporting the same
review twice sends the same spans. Spans end when the review was saved;
each reviewer span lasts its measured wall-clock time, and the review span
the longest of them. A trace holds no source, finding text, path or
prompt: counts, identifiers, models, statuses and durations only.

**Where it goes.** `--file PATH` writes the trace and sends nothing. Without
it, Vee posts to the standard endpoint variables
(`OTEL_EXPORTER_OTLP_TRACES_ENDPOINT`, or `OTEL_EXPORTER_OTLP_ENDPOINT` with
`/v1/traces`), with headers from `OTEL_EXPORTER_OTLP_HEADERS`, so collector
credentials stay in the environment. Nothing is exported unless the command
runs: there is no background telemetry. Offline mode allows only a file or
a loopback endpoint.

**Scheduled reports.** `vee analytics pull-requests --markdown FILE` writes
the report as Markdown as well. `integrations/github/vee-report.yml` is a
workflow template that runs it every Monday into the job summary, by
repository and by author, with the workflow's token.

## Consequences

- Review latency, failures and token use appear next to a team's other
  services, without a Vee server.
- Times are as precise as the saved review: the save time and measured
  durations, not a live trace of every step.
- The report template uses GitHub's schedule; other CI systems can run the
  same command.
