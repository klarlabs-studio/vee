use super::*;

/// The output schema as a focused reviewer receives it: focused reviewers
/// run on local models, which have no web search, so it has no `sources`.
fn findings_schema() -> serde_json::Value {
    let mut schema: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../schemas/provider-findings-v1.schema.json"
    ))
    .unwrap();
    schema
        .pointer_mut("/properties/findings/items/properties")
        .and_then(serde_json::Value::as_object_mut)
        .unwrap()
        .remove("sources");
    schema
}

fn review_input(files: serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "instructions": "Review for correctness.",
        "output_schema": findings_schema(),
        "context_files": files,
    })
}

const LOCKOUT: &str = "package domain\n\n// RecordFailure counts a failure.\nfunc RecordFailure(key string) error {\n\tsnap, err := store.Get(key)\n\tif err != nil {\n\t\treturn err\n\t}\n\tsnap.FailureCount++\n\treturn store.Save(snap)\n}\n";

#[test]
fn numbered_source_marks_changed_lines_with_exact_one_based_numbers() {
    let rendered = numbered_source("first\nsecond\nthird\n", &[(2, 2)]);
    assert_eq!(rendered, "  1 | first\n+ 2 | second\n  3 | third");
}

#[test]
fn numbered_source_pads_line_numbers_to_the_widest_line() {
    let text = (1..=10).map(|n| format!("l{n}\n")).collect::<String>();
    let rendered = numbered_source(&text, &[(10, 10)]);
    assert!(rendered.starts_with("   1 | l1\n"));
    assert!(rendered.ends_with("+ 10 | l10"));
}

#[test]
fn fence_is_longer_than_any_backtick_run_in_the_content() {
    assert_eq!(fence_for("plain"), "```");
    assert_eq!(fence_for("has ``` inside"), "````");
    assert_eq!(fence_for("has ````` inside"), "``````");
}

#[test]
fn quoted_statement_resolves_to_its_changed_line() {
    let ranges = [(4, 11)];
    assert_eq!(
        locate_quoted_line(LOCKOUT, &ranges, "snap.FailureCount++"),
        Some(9)
    );
    assert_eq!(
        locate_quoted_line(LOCKOUT, &ranges, "  return store.Save(snap)  "),
        Some(10)
    );
}

#[test]
fn quote_on_an_unchanged_line_or_an_unknown_quote_has_no_line() {
    assert_eq!(
        locate_quoted_line(LOCKOUT, &[(9, 9)], "return store.Save(snap)"),
        None
    );
    assert_eq!(
        locate_quoted_line(LOCKOUT, &[(1, 11)], "mutex.Lock()"),
        None
    );
    assert_eq!(locate_quoted_line(LOCKOUT, &[(1, 11)], "   "), None);
}

#[test]
fn ambiguous_quote_resolves_only_when_it_matches_one_changed_line() {
    let text = "a := 1\nreturn err\nb := 2\nreturn err\n";
    assert_eq!(locate_quoted_line(text, &[(1, 4)], "return err"), None);
    assert_eq!(locate_quoted_line(text, &[(3, 4)], "return err"), Some(4));
}

#[test]
fn partial_quote_matches_a_unique_changed_line_containing_it() {
    assert_eq!(
        locate_quoted_line(LOCKOUT, &[(4, 11)], "snap, err := store.Get"),
        Some(5)
    );
}

#[test]
fn structure_schema_requires_a_quote_without_changing_the_provider_schema() {
    let original = findings_schema();
    let schema = structure_schema(&original, &[]);
    let item = &schema["properties"]["findings"]["items"];
    assert_eq!(item["properties"]["quote"]["type"], "string");
    assert!(item["required"]
        .as_array()
        .unwrap()
        .contains(&serde_json::json!("quote")));
    assert!(original["properties"]["findings"]["items"]["properties"]
        .get("quote")
        .is_none());
}

#[test]
fn focused_targets_are_changed_files_with_text_in_stable_order() {
    let input = review_input(serde_json::json!([
        {"path":"b_test.go","content":"package b\n","changed_line_ranges":[[1,1]]},
        {"path":"b.go","content":"package b\n","changed_line_ranges":[[1,1]]},
        {"path":"ref.go","content":"package r\n","changed_line_ranges":[],"context_role":"snapshot_impact_reference"},
        {"path":"doc.md","content":"notes","changed_line_ranges":[],"context_role":"reviewer_configured_supplemental"},
        {"path":"big.go","content":null,"diff":"@@ -1 +1 @@\n-a\n+b\n","changed_line_ranges":[[1,1]]},
        {"path":"gone.go","content":null,"changed_line_ranges":[]},
    ]));
    let targets = focused_targets(&input).unwrap();
    let paths: Vec<_> = targets.iter().map(|target| target.path.as_str()).collect();
    assert_eq!(paths, ["b.go", "big.go", "b_test.go"]);
    assert!(targets[1].diff_only);
}

