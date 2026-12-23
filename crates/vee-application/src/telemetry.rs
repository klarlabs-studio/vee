//! A saved review as an OpenTelemetry trace, in OTLP/HTTP JSON (ADR 0060).
//!
//! Counts, identifiers, models, statuses and durations only: no source,
//! finding text, path or prompt.

use anyhow::{Context, Result};
use serde::Serialize;
use sha2::{Digest, Sha256};

const SCOPE: &str = "vee";

/// What a trace says about one reviewer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewerSpan {
    pub reviewer_id: String,
    pub status: String,
    pub provider_id: String,
    pub provider_kind: String,
    pub model: Option<String>,
    pub duration_ms: Option<u64>,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
}

/// What a trace says about a review.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraceInput {
    pub review_id: String,
    pub snapshot_id: String,
    pub gate_status: String,
    pub findings: usize,
    pub blocking_findings: usize,
    pub analysis_complete: bool,
    pub changed_files: usize,
    pub reviewers: Vec<ReviewerSpan>,
    /// When the review was saved, in Unix nanoseconds.
    pub ended_at_unix_nanos: u128,
}

impl TraceInput {
    pub fn from_review(review: &crate::ReviewResult, ended_at_unix_nanos: u128) -> Self {
        let kind = |kind: vee_core::ProviderKind| {
            serde_json::to_value(kind)
                .ok()
                .and_then(|value| value.as_str().map(str::to_owned))
                .unwrap_or_default()
        };
        Self {
            review_id: review.review_id.clone(),
            snapshot_id: review.snapshot_id.clone(),
            gate_status: serde_json::to_value(review.gate.status)
                .ok()
                .and_then(|value| value.as_str().map(str::to_owned))
                .unwrap_or_default(),
            findings: review.findings.len(),
            blocking_findings: review.gate.blocking_findings.len(),
            analysis_complete: review.analysis_complete,
            changed_files: review.change_set.files.len(),
            reviewers: review
                .reviewer_outcomes
                .iter()
                .map(|outcome| ReviewerSpan {
                    reviewer_id: outcome.reviewer_id.clone(),
                    status: outcome.status.clone(),
                    provider_id: outcome.provider_id.clone(),
                    provider_kind: kind(outcome.provider_kind),
                    model: outcome.model.clone(),
                    duration_ms: outcome.duration_ms,
                    input_tokens: outcome.usage.as_ref().and_then(|usage| usage.input_tokens),
                    output_tokens: outcome.usage.as_ref().and_then(|usage| usage.output_tokens),
                })
                .collect(),
            ended_at_unix_nanos,
        }
    }
}

