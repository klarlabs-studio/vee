//! Where a review's time and input go (#164): each provider run of a
//! reviewer, and what its request consists of.

use serde::{Deserialize, Serialize};

/// One provider run of a reviewer: a sample, or the single run of an
/// unsampled reviewer.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SampleRun {
    /// Which sample, from 0; 0 for an unsampled reviewer.
    pub index: u32,
    /// `completed`, `failed`, `cached` (answered from the provider cache),
    /// `skipped` (its provider reported a usage or rate limit earlier in the
    /// review) or `not_started` (cancelled before it began). Only `completed`
    /// and `failed` runs reached a provider, and only they have times.
    pub status: String,
    /// When the run started, in milliseconds after the review's first
    /// provider run started. Runs that overlap ran at the same time.
    #[serde(default)]
    pub started_ms: Option<u64>,
    /// Wall-clock time of the run.
    #[serde(default)]
    pub duration_ms: Option<u64>,
    /// What the provider reported using for this run.
    #[serde(default)]
    pub usage: Option<vee_core::ProviderUsage>,
}

/// The parts of a reviewer's request payload, in bytes of its JSON, as Vee
/// sends it to every run of the reviewer. The adapter adds a fixed prompt
/// around it, and agent CLIs add their own instructions; neither is counted.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct InputParts {
    pub total_bytes: u64,
    /// The reviewer's instructions.
    pub instructions_bytes: u64,
    /// The findings schema the answer must match.
    pub output_schema_bytes: u64,
    /// Changed files in full, as they are after the change.
    pub changed_source_bytes: u64,
    /// Changed files in full, as they were before the change.
    pub changed_base_bytes: u64,
    /// Bounded diffs of changed files sent in place of their full text.
    pub diff_bytes: u64,
    /// Files that are not part of the change: impact references and other
    /// supplemental context.
    pub reference_bytes: u64,
    /// Repository standards and approved rules, including the rules
    /// appended to the instructions.
    pub standards_and_rules_bytes: u64,
    /// Everything else: metadata, notes, line ranges and linked items.
    pub other_bytes: u64,
}

/// Split a request payload into its parts. Each part is the length of its
/// JSON encoding, so the parts and `other_bytes` add up to `total_bytes`.
pub(crate) fn input_parts(payload: &[u8]) -> Option<InputParts> {
    let value: serde_json::Value = serde_json::from_slice(payload).ok()?;
    let object = value.as_object()?;
    let size = |value: Option<&serde_json::Value>| {
        value
            .filter(|value| !value.is_null())
            .and_then(|value| serde_json::to_string(value).ok())
            .map_or(0, |text| text.len() as u64)
    };
    // Approved rules are appended to the instructions under a fixed
    // heading: they count as rules.
    let instructions = size(object.get("instructions"));
    let own_instructions = object
        .get("instructions")
        .and_then(serde_json::Value::as_str)
        .and_then(|text| text.split_once(crate::review::RULE_GUIDANCE_HEADING))
        .map_or(instructions, |(own, _)| {
            size(Some(&serde_json::Value::from(own)))
        });
    let mut parts = InputParts {
        total_bytes: payload.len() as u64,
        instructions_bytes: own_instructions + size(object.get("task_instructions")),
        output_schema_bytes: size(object.get("output_schema")),
        standards_and_rules_bytes: size(object.get("repository_standards"))
            + size(object.get("rule_guidance"))
            + (instructions - own_instructions),
        ..InputParts::default()
    };
    for file in object
        .get("context_files")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
    {
        if file.get("context_role").is_some() {
            parts.reference_bytes += size(Some(file));
        } else {
            parts.changed_source_bytes += size(file.get("content"));
            parts.changed_base_bytes += size(file.get("base_content"));
            parts.diff_bytes += size(file.get("diff"));
        }
    }
    let named = parts.instructions_bytes
        + parts.output_schema_bytes
        + parts.changed_source_bytes
        + parts.changed_base_bytes
        + parts.diff_bytes
        + parts.reference_bytes
        + parts.standards_and_rules_bytes;
    parts.other_bytes = parts.total_bytes.saturating_sub(named);
    Some(parts)
}