#[test]
fn focused_review_reasons_per_file_then_structures_located_findings() {
    let input = review_input(serde_json::json!([
        {"path":"domain/lockout.go","content":LOCKOUT,"changed_line_ranges":[[4,11]]},
        {"path":"domain/lockout_test.go","content":"package domain\n","changed_line_ranges":[[1,1]]},
    ]));
    let mut calls = Vec::new();
    let output = run_focused_review(&input, 32_768, 2_048, &mut |messages, format| {
        calls.push((messages.clone(), format.cloned()));
        let user = messages.last().unwrap()["content"].as_str().unwrap().to_owned();
        // The file under review, not any mention: a request also names the
        // changed files it does not show (#179).
        let content = match (
            format.is_some(),
            user.contains("File under review: domain/lockout_test.go")
                || user.contains("Source of domain/lockout_test.go"),
        ) {
            (false, false) => "RecordFailure reads, increments and saves without atomicity; concurrent failures lose increments at snap.FailureCount++.".to_owned(),
            (true, false) => serde_json::json!({"schema_version":1,"findings":[
                {"category":"concurrency","severity":"high","rationale":"Lost increment under concurrent failures.","confidence":70,"path":"other.go","line":1,"quote":"snap.FailureCount++"},
                {"category":"correctness","severity":"low","rationale":"Unlocatable.","confidence":null,"path":null,"line":null,"quote":"not in the file"}
            ]}).to_string(),
            (false, true) => "No defects.".to_owned(),
            (true, true) => r#"{"schema_version":1,"findings":[]}"#.to_owned(),
        };
        Ok((content, Some(vee_core::ProviderUsage { input_tokens: Some(100), output_tokens: Some(10), total_tokens: None, ..Default::default() })))
    })
    .unwrap();

    assert_eq!(calls.len(), 4, "two requests per changed file");
    let (first_messages, first_format) = &calls[0];
    assert!(first_format.is_none(), "reasoning runs without a schema");
    let first_user = first_messages[1]["content"].as_str().unwrap();
    assert!(first_user.contains("+  9 | \tsnap.FailureCount++"));
    assert!(first_user.contains("File under review: domain/lockout.go"));
    assert!(
        !first_user.contains("Related changed file: domain/lockout_test.go"),
        "test files are not related context"
    );
    assert!(first_messages[0]["content"]
        .as_str()
        .unwrap()
        .starts_with("Review for correctness."));
    let (second_messages, second_format) = &calls[1];
    assert!(
        second_format.as_ref().unwrap()["properties"]["findings"]["items"]["required"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("quote"))
    );
    assert!(second_messages[0]["content"]
        .as_str()
        .unwrap()
        .contains("lose increments"));

    let findings: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    crate::providers::validate_provider_task_output(&findings, &findings_schema()).unwrap();
    let findings = findings["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 2);
    assert_eq!(
        findings[0]["path"], "domain/lockout.go",
        "path is the file under review"
    );
    assert_eq!(
        findings[0]["line"], 9,
        "line comes from the quoted statement"
    );
    assert!(findings[0].get("quote").is_none());
    assert_eq!(findings[1]["path"], "domain/lockout.go");
    assert_eq!(findings[1]["line"], serde_json::Value::Null);
    let usage = output.usage.unwrap();
    assert_eq!(usage.input_tokens, Some(400));
    assert_eq!(usage.output_tokens, Some(40));
}

#[test]
fn focused_review_omits_related_files_beyond_the_context_budget() {
    let large = "x := 1\n".repeat(4_000);
    let input = review_input(serde_json::json!([
        {"path":"a.go","content":"package a\n","changed_line_ranges":[[1,1]]},
        {"path":"b.go","content":large,"changed_line_ranges":[[1,1]]},
    ]));
    let mut first_user = None;
    run_focused_review(&input, 8_192, 1_024, &mut |messages, format| {
        if first_user.is_none() {
            first_user = Some(messages[1]["content"].as_str().unwrap().to_owned());
        }
        Ok((
            if format.is_some() {
                r#"{"schema_version":1,"findings":[]}"#
            } else {
                "No defects."
            }
            .to_owned(),
            None,
        ))
    })
    .unwrap();
    let first_user = first_user.unwrap();
    assert!(!first_user.contains("Related changed file: b.go\n"));
    assert!(first_user.contains("b.go (omitted to fit the context budget)"));
}

#[test]
fn focused_review_propagates_provider_failure_and_rejects_invalid_structure() {
    let input = review_input(serde_json::json!([
        {"path":"a.go","content":"package a\n","changed_line_ranges":[[1,1]]},
    ]));
    let error = run_focused_review(&input, 8_192, 1_024, &mut |_, _| {
        Err("Ollama provider request timed out".into())
    })
    .unwrap_err();
    assert_eq!(error, "Ollama provider request timed out");
    let error = run_focused_review(&input, 8_192, 1_024, &mut |_, format| {
        Ok((
            if format.is_some() {
                "not json"
            } else {
                "notes"
            }
            .to_owned(),
            None,
        ))
    })
    .unwrap_err();
    assert!(error.contains("structured findings"), "{error}");
}

#[test]
fn focused_review_with_no_changed_text_returns_no_findings_without_calls() {
    let input = review_input(serde_json::json!([]));
    let output = run_focused_review(&input, 8_192, 1_024, &mut |_, _| {
        panic!("no provider call expected")
    })
    .unwrap();
    assert_eq!(output.stdout, br#"{"schema_version":1,"findings":[]}"#);
    assert!(output.usage.is_none());
}

#[test]
fn quote_copied_with_its_rendered_marker_and_number_still_resolves() {
    let ranges = [(4, 11)];
    assert_eq!(
        locate_quoted_line(LOCKOUT, &ranges, "+  9 | \tsnap.FailureCount++"),
        Some(9)
    );
    assert_eq!(
        locate_quoted_line(LOCKOUT, &ranges, "9 | snap.FailureCount++"),
        Some(9)
    );
}

#[test]
fn multi_line_quote_resolves_to_its_first_matching_changed_line() {
    assert_eq!(
        locate_quoted_line(
            LOCKOUT,
            &[(4, 11)],
            "snap.FailureCount++\nreturn store.Save(snap)"
        ),
        Some(9)
    );
    assert_eq!(
        locate_quoted_line(LOCKOUT, &[(4, 11)], "```go\n\tsnap.FailureCount++\n```"),
        Some(9)
    );
}

#[test]
fn quote_with_different_internal_spacing_still_resolves() {
    assert_eq!(
        locate_quoted_line(LOCKOUT, &[(4, 11)], "snap, err  :=  store.Get( key )"),
        None,
        "spacing inside tokens is not normalized"
    );
    assert_eq!(
        locate_quoted_line(LOCKOUT, &[(4, 11)], "snap,   err := store.Get(key)"),
        Some(5)
    );
}

#[test]
fn structure_schema_without_guidance_cannot_express_rule_attributions() {
    let schema = structure_schema(&findings_schema(), &[]);
    let item = &schema["properties"]["findings"]["items"];
    assert!(item["properties"].get("rule_attributions").is_none());
}

#[test]
fn structure_schema_limits_rule_attributions_to_the_allowed_pairs() {
    let allowed = [RuleGuidance {
        rule_id: "rule-1".into(),
        approval_id: "approval-1".into(),
        scope: "domain".into(),
    }];
    let schema = structure_schema(&findings_schema(), &allowed);
    let items =
        &schema["properties"]["findings"]["items"]["properties"]["rule_attributions"]["items"];
    assert_eq!(
        items["enum"],
        serde_json::json!([{"rule_id":"rule-1","approval_id":"approval-1"}])
    );
}

#[test]
fn rule_guidance_applies_only_to_files_inside_its_scope() {
    let guidance = |scope: &str| RuleGuidance {
        rule_id: "r".into(),
        approval_id: "a".into(),
        scope: scope.into(),
    };
    assert!(guidance(".").applies_to("domain/lockout.go"));
    assert!(guidance("domain/").applies_to("domain/lockout.go"));
    assert!(guidance("domain").applies_to("domain"));
    assert!(!guidance("dom").applies_to("domain/lockout.go"));
    assert!(!guidance("adapters").applies_to("domain/lockout.go"));
}

#[test]
fn focused_review_offers_only_in_scope_guidance_to_each_file() {
    let mut input = review_input(serde_json::json!([
        {"path":"domain/lockout.go","content":LOCKOUT,"changed_line_ranges":[[4,11]]},
    ]));
    input["rule_guidance"] = serde_json::json!([
        {"rule_id":"in","approval_id":"a1","scope":"domain"},
        {"rule_id":"out","approval_id":"a2","scope":"adapters"},
    ]);
    let mut schemas = Vec::new();
    run_focused_review(&input, 32_768, 2_048, &mut |_, format| {
        if let Some(format) = format {
            schemas.push(format.clone());
            return Ok((r#"{"schema_version":1,"findings":[]}"#.into(), None));
        }
        Ok(("No defects.".into(), None))
    })
    .unwrap();
    assert_eq!(
        schemas[0]["properties"]["findings"]["items"]["properties"]["rule_attributions"]["items"]
            ["enum"],
        serde_json::json!([{"rule_id":"in","approval_id":"a1"}])
    );
}

#[test]
fn largest_request_measures_one_file_not_the_whole_change() {
    let large = "x := 1\n".repeat(3_000);
    let small_input = review_input(serde_json::json!([
        {"path":"a.go","content":"package a\n","changed_line_ranges":[[1,1]]},
    ]));
    let two_large = review_input(serde_json::json!([
        {"path":"a.go","content":large,"changed_line_ranges":[[1,1]]},
        {"path":"b.go","content":large,"changed_line_ranges":[[1,1]]},
        {"path":"ref.go","content":large,"changed_line_ranges":[],"context_role":"snapshot_impact_reference"},
    ]));
    let one_large = review_input(serde_json::json!([
        {"path":"a.go","content":large,"changed_line_ranges":[[1,1]]},
    ]));
    let small = largest_request_tokens(&small_input, 1_024).unwrap();
    let largest = largest_request_tokens(&two_large, 1_024).unwrap();
    // A one-line change costs only the fixed prompt and schema, which the
    // severity rule of #154 lengthened by about 200 tokens and the findings'
    // `known` field of #169 lengthened again, as did the questions of ADR 0085.
    assert!(small < 2_800, "{small}");
    assert_eq!(
        largest,
        largest_request_tokens(&one_large, 1_024).unwrap(),
        "related files and impact references are fitted per request, so only the largest file counts"
    );
    assert!(largest > 1_024 + estimated_tokens(&large), "{largest}");
}

/// A focused request names the changed files of the same change it does not
/// show: other targets reviewed in their own request without being shown
/// here, and files this reviewer does not get at all, with the note (#179).
#[test]
fn a_focused_request_names_the_changed_files_it_does_not_show() {
    let target = |path: &str, diff_only: bool| FocusedTarget {
        path: path.into(),
        text: "fn a() {}\n".into(),
        changed_line_ranges: vec![(1, 1)],
        diff_only,
        change: "changed".into(),
        removed_line_ranges: Vec::new(),
    };
    let targets = vec![
        target("src/lib.rs", false),
        target("src/big.rs", true),
        target("tests/lib_test.rs", false),
        target("src/other.rs", false),
    ];
    let input = serde_json::json!({
        "changed_files_not_shown": {
            "classification": "untrusted_repository_source",
            "groups": [
                {"reason": "outside this reviewer's include and exclude", "count": 3, "paths": ["core/a.rs", "core/b.rs"]},
            ],
            "paths_not_listed": 1,
        },
    });
    let section = not_shown_section(&input, &targets[0], &targets);
    assert!(
        section.contains("Reviewed in a separate request of this review:"),
        "{section}"
    );
    assert!(
        section.contains("`src/big.rs`") && section.contains("`tests/lib_test.rs`"),
        "{section}"
    );
    // A file shown as a related file is not repeated.
    assert!(!section.contains("src/other.rs"), "{section}");
    assert!(
        section.contains("3 not shown, outside this reviewer's include and exclude:"),
        "{section}"
    );
    assert!(
        section.contains("`core/a.rs`") && section.contains("(1 more not named.)"),
        "{section}"
    );
    assert!(section.contains("not evidence"), "{section}");

    let alone = vec![target("src/lib.rs", false)];
    assert_eq!(
        not_shown_section(&serde_json::json!({}), &alone[0], &alone),
        ""
    );
}

/// The numbered source marks added lines only, so a file that only loses
/// lines carried no mark at all and read as unchanged (#212).
#[test]
fn a_focused_request_says_which_lines_the_change_removes() {
    let input = serde_json::json!({"context_files": [
        {"path":"core/panic_test.go","content":"package core\n","changed_line_ranges":[],"change":"only_deletions","removed_line_ranges":[[5,10],[14,14]]},
        {"path":"core/run.sh","content":"echo run\n","changed_line_ranges":[],"change":"content_unchanged"},
        {"path":"core/new.go","content":"package core\n","changed_line_ranges":[[1,1]],"change":"added"},
    ]});
    let targets = focused_targets(&input).unwrap();
    let prompt = |path: &str| {
        analysis_prompt(
            targets.iter().find(|target| target.path == path).unwrap(),
            "",
        )
    };
    let trimmed = prompt("core/panic_test.go");
    assert!(
        trimmed
            .contains("only removes lines from this file: lines 5-10, 14 of the version before it"),
        "{trimmed}"
    );
    assert!(prompt("core/run.sh").contains("leaves this file's content as it was"));
    assert!(!prompt("core/new.go").contains("version before it"));
}