fn hex_id(seed: &str, bytes: usize) -> String {
    Sha256::digest(seed.as_bytes())[..bytes]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn string(key: &str, value: &str) -> serde_json::Value {
    serde_json::json!({"key": key, "value": {"stringValue": value}})
}

fn int(key: &str, value: u64) -> serde_json::Value {
    // OTLP JSON carries 64-bit integers as strings.
    serde_json::json!({"key": key, "value": {"intValue": value.to_string()}})
}

fn boolean(key: &str, value: bool) -> serde_json::Value {
    serde_json::json!({"key": key, "value": {"boolValue": value}})
}

/// The trace for `input`: a review span and a span per reviewer. IDs derive
/// from the review ID, so the same review always gives the same spans.
pub fn trace(input: &TraceInput) -> serde_json::Value {
    const MS: u128 = 1_000_000;
    let end = input.ended_at_unix_nanos;
    let trace_id = hex_id(&format!("vee-trace\0{}", input.review_id), 16);
    let root_id = hex_id(&format!("vee-review\0{}", input.review_id), 8);
    let longest = input
        .reviewers
        .iter()
        .filter_map(|reviewer| reviewer.duration_ms)
        .max()
        .unwrap_or(0);
    let mut spans = vec![serde_json::json!({
        "traceId": trace_id,
        "spanId": root_id,
        "name": "vee.review",
        "kind": 1,
        "startTimeUnixNano": end.saturating_sub(u128::from(longest) * MS).to_string(),
        "endTimeUnixNano": end.to_string(),
        "attributes": [
            string("vee.review.id", &input.review_id),
            string("vee.snapshot.id", &input.snapshot_id),
            string("vee.gate.status", &input.gate_status),
            int("vee.findings.count", input.findings as u64),
            int("vee.findings.blocking", input.blocking_findings as u64),
            int("vee.changed_files", input.changed_files as u64),
            boolean("vee.analysis_complete", input.analysis_complete),
        ],
        "status": {"code": if input.analysis_complete { 1 } else { 2 }},
    })];
    for (index, reviewer) in input.reviewers.iter().enumerate() {
        let mut attributes = vec![
            string("vee.reviewer.id", &reviewer.reviewer_id),
            string("vee.reviewer.status", &reviewer.status),
            string("vee.provider.id", &reviewer.provider_id),
            string("vee.provider.kind", &reviewer.provider_kind),
        ];
        if let Some(model) = &reviewer.model {
            attributes.push(string("gen_ai.request.model", model));
        }
        if let Some(tokens) = reviewer.input_tokens {
            attributes.push(int("gen_ai.usage.input_tokens", tokens));
        }
        if let Some(tokens) = reviewer.output_tokens {
            attributes.push(int("gen_ai.usage.output_tokens", tokens));
        }
        let failed = !matches!(
            reviewer.status.as_str(),
            "completed" | "cached" | "carried" | "skipped" | "no_changed_files"
        );
        spans.push(serde_json::json!({
            "traceId": trace_id,
            "spanId": hex_id(&format!("vee-reviewer\0{}\0{index}\0{}", input.review_id, reviewer.reviewer_id), 8),
            "parentSpanId": root_id,
            "name": "vee.reviewer",
            "kind": 3,
            "startTimeUnixNano": end
                .saturating_sub(u128::from(reviewer.duration_ms.unwrap_or(0)) * MS)
                .to_string(),
            "endTimeUnixNano": end.to_string(),
            "attributes": attributes,
            "status": {"code": if failed { 2 } else { 1 }},
        }));
    }
    serde_json::json!({
        "resourceSpans": [{
            "resource": {"attributes": [
                string("service.name", "vee"),
                string("service.version", env!("CARGO_PKG_VERSION")),
            ]},
            "scopeSpans": [{
                "scope": {"name": SCOPE, "version": env!("CARGO_PKG_VERSION")},
                "spans": spans,
            }],
        }],
    })
}

/// Unix nanoseconds of a store time, `YYYY-MM-DD HH:MM:SS` in UTC.
pub fn store_time_nanos(text: &str) -> Option<u128> {
    let (date, time) = text.trim().split_once([' ', 'T'])?;
    let mut date = date.split('-').map(|part| part.parse::<i64>().ok());
    let (year, month, day) = (date.next()??, date.next()??, date.next()??);
    let mut time = time.trim_end_matches('Z').split(':').map(|part| {
        part.split('.')
            .next()
            .and_then(|whole| whole.parse::<i64>().ok())
    });
    let (hour, minute, second) = (time.next()??, time.next()??, time.next()??);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Days from the civil date (Howard Hinnant's algorithm).
    let shifted = if month <= 2 { year - 1 } else { year };
    let era = shifted.div_euclid(400);
    let year_of_era = shifted - era * 400;
    let month_index = (month + 9) % 12;
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    let seconds = days * 86_400 + hour * 3_600 + minute * 60 + second;
    u128::try_from(seconds)
        .ok()
        .map(|seconds| seconds * 1_000_000_000)
}

/// Where traces go, from the standard OpenTelemetry variables.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub url: url::Url,
    pub headers: Vec<(String, String)>,
}

/// The traces endpoint the environment names, if any.
pub fn endpoint_from_env(env: &dyn Fn(&str) -> Option<String>) -> Result<Option<Endpoint>> {
    let set = |name: &str| env(name).filter(|value| !value.trim().is_empty());
    let url = match (
        set("OTEL_EXPORTER_OTLP_TRACES_ENDPOINT"),
        set("OTEL_EXPORTER_OTLP_ENDPOINT"),
    ) {
        (Some(traces), _) => traces,
        (None, Some(base)) => format!("{}/v1/traces", base.trim_end_matches('/')),
        (None, None) => return Ok(None),
    };
    let url =
        url::Url::parse(&url).with_context(|| format!("the OTLP endpoint is not a URL: {url}"))?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        anyhow::bail!("the OTLP endpoint must be an http(s) URL without credentials; put them in OTEL_EXPORTER_OTLP_HEADERS");
    }
    let headers = set("OTEL_EXPORTER_OTLP_HEADERS")
        .map(|value| {
            value
                .split(',')
                .filter(|pair| !pair.trim().is_empty())
                .map(|pair| {
                    let (name, value) = pair.split_once('=').ok_or_else(|| {
                        anyhow::anyhow!("OTEL_EXPORTER_OTLP_HEADERS entries are name=value")
                    })?;
                    Ok((percent_decode(name.trim()), percent_decode(value.trim())))
                })
                .collect::<Result<Vec<_>>>()
        })
        .transpose()?
        .unwrap_or_default();
    Ok(Some(Endpoint { url, headers }))
}