/// Each run's start in milliseconds after the first run that started;
/// `None` for runs that never started.
pub(crate) fn offsets_from_first(starts: &[Option<std::time::Instant>]) -> Vec<Option<u64>> {
    let Some(first) = starts.iter().flatten().min().copied() else {
        return vec![None; starts.len()];
    };
    starts
        .iter()
        .map(|start| {
            start.map(|start| {
                u64::try_from(start.duration_since(first).as_millis()).unwrap_or(u64::MAX)
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_parts_of_a_payload_add_up_to_its_size() {
        let payload = serde_json::json!({
            "instructions": "Review correctness.",
            "output_schema": {"type": "object"},
            "snapshot_id": "sha256:abc",
            "repository_standards": [{"path": "STYLE.md", "content": "Use tabs."}],
            "context_files": [
                {"path": "a.rs", "base_content": "fn a() {}", "content": "fn a() { 1 }", "changed_line_ranges": [[1, 1]]},
                {"path": "b.rs", "base_content": null, "content": null, "diff": "@@ -1 +1 @@\n-x\n+y\n", "changed_line_ranges": [[1, 1]]},
                {"path": "c.rs", "content": "fn c() {}", "context_role": "snapshot_impact_reference"}
            ]
        });
        let bytes = serde_json::to_vec(&payload).unwrap();
        let parts = input_parts(&bytes).unwrap();
        assert_eq!(parts.total_bytes, bytes.len() as u64);
        assert_eq!(
            parts.instructions_bytes,
            "\"Review correctness.\"".len() as u64
        );
        assert_eq!(
            parts.output_schema_bytes,
            r#"{"type":"object"}"#.len() as u64
        );
        assert_eq!(parts.changed_source_bytes, "\"fn a() { 1 }\"".len() as u64);
        assert_eq!(parts.changed_base_bytes, "\"fn a() {}\"".len() as u64);
        assert_eq!(parts.diff_bytes, r#""@@ -1 +1 @@\n-x\n+y\n""#.len() as u64);
        assert_eq!(
            parts.reference_bytes,
            serde_json::to_string(&payload["context_files"][2])
                .unwrap()
                .len() as u64
        );
        assert!(parts.standards_and_rules_bytes > 0);
        assert_eq!(
            parts.instructions_bytes
                + parts.output_schema_bytes
                + parts.changed_source_bytes
                + parts.changed_base_bytes
                + parts.diff_bytes
                + parts.reference_bytes
                + parts.standards_and_rules_bytes
                + parts.other_bytes,
            parts.total_bytes
        );
    }

    /// Approved rules are appended to the reviewer's instructions under a
    /// fixed heading; they count as rules, not as instructions.
    #[test]
    fn approved_rules_appended_to_the_instructions_count_as_rules() {
        let own = "Review correctness.";
        let rules = format!(
            "{}\n[confirmed; category=correctness; scope=src/**; rule_id=r1; approval_id=a1; evidence=e]\nCheck bounds.\n",
            crate::review::RULE_GUIDANCE_HEADING
        );
        let payload = serde_json::json!({"instructions": format!("{own}{rules}")});
        let bytes = serde_json::to_vec(&payload).unwrap();
        let parts = input_parts(&bytes).unwrap();
        assert_eq!(
            parts.instructions_bytes,
            serde_json::to_string(own).unwrap().len() as u64
        );
        assert!(
            parts.standards_and_rules_bytes >= rules.len() as u64,
            "{parts:?}"
        );
        assert_eq!(
            parts.instructions_bytes + parts.standards_and_rules_bytes + parts.other_bytes,
            parts.total_bytes
        );
    }

    #[test]
    fn start_offsets_count_from_the_first_run_that_started() {
        let base = std::time::Instant::now();
        let later = |ms| Some(base + std::time::Duration::from_millis(ms));
        assert_eq!(
            offsets_from_first(&[later(40), None, later(15), later(15)]),
            vec![Some(25), None, Some(0), Some(0)]
        );
        assert_eq!(offsets_from_first(&[None]), vec![None]);
    }

    #[test]
    fn a_payload_that_is_not_a_json_object_has_no_parts() {
        assert_eq!(input_parts(b"not json"), None);
        assert_eq!(input_parts(b"[1, 2]"), None);
    }
}