fn percent_decode(text: &str) -> String {
    let hex = |byte: u8| (byte as char).to_digit(16).map(|digit| digit as u8);
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 3 <= bytes.len() {
            if let (Some(high), Some(low)) = (hex(bytes[index + 1]), hex(bytes[index + 2])) {
                decoded.push(high * 16 + low);
                index += 3;
                continue;
            }
        }
        decoded.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

/// Whether `endpoint` is on this machine.
pub fn is_loopback(endpoint: &Endpoint) -> bool {
    matches!(
        endpoint.url.host_str(),
        Some("127.0.0.1" | "localhost" | "[::1]" | "::1")
    )
}

/// Post `trace` to `endpoint`.
pub fn send(endpoint: &Endpoint, trace: &serde_json::Value) -> Result<()> {
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let mut request = client
        .post(endpoint.url.clone())
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(serde_json::to_vec(trace)?);
    for (name, value) in &endpoint.headers {
        request = request.header(name.as_str(), value.as_str());
    }
    let response = request
        .send()
        .with_context(|| format!("sending the trace to {}", endpoint.url))?;
    if !response.status().is_success() {
        anyhow::bail!("the OTLP endpoint answered HTTP {}", response.status());
    }
    Ok(())
}

/// What `vee telemetry export` did.
#[derive(Clone, Debug, Serialize)]
pub struct TraceExport {
    pub schema_version: u32,
    pub review_id: String,
    pub trace_id: String,
    pub spans: usize,
    /// `file` or `otlp`.
    pub destination: String,
    /// The file written or the endpoint posted to.
    pub target: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input() -> TraceInput {
        TraceInput {
            review_id: "review-1".into(),
            snapshot_id: "sha256:s".into(),
            gate_status: "block".into(),
            findings: 3,
            blocking_findings: 1,
            analysis_complete: true,
            changed_files: 4,
            reviewers: vec![
                ReviewerSpan {
                    reviewer_id: "correctness".into(),
                    status: "completed".into(),
                    provider_id: "default".into(),
                    provider_kind: "claude_cli".into(),
                    model: Some("sonnet".into()),
                    duration_ms: Some(12_000),
                    input_tokens: Some(9_000),
                    output_tokens: Some(400),
                },
                ReviewerSpan {
                    reviewer_id: "security".into(),
                    status: "failed".into(),
                    provider_id: "default".into(),
                    provider_kind: "claude_cli".into(),
                    model: None,
                    duration_ms: Some(3_000),
                    input_tokens: None,
                    output_tokens: None,
                },
            ],
            ended_at_unix_nanos: 1_765_000_000_000_000_000,
        }
    }

    fn attribute<'a>(span: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
        span["attributes"]
            .as_array()?
            .iter()
            .find(|attribute| attribute["key"] == key)
            .map(|attribute| &attribute["value"])
    }

    #[test]
    fn a_review_is_a_span_with_a_child_per_reviewer() {
        let trace = trace(&input());
        let spans = trace["resourceSpans"][0]["scopeSpans"][0]["spans"]
            .as_array()
            .unwrap();
        assert_eq!(spans.len(), 3);
        let (root, correctness, security) = (&spans[0], &spans[1], &spans[2]);
        assert_eq!(root["name"], "vee.review");
        assert_eq!(root["traceId"].as_str().unwrap().len(), 32);
        assert_eq!(root["spanId"].as_str().unwrap().len(), 16);
        assert_eq!(correctness["parentSpanId"], root["spanId"]);
        assert_eq!(correctness["traceId"], root["traceId"]);
        assert_eq!(
            attribute(root, "vee.gate.status").unwrap()["stringValue"],
            "block"
        );
        assert_eq!(
            attribute(root, "vee.findings.blocking").unwrap()["intValue"],
            "1"
        );
        // The review lasts as long as its longest reviewer.
        assert_eq!(root["startTimeUnixNano"], "1764999988000000000");
        assert_eq!(correctness["startTimeUnixNano"], "1764999988000000000");
        assert_eq!(security["startTimeUnixNano"], "1764999997000000000");
        assert_eq!(
            attribute(correctness, "gen_ai.usage.input_tokens").unwrap()["intValue"],
            "9000"
        );
        assert_eq!(
            attribute(correctness, "gen_ai.request.model").unwrap()["stringValue"],
            "sonnet"
        );
        assert_eq!(correctness["status"]["code"], 1);
        assert_eq!(
            security["status"]["code"], 2,
            "a failed reviewer is an error"
        );
        assert!(attribute(security, "gen_ai.request.model").is_none());
        // The same review always gives the same IDs.
        assert_eq!(super::trace(&input()), trace);
        // No text from the change.
        let text = trace.to_string();
        assert!(!text.contains("rationale") && !text.contains("path"));
    }

    #[test]
    fn store_times_are_utc() {
        assert_eq!(store_time_nanos("1970-01-01 00:00:00"), Some(0));
        assert_eq!(
            store_time_nanos("2026-12-06 10:30:15"),
            Some(1_796_553_015 * 1_000_000_000)
        );
        assert_eq!(
            store_time_nanos("2026-12-06T10:30:15Z"),
            store_time_nanos("2026-12-06 10:30:15")
        );
        assert_eq!(store_time_nanos("yesterday"), None);
    }

    #[test]
    fn the_endpoint_and_its_headers_come_from_the_standard_variables() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| (*value).to_owned())
            }
        };
        assert_eq!(endpoint_from_env(&env(&[])).unwrap(), None);
        let base = endpoint_from_env(&env(&[
            (
                "OTEL_EXPORTER_OTLP_ENDPOINT",
                "https://otel.example.com:4318/",
            ),
            (
                "OTEL_EXPORTER_OTLP_HEADERS",
                "x-api-key=s%3Dcret, tenant=acme",
            ),
        ]))
        .unwrap()
        .unwrap();
        assert_eq!(base.url.as_str(), "https://otel.example.com:4318/v1/traces");
        assert_eq!(
            base.headers,
            [
                ("x-api-key".to_owned(), "s=cret".to_owned()),
                ("tenant".to_owned(), "acme".to_owned())
            ]
        );
        assert!(!is_loopback(&base));
        let traces = endpoint_from_env(&env(&[
            ("OTEL_EXPORTER_OTLP_ENDPOINT", "https://ignored.example.com"),
            (
                "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT",
                "http://localhost:4318/custom",
            ),
        ]))
        .unwrap()
        .unwrap();
        assert_eq!(traces.url.as_str(), "http://localhost:4318/custom");
        assert!(is_loopback(&traces));
        assert!(endpoint_from_env(&env(&[(
            "OTEL_EXPORTER_OTLP_ENDPOINT",
            "https://u:p@x.example"
        )]))
        .is_err());
        assert!(endpoint_from_env(&env(&[
            ("OTEL_EXPORTER_OTLP_ENDPOINT", "https://x.example"),
            ("OTEL_EXPORTER_OTLP_HEADERS", "novalue"),
        ]))
        .is_err());
    }
}
