use super::*;

#[test]
fn typed_job_activity_schema_preserves_closed_nullable_wire_shape() {
    use webcodex_core::runner_protocol::ShellJobActivity;
    let output = output_schema_for_tool("list_jobs");
    let schema =
        &output["properties"]["output"]["properties"]["jobs"]["items"]["properties"]["activity"];
    let object = &schema["anyOf"][0];
    assert_eq!(object["additionalProperties"], false);
    assert_eq!(object["properties"].as_object().unwrap().len(), 3);
    assert_eq!(object["required"].as_array().unwrap().len(), 3);
    for (field, expected) in [
        ("state", json!(["working", "waiting"])),
        (
            "phase",
            json!([
                "process_running",
                "validation_format",
                "validation_check",
                "validation_test",
                "cargo_waiting_for_build_lock",
                "cargo_compiling",
                "cargo_checking"
            ]),
        ),
        (
            "source",
            json!(["runner_execution", "validation_plan", "cargo_output"]),
        ),
    ] {
        assert_eq!(object["properties"][field]["enum"], expected, "{field}");
    }
    // Structural schema remains distinct from the runtime's canonical
    // state/phase/source combination validator.
    for state in ["working", "waiting"] {
        for phase in [
            "process_running",
            "validation_format",
            "validation_check",
            "validation_test",
            "cargo_waiting_for_build_lock",
            "cargo_compiling",
            "cargo_checking",
        ] {
            for source in ["runner_execution", "validation_plan", "cargo_output"] {
                let value = json!({"state": state, "phase": phase, "source": source});
                let typed: ShellJobActivity = serde_json::from_value(value.clone()).unwrap();
                assert_eq!(serde_json::to_value(typed).unwrap(), value);
                test_support::validate_schema_instance(&value, schema).unwrap();
            }
        }
    }
    test_support::validate_schema_instance(&Value::Null, schema).unwrap();
    let valid = json!({"state":"working","phase":"process_running","source":"runner_execution"});
    for field in ["state", "phase", "source"] {
        let mut missing = valid.clone();
        missing.as_object_mut().unwrap().remove(field);
        assert!(test_support::validate_schema_instance(&missing, schema).is_err());
        let mut unknown = valid.clone();
        unknown[field] = json!("unknown");
        assert!(test_support::validate_schema_instance(&unknown, schema).is_err());
    }
    let mut extra = valid;
    extra["private_runner_instance"] = json!("must-not-leak");
    assert!(test_support::validate_schema_instance(&extra, schema).is_err());
}

#[test]
fn typed_job_command_and_input_states_preserve_distinct_vocabularies() {
    use webcodex_core::{job_input::InputWriteState, runner_protocol::ShellCommandExecutionState};
    let jobs = output_schema_for_tool("list_jobs");
    let command = &jobs["properties"]["output"]["properties"]["jobs"]["items"]["properties"]
        ["command_execution_state"];
    assert_eq!(
        command["anyOf"][0]["enum"],
        json!(["not_started", "outcome_unknown", "timed_out", "completed"])
    );
    for value in ["not_started", "outcome_unknown", "timed_out", "completed"] {
        let typed: ShellCommandExecutionState = serde_json::from_value(json!(value)).unwrap();
        test_support::validate_schema_instance(&serde_json::to_value(typed).unwrap(), command)
            .unwrap();
    }
    test_support::validate_schema_instance(&Value::Null, command).unwrap();
    assert!(test_support::validate_schema_instance(&json!("pending"), command).is_err());
    let write = output_schema_for_tool("write_job_input");
    let input = &write["properties"]["output"]["properties"]["state"];
    assert_eq!(
        input["enum"],
        json!(["pending", "written", "closed", "outcome_unknown"])
    );
    for value in ["pending", "written", "closed", "outcome_unknown"] {
        let typed: InputWriteState = serde_json::from_value(json!(value)).unwrap();
        test_support::validate_schema_instance(&serde_json::to_value(typed).unwrap(), input)
            .unwrap();
    }
    for invalid in [Value::Null, json!("completed"), json!("unknown"), json!(0)] {
        assert!(test_support::validate_schema_instance(&invalid, input).is_err());
    }
}

fn structured_execution_output(
    execution_source: &str,
    execution_state: &str,
    command_started: bool,
    command_completed: bool,
    promoted_to_job: bool,
    terminal: bool,
    job_id: Option<&str>,
    job_status: Option<&str>,
) -> serde_json::Value {
    let mut instance = serde_json::json!({
        "success": promoted_to_job,
        "output": {
            "execution_source": execution_source,
            "execution_state": execution_state,
            "command_started": command_started,
            "command_completed": command_completed,
            "promoted_to_job": promoted_to_job,
            "terminal": terminal,
            "job_id": job_id,
            "job_status": job_status,
            "observation_token": if promoted_to_job { Some("observation") } else { None },
            "activity": if promoted_to_job {
                Some(serde_json::json!({
                    "state": "working",
                    "phase": "process_running",
                    "source": "runner_execution"
                }))
            } else {
                None
            },
            "effective_timeout_secs": 60,
            "sync_wait_secs": 10,
            "async_handoff_available": true
        },
        "error": null
    });
    if promoted_to_job {
        instance["output"]["continuation"] = serde_json::json!({
            "follow_up_kind": "fallback_recovery",
            "tool": "observe_jobs",
            "arguments": {
                "items": [{
                    "job_id": job_id.expect("promoted Job id"),
                    "after_observation_token": "observation"
                }],
                "wait_secs": webcodex_core::runtime_contract::DEFAULT_JOB_CONTINUATION_WAIT_SECS,
                "wake_on": "terminal"
            }
        });
    }
    if promoted_to_job {
        for key in [
            "promoted_to_job",
            "observation_token",
            "async_handoff_available",
        ] {
            instance["output"].as_object_mut().unwrap().remove(key);
        }
    }
    instance
}

#[test]
fn project_build_schema_accepts_same_job_queued_handoff() {
    let schema = output_schema_for_tool("project_build");
    let mut pending = structured_execution_output(
        "project_build",
        "queued",
        false,
        false,
        true,
        false,
        Some("job-1"),
        Some("agent_queued"),
    );
    pending["output"]["backend"] = serde_json::json!("rust");
    pending["output"]["purpose"] = serde_json::json!("build");
    pending["output"]["process_summary"] = serde_json::json!("cargo build");
    pending["output"]["cwd"] = serde_json::json!(".");
    pending["output"]["executor"] = serde_json::json!("agent");
    test_support::validate_schema_instance(&pending, &schema)
        .expect("project_build queued handoff must remain the same typed Job");
}

#[test]
fn project_format_output_schema_admits_pending_job_handoff() {
    let schema = output_schema_for_tool("project_format");
    let states = schema["properties"]["output"]["properties"]["execution_state"]["enum"]
        .as_array()
        .expect("project_format lifecycle states");
    assert!(states.contains(&json!("pending")));
}

#[test]
fn project_format_schema_accepts_common_kernel_rejection_fields() {
    let schema = output_schema_for_tool("project_format");
    let denied = json!({
        "success": false,
        "output": {
            "state_changed": false,
            "execution_state": "not_started",
            "failure_kind": "permission_denied",
            "error_kind": "permission_denied",
            "permission_reason": "session_guard",
            "session_id": "wc_sess_example",
        },
        "error": "Project formatting was not admitted."
    });
    test_support::validate_schema_instance(&denied, &schema)
        .expect("shared kernel denial metadata must fit the project_format output schema");
}

#[test]
fn project_format_schema_rejects_unknown_success_payload_fields() {
    let schema = output_schema_for_tool("project_format");
    let unexpected = json!({
        "success": true,
        "output": {"state_changed": false, "unrecognized_metadata": "not part of the formatter contract"},
        "error": null
    });
    assert!(test_support::validate_schema_instance(&unexpected, &schema).is_err());
}

#[test]
fn suggested_tool_call_schema_recognizer_is_strict_and_structural() {
    let valid_generated = json!({
        "follow_up_kind": "mechanically_followable",
        "tool": "read_files",
        "arguments": {
            "project": "agent:test:demo",
            "items": [{"path": "src/lib.rs"}]
        }
    });
    test_support::validate_generated_tool_call_against_registered_input_schema(&valid_generated)
        .expect("generated read_files follow-up must pass the current registered inputSchema");
    let mut host_rejected = valid_generated.clone();
    host_rejected["arguments"]["unsupported_host_field"] = json!(true);
    let error =
        test_support::validate_generated_tool_call_against_registered_input_schema(&host_rejected)
            .expect_err("registered Host schema must reject generated arguments with drift");
    assert!(error.contains("registered inputSchema"), "{error}");

    let canonical = suggested_tool_call_schema(
        webcodex_core::runtime_contract::GeneratedFollowUpKind::MechanicallyFollowable,
        "read_git_log",
        json!({"type": "object", "additionalProperties": false, "properties": {}}),
        "next page",
    );
    assert_eq!(
        suggested_tool_call_schema_target(&canonical),
        Some("read_git_log")
    );
    assert_eq!(
        canonical["properties"]["follow_up_kind"]["const"],
        "mechanically_followable"
    );

    let incidental = json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "tool": {"type": "string", "const": "read_git_log"},
            "arguments": {"type": "object"},
            "payload": {"type": "string"}
        },
        "required": ["tool", "arguments"]
    });
    assert_eq!(suggested_tool_call_schema_target(&incidental), None);

    let open_object = json!({
        "type": "object",
        "additionalProperties": true,
        "properties": {
            "tool": {"type": "string", "const": "read_git_log"},
            "arguments": {"type": "object"}
        },
        "required": ["tool", "arguments"]
    });
    assert_eq!(suggested_tool_call_schema_target(&open_object), None);
}

#[test]
fn registered_generated_next_step_schemas_declare_host_execution_posture() {
    fn inspect_call_shapes(
        schema: &serde_json::Value,
        path: &str,
        count: &mut usize,
        failures: &mut Vec<String>,
    ) {
        match schema {
            serde_json::Value::Object(object) => {
                if let Some(properties) = object
                    .get("properties")
                    .and_then(serde_json::Value::as_object)
                {
                    if properties.contains_key("tool") && properties.contains_key("arguments") {
                        *count += 1;
                        let posture = properties
                            .get("follow_up_kind")
                            .and_then(|field| field.get("const"))
                            .and_then(serde_json::Value::as_str);
                        if !posture.is_some_and(|value| {
                            webcodex_core::runtime_contract::GENERATED_FOLLOW_UP_KIND_VALUES
                                .contains(&value)
                        }) {
                            failures.push(format!(
                                "{path}: generated tool-call schema is missing a canonical follow_up_kind const"
                            ));
                        }
                        let required_has_posture = object
                            .get("required")
                            .and_then(serde_json::Value::as_array)
                            .is_some_and(|required| {
                                required
                                    .iter()
                                    .any(|field| field.as_str() == Some("follow_up_kind"))
                            });
                        if !required_has_posture {
                            failures.push(format!(
                                "{path}: generated tool-call schema does not require follow_up_kind"
                            ));
                        }
                    }
                }
                for (key, child) in object {
                    inspect_call_shapes(child, &format!("{path}.{key}"), count, failures);
                }
            }
            serde_json::Value::Array(items) => {
                for (index, child) in items.iter().enumerate() {
                    inspect_call_shapes(child, &format!("{path}[{index}]"), count, failures);
                }
            }
            _ => {}
        }
    }

    fn visit_generated_edges(
        schema: &serde_json::Value,
        path: &str,
        in_recovery: bool,
        count: &mut usize,
        failures: &mut Vec<String>,
    ) {
        match schema {
            serde_json::Value::Object(object) => {
                for (key, child) in object {
                    let child_path = format!("{path}.{key}");
                    let recovery = in_recovery || key == "recovery";
                    if matches!(
                        key.as_str(),
                        "next_call" | "suggested_call" | "continuation"
                    ) || recovery
                    {
                        inspect_call_shapes(child, &child_path, count, failures);
                    } else {
                        visit_generated_edges(child, &child_path, recovery, count, failures);
                    }
                }
            }
            serde_json::Value::Array(items) => {
                for (index, child) in items.iter().enumerate() {
                    visit_generated_edges(
                        child,
                        &format!("{path}[{index}]"),
                        in_recovery,
                        count,
                        failures,
                    );
                }
            }
            _ => {}
        }
    }

    let specs = registered_tool_specs();
    let mut count = 0;
    let mut failures = Vec::new();
    for spec in &specs {
        visit_generated_edges(
            &spec.output_schema,
            &spec.name,
            false,
            &mut count,
            &mut failures,
        );
    }

    assert!(
        count >= 10,
        "generated next-step schema audit unexpectedly covered only {count} call shapes"
    );
    assert!(
        failures.is_empty(),
        "registered generated next-step schemas must expose explicit Host execution posture:\n{}",
        failures.join("\n")
    );
}

#[test]
fn session_summary_output_schema_exposes_durable_retention_separately_from_response_slicing() {
    let schema = output_schema_for_tool("read_session_summary");
    let properties = schema["properties"]["output"]["properties"]
        .as_object()
        .expect("read_session_summary output properties");

    for field in [
        "events_total",
        "events_retained",
        "events_evicted",
        "ledger_first_retained_sequence",
        "events_returned",
        "first_retained_sequence",
    ] {
        assert_eq!(properties[field]["type"], "integer", "{field}");
    }
    for field in ["retention_truncated", "events_truncated"] {
        assert_eq!(properties[field]["type"], "boolean", "{field}");
    }
    assert!(properties["retention_truncated"]["description"]
        .as_str()
        .is_some_and(|description| description.contains("durable Session history")));
    assert!(properties["events_truncated"]["description"]
        .as_str()
        .is_some_and(|description| description.contains("response")));
}

#[test]
fn observation_schemas_do_not_repeat_static_continuation_semantics() {
    let specs = registered_tool_specs();
    for name in [
        "start_coding_agent",
        "observe_coding_agent",
        "diagnose_coding_agent",
        "observe_session_messages",
    ] {
        let spec = spec_named(&specs, name);
        assert!(
            spec.output_schema["properties"]["output"]["properties"]
                .get("continuation_semantics")
                .is_none(),
            "{name} must rely on its explicit observation token/input contract"
        );
    }

    let observe_jobs = spec_named(&specs, "observe_jobs");
    let variants = observe_jobs.output_schema["properties"]["output"]["anyOf"]
        .as_array()
        .expect("observe_jobs output variants");
    let full = variants
        .iter()
        .find(|variant| variant["properties"].get("suggested_call").is_some())
        .expect("observe_jobs full batch output");
    // Full canonical, all-success sparse and mixed projected batches each
    // advertise the same closed shared-wait context.
    let wait_variants = variants
        .iter()
        .filter(|variant| variant["properties"].get("wait").is_some())
        .collect::<Vec<_>>();
    assert_eq!(wait_variants.len(), 3);
    for variant in wait_variants {
        let wait_properties = &variant["properties"]["wait"]["properties"];
        for field in ["update_kind"] {
            assert!(
                wait_properties.get(field).is_some(),
                "observe_jobs wait schema must advertise {field} in every projection"
            );
        }
    }
    let projected = variants
        .iter()
        .find(|variant| variant["properties"]["items"]["items"]["anyOf"].is_array())
        .expect("mixed observation batch projection");
    let projected_items = projected["properties"]["items"]["items"]["anyOf"]
        .as_array()
        .expect("canonical and compact projected items");
    assert_eq!(projected_items.len(), 2);
    assert!(projected_items[1]["required"]
        .as_array()
        .is_some_and(|required| required.contains(&json!("index"))));
    let item_output = &full["properties"]["items"]["items"]["properties"]["output"]["anyOf"][0];
    assert!(
        item_output["properties"]
            .get("continuation_semantics")
            .is_none(),
        "observe_jobs items must rely on observation_token -> after_observation_token"
    );
    assert!(
        full["properties"].get("continuation_semantics").is_none()
            && full["properties"].get("next_index").is_none(),
        "observe_jobs must keep aggregate packing indices private"
    );
    let suggested = &full["properties"]["suggested_call"];
    assert_eq!(suggested["properties"]["tool"]["const"], "observe_jobs");
    let arguments = &suggested["properties"]["arguments"]["properties"];
    assert!(arguments.get("items").is_some());
    assert!(arguments.get("tail_lines").is_some());
    assert!(arguments.get("wait_secs").is_none());
    assert!(arguments.get("wake_on").is_none());
}

#[test]
fn git_diff_hunks_recovery_schema_accepts_only_sparse_actionable_lanes() {
    let specs = registered_tool_specs();
    let git = spec_named(&specs, "read_git_diff_hunks");
    let schema = &git.output_schema["properties"]["output"]["properties"]["recovery"];
    let arguments = json!({
        "project": "agent:special:webcodex", "paths": ["a.txt"],
        "max_hunks": 10, "max_hunk_lines": 400, "max_page_bytes": 65536, "cached": false
    });
    let refine = json!({"current_hunk": {
        "reason_code": "larger_max_hunk_lines_available",
        "next_call": {"follow_up_kind": "mechanically_followable", "tool": "read_git_diff_hunks", "arguments": arguments}
    }});
    test_support::validate_schema_instance(&refine, schema).unwrap();
    let mut fragment = refine.clone();
    fragment["current_hunk"]["reason_code"] = json!("hunk_fragment_continuation_available");
    assert!(test_support::validate_schema_instance(&fragment, schema).is_err());
    fragment["current_hunk"]["next_call"]["arguments"]["continuation"] = json!("wcdh2.fragment");
    test_support::validate_schema_instance(&fragment, schema).unwrap();
    let mut mixed = fragment.clone();
    mixed["later_hunks"] = json!({"next_call": fragment["current_hunk"]["next_call"]});
    mixed["later_hunks"]["next_call"]["arguments"]["continuation"] = json!("wcdh2.page");
    test_support::validate_schema_instance(&mixed, schema).unwrap();
    mixed.as_object_mut().unwrap().remove("current_hunk");
    test_support::validate_schema_instance(&mixed, schema).unwrap();

    for reason in [
        "page_byte_budget_prevents_proven_recovery",
        "max_hunk_lines_ceiling_reached",
        "max_hunk_lines_ceiling_insufficient",
        "bounded_recovery_unavailable",
    ] {
        let mut blocked = json!({"current_hunk": {"reason_code": reason}});
        test_support::validate_schema_instance(&blocked, schema).unwrap();
        blocked["current_hunk"]["next_call"] = fragment["current_hunk"]["next_call"].clone();
        assert!(test_support::validate_schema_instance(&blocked, schema).is_err());
    }
    for field in [
        "kind",
        "arguments",
        "tool",
        "safe_continuation_for_omitted_lines",
        "continuation",
        "omitted_lines",
    ] {
        let mut duplicate = fragment.clone();
        duplicate[field] = Value::Null;
        assert!(test_support::validate_schema_instance(&duplicate, schema).is_err());
    }
    for field in [
        "present",
        "recoverable",
        "continuation_semantics",
        "paths",
        "path_provenance",
    ] {
        let mut duplicate = fragment.clone();
        duplicate["current_hunk"][field] = Value::Null;
        assert!(test_support::validate_schema_instance(&duplicate, schema).is_err());
    }
    for invalid in [
        json!({}),
        json!({"later_hunks": {"next_call": null}}),
        json!({"current_hunk": {"reason_code": "hunk_fragment_continuation_available"}}),
    ] {
        assert!(test_support::validate_schema_instance(&invalid, schema).is_err());
    }
    let mut invalid_refine = refine;
    invalid_refine["current_hunk"]["next_call"]["arguments"]["continuation"] =
        json!("wcdh2.fragment");
    assert!(test_support::validate_schema_instance(&invalid_refine, schema).is_err());
}

#[test]
fn inspection_truthfulness_schemas_keep_typed_missing_and_canonical_diff_recovery() {
    let specs = registered_tool_specs();

    let search = spec_named(&specs, "search_project_texts");
    let search_failure = &search.output_schema["properties"]["output"]["anyOf"][0]["anyOf"][0]
        ["properties"]["items"]["items"]["properties"]["output"]["anyOf"][1];
    assert!(search_failure["properties"]["reason_code"]["enum"]
        .as_array()
        .unwrap()
        .contains(&json!("not_found")));
    assert!(search_failure["properties"]["failure_stage"]["enum"]
        .as_array()
        .unwrap()
        .contains(&json!("path_resolution")));
    assert!(search_failure["properties"]["detail_code"]["enum"]
        .as_array()
        .unwrap()
        .contains(&json!("not_found")));

    let show_changes = spec_named(&specs, "read_workspace_changes");
    let properties = &show_changes.output_schema["properties"]["output"]["properties"];
    assert!(properties["hunks"]["description"]
        .as_str()
        .unwrap()
        .contains("source_completeness"));
    let file = &properties["hunks"]["items"];
    assert_eq!(file["additionalProperties"], true);
    let hunk = &file["properties"]["hunks"]["items"];
    assert_eq!(hunk["additionalProperties"], true);
    assert!(hunk["properties"].get("truncated").is_none());
    assert_eq!(hunk["required"], json!(["source_completeness"]));
    assert_eq!(
        hunk["properties"]["source_completeness"]["enum"],
        json!(["complete", "unknown"])
    );
    let handoff = &properties["diff_review_handoff"];
    assert_eq!(handoff["required"], json!(["next_call"]));
    assert_eq!(
        handoff["properties"]["next_call"]["properties"]["tool"]["const"],
        "read_git_diff_hunks"
    );
    for legacy in ["scope", "reason", "truncation_reasons", "recovery"] {
        assert!(handoff["properties"].get(legacy).is_none(), "{legacy}");
    }
}

#[test]
fn search_batch_omitted_summary_schema_is_bounded_and_content_free() {
    let schema = output_schema_for_tool("search_project_texts");
    let result = json!({
        "success": true,
        "output": {
            "project": "agent:oe:demo",
            "requested_count": 4,
            "returned_count": 0,
            "succeeded_count": 0,
            "failed_count": 0,
            "items": [],
            "output_truncated": true,
            "truncation_reason": "batch_response_budget",
            "remaining_summaries": [
                {"index": 0, "success": true, "result_mode": "matches", "returned_match_count": 0, "truncated": false},
                {"index": 1, "success": true, "result_mode": "files_with_matches", "returned_file_count": 4, "truncated": false},
                {"index": 2, "success": true, "result_mode": "count", "total_matches": 17, "truncated": false},
                {"index": 3, "success": false, "reason_code": "timeout", "failure_stage": "agent_transport", "detail_code": "timeout"}
            ],
            "suggested_call": {
                "follow_up_kind": "mechanically_followable",
                "tool": "search_project_texts",
                "arguments": {
                    "project": "agent:oe:demo",
                    "queries": [
                        {"pattern": "needle-0"},
                        {"pattern": "needle-1", "result_mode": "files_with_matches"},
                        {"pattern": "needle-2", "result_mode": "count"},
                        {"pattern": "needle-3"}
                    ]
                }
            }
        },
        "error": null
    });
    test_support::validate_schema_instance(&result, &schema).unwrap();

    let mut content_leak = result.clone();
    content_leak["output"]["remaining_summaries"][0]["path"] = json!("src/private.rs");
    assert!(test_support::validate_schema_instance(&content_leak, &schema).is_err());
    let mut raw_error = result.clone();
    raw_error["output"]["remaining_summaries"][3]["error"] = json!("raw backend body");
    assert!(test_support::validate_schema_instance(&raw_error, &schema).is_err());
    let mut incomplete_failure = result.clone();
    incomplete_failure["output"]["remaining_summaries"][3]
        .as_object_mut()
        .unwrap()
        .remove("failure_stage");
    assert!(test_support::validate_schema_instance(&incomplete_failure, &schema).is_err());

    let full = &schema["properties"]["output"]["anyOf"][0]["anyOf"][0];
    let summaries = &full["properties"]["remaining_summaries"];
    assert_eq!(summaries["maxItems"], 8);
    let description = summaries["description"].as_str().unwrap();
    assert!(description.contains("supplementary"));
    assert!(description.contains("canonical whole-query continuation"));
}

fn continuation_feedback_subschema(specs: &[ToolSpec], tool: &str) -> Value {
    let spec = spec_named(specs, tool);
    spec.output_schema["properties"]["output"]["properties"]["continuation_feedback"].clone()
}

fn assert_all_objects_strict(schema: &Value, path: &str, open_boundaries: &[&str]) {
    match schema {
        Value::Object(object) => {
            if object.get("type").and_then(Value::as_str) == Some("object") {
                let additional_properties = object.get("additionalProperties");
                if open_boundaries.contains(&path) {
                    assert!(
                        additional_properties
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                        "{path}: documented open boundary should be additionalProperties:true"
                    );
                } else {
                    assert_eq!(
                        additional_properties.and_then(Value::as_bool),
                        Some(false),
                        "{path}: core object must be additionalProperties:false"
                    );
                }
            }
            for (key, child) in object {
                assert_all_objects_strict(child, &format!("{path}.{key}"), open_boundaries);
            }
        }
        Value::Array(array) => {
            for (index, child) in array.iter().enumerate() {
                assert_all_objects_strict(child, &format!("{path}[{index}]"), open_boundaries);
            }
        }
        _ => {}
    }
}

#[test]
fn agent_continuation_projection_schema_requires_strict_nullable_restart_recovery() {
    let schema = output_schema_for_tool("present_agent_continuation");
    let projection = &schema["properties"]["output"]["properties"]["agent_continuation"];
    assert_eq!(projection["additionalProperties"], false);
    assert!(projection["required"]
        .as_array()
        .unwrap()
        .iter()
        .any(|field| field == "recovery"));

    let recovery_variants = projection["properties"]["recovery"]["anyOf"]
        .as_array()
        .expect("recovery must be nullable through anyOf");
    assert_eq!(recovery_variants.len(), 2);
    let recovery = recovery_variants
        .iter()
        .find(|variant| variant["type"] == "object")
        .expect("recovery object variant");
    assert_eq!(recovery["additionalProperties"], false);
    assert_eq!(recovery["required"], json!(["kind"]));
    assert_eq!(
        recovery["properties"]["kind"]["const"],
        "host_binding_missing_in_process"
    );
    assert!(recovery_variants
        .iter()
        .any(|variant| variant["type"] == "null"));
}

#[test]
fn agent_identity_listing_readiness_schema_is_sparse_and_non_authoritative() {
    let schema = output_schema_for_tool("list_agent_identities");
    let agent = &schema["properties"]["output"]["properties"]["agents"]["items"];
    assert_eq!(agent["additionalProperties"], false);
    let properties = agent["properties"].as_object().unwrap();
    assert_eq!(
        properties["production_auto_resume_available"]["type"],
        "boolean"
    );
    let description = properties["production_auto_resume_available"]["description"]
        .as_str()
        .unwrap();
    for semantic in [
        "continuation readiness only",
        "does not mean idle",
        "reserve capacity",
        "execution authority",
        "guarantee immediate Host scheduling",
    ] {
        assert!(
            description.contains(semantic),
            "missing semantic: {semantic}"
        );
    }
    assert!(agent["required"]
        .as_array()
        .unwrap()
        .iter()
        .any(|field| field == "production_auto_resume_available"));
    assert!(agent["required"]
        .as_array()
        .unwrap()
        .iter()
        .any(|field| field == "agent_continuation_ref"));
    assert_eq!(
        properties["agent_continuation_ref"]["anyOf"][0]["pattern"],
        crate::AGENT_CONTINUATION_REF_PATTERN
    );
    for forbidden in [
        "client_window",
        "client_window_key",
        "window_hash",
        "binding_id",
        "consume_token",
        "claim_fence",
        "credential",
        "transport",
    ] {
        assert!(!properties.contains_key(forbidden), "leaked {forbidden}");
    }
}

#[test]
fn job_terminal_continuation_output_schemas_are_sparse_and_private_app_payload_is_bounded() {
    let present = output_schema_for_tool("present_job_terminal_continuation");
    let projection = &present["properties"]["output"]["properties"]["job_terminal_continuation"];
    assert_eq!(projection["additionalProperties"], false);
    let properties = projection["properties"].as_object().unwrap();
    for required in [
        "wait_id",
        "job_id",
        "state",
        "delivery_state",
        "terminal_status",
        "terminal_outcome",
        "automatic_resume_available",
        "expires_at",
        "fallback_tool",
    ] {
        assert!(properties.contains_key(required), "missing {required}");
    }
    for forbidden in [
        "stdout",
        "stderr",
        "command",
        "environment",
        "cwd",
        "path",
        "client_window",
        "session_id",
        "principal_digest",
        "binding_id",
    ] {
        assert!(!properties.contains_key(forbidden), "leaked {forbidden}");
    }

    let prepare = output_schema_for_tool("prepare_job_terminal_continuation");
    let automatic_message = &prepare["properties"]["output"]["properties"]["app_protocol"]
        ["properties"]["automatic_message"];
    assert_eq!(automatic_message["type"], "string");
    assert_eq!(automatic_message["maxLength"], 1024);
    let serialized = serde_json::to_string(&prepare).unwrap();
    assert!(!serialized.contains("binding_id"));
}

#[test]
fn agent_task_coding_state_schemas_share_run_vocabulary_but_remain_nullable() {
    let run = output_schema_for_tool("observe_coding_agent");
    let run_fields = &run["properties"]["output"]["properties"];
    for tool in [
        "start_agent_task_coding_run",
        "reconcile_agent_task_coding_run",
    ] {
        let schema = output_schema_for_tool(tool);
        let fields = &schema["properties"]["output"]["properties"];
        for (field, run_field) in [
            ("run_state", "state"),
            ("execution_state", "execution_state"),
        ] {
            let expected = json!({"anyOf": [run_fields[run_field], {"type": "null"}]});
            assert_eq!(fields[field], expected, "{tool}.{field}");
            crate::test_support::validate_schema_instance(&Value::Null, &fields[field]).unwrap();
            for wire in run_fields[run_field]["enum"].as_array().unwrap() {
                crate::test_support::validate_schema_instance(wire, &fields[field]).unwrap();
            }
            for invalid in [json!("unknown"), json!(0), json!({})] {
                assert!(
                    crate::test_support::validate_schema_instance(&invalid, &fields[field])
                        .is_err(),
                    "{tool}.{field} accepted {invalid}"
                );
            }
        }
        // Task binding has a non-null terminal object with nullable evidence;
        // the direct CodingAgent API instead makes the whole object nullable.
        let terminal = &fields["terminal"];
        assert_eq!(terminal["type"], "object");
        assert_eq!(terminal["additionalProperties"], false);
        assert_eq!(
            terminal["properties"]["completed_at"]["anyOf"],
            json!([{"type": "integer"}, {"type": "null"}])
        );
    }
}

#[test]
fn start_agent_task_attempt_schema_returns_ref_without_replacing_fence() {
    let schema = output_schema_for_tool("start_agent_task_attempt");
    let properties = schema["properties"]["output"]["properties"]
        .as_object()
        .unwrap();
    assert!(properties.contains_key("attempt_fence"));
    assert!(properties.contains_key("attempt_ref"));
    assert!(properties["attempt_ref"]["description"]
        .as_str()
        .unwrap()
        .contains("Not a credential"));
    let read = output_schema_for_tool("read_agent_task");
    let summary = &read["properties"]["output"]["properties"]["task"]["properties"]["summary"];
    let summary_properties = summary["properties"].as_object().unwrap();
    assert!(summary_properties.contains_key("attempt_ref"));
    assert!(!summary["required"]
        .as_array()
        .unwrap()
        .iter()
        .any(|field| field == "attempt_ref"));
    assert!(!summary_properties.contains_key("attempt_fence"));
    let latest_attempt = &summary_properties["latest_attempt"]["anyOf"][0];
    let read_properties = latest_attempt["properties"].as_object().unwrap();
    assert!(!read_properties.contains_key("attempt_ref"));
    assert!(!read_properties.contains_key("attempt_fence"));
}

#[test]
fn generic_agent_task_read_schema_never_exposes_attempt_fence_or_active_turn_token() {
    let schema = output_schema_for_tool("read_agent_task");
    let latest_attempt = &schema["properties"]["output"]["properties"]["task"]["properties"]
        ["summary"]["properties"]["latest_attempt"]["anyOf"][0];
    let properties = latest_attempt["properties"].as_object().unwrap();
    for forbidden in [
        "attempt_fence",
        "consume_token",
        "active_turn_wake_id",
        "active_turn_consume_token",
    ] {
        assert!(
            !properties.contains_key(forbidden),
            "generic Task read leaked {forbidden}"
        );
    }
}

#[test]
fn goal_plan_observability_schema_is_bounded_soft_and_payload_free() {
    let schema = output_schema_for_tool("present_goal_plan");
    let plan = &schema["properties"]["output"]["properties"]["goal_plan"];
    assert_eq!(plan["properties"]["version"]["const"], 3);
    assert!(plan["required"]
        .as_array()
        .unwrap()
        .iter()
        .any(|field| field == "activity"));
    let activity = &plan["properties"]["activity"];
    assert_eq!(activity["additionalProperties"], false);
    assert_eq!(
        activity["properties"]["idle_threshold_ms"]["const"],
        300_000
    );
    assert_eq!(
        activity["properties"]["state"]["enum"],
        json!(["active", "attention_needed", "unobserved", "not_applicable"])
    );
    let linked = activity["properties"]["linked_window_count"]["anyOf"]
        .as_array()
        .unwrap()
        .iter()
        .find(|variant| variant["type"] == "integer")
        .unwrap();
    assert_eq!(linked["maximum"], 16);
    let active = activity["properties"]["active_meaningful_request_count"]["anyOf"]
        .as_array()
        .unwrap()
        .iter()
        .find(|variant| variant["type"] == "integer")
        .unwrap();
    assert_eq!(active["maximum"], 64);
    assert!(plan["required"]
        .as_array()
        .unwrap()
        .iter()
        .any(|field| field == "continuity"));
    let continuity = &plan["properties"]["continuity"];
    assert_eq!(continuity["additionalProperties"], false);
    assert_eq!(
        continuity["properties"]["state"]["enum"],
        json!([
            "ready",
            "stalled",
            "wake_queued",
            "dispatching",
            "host_accepted",
            "host_unknown",
            "resume_confirmed",
            "not_configured",
            "not_applicable",
            "unavailable"
        ])
    );
    assert_eq!(
        continuity["properties"]["host_delivery"]["enum"],
        json!([
            "not_started",
            "dispatching",
            "accepted",
            "unknown",
            "not_confirmed",
            "not_applicable"
        ])
    );
    assert_eq!(
        continuity["properties"]["fresh_turn"]["enum"],
        json!(["not_confirmed", "confirmed", "not_applicable"])
    );
    assert_eq!(plan["properties"]["execution_progress"]["enum"], json!([
        "awaiting_host", "wake_unconsumed", "unconsumed_recovery_exhausted", "consumed_recovery_exhausted", "external_dependency_blocked", "project_admission_blocked", "attempt_expired", "consumed_attempt_expired",
        "awaiting_evidence", "no_observed_start", "recent_execution_evidence",
        "no_recent_execution_evidence", "checkpoint_overdue", "evidence_coverage_unknown",
        "active_project_jobs"
    ]));
    assert!(!plan["required"].as_array().unwrap().iter().any(|field| field == "execution_progress"));
    let plan_properties = plan["properties"].as_object().unwrap();
    let continuity_properties = continuity["properties"].as_object().unwrap();
    for forbidden in [
        "client_window_key",
        "openai/session",
        "tool_arguments",
        "tool_outputs",
        "wake_id",
        "wake_attempt_id",
        "endpoint_id",
        "binding_id",
        "principal_id",
        "principal_digest",
        "project_path",
        "attempt_fence",
        "consume_token",
        "stdout",
        "stderr",
    ] {
        assert!(
            !plan_properties.contains_key(forbidden)
                && !continuity_properties.contains_key(forbidden),
            "Goal Plan observability schema exposed {forbidden} as a field"
        );
    }
}

#[test]
fn git_diff_hunks_output_schema_keeps_page_and_model_budgets_distinct() {
    let specs = registered_tool_specs();
    let spec = spec_named(&specs, "read_git_diff_hunks");
    let output = &spec.output_schema["properties"]["output"]["properties"];
    assert!(output["max_page_bytes"]["description"]
        .as_str()
        .unwrap()
        .contains("producer-page"));
    let recovery = &output["recovery"]["properties"]["later_hunks"]["properties"]["next_call"]
        ["properties"]["arguments"];
    assert_eq!(
        recovery["properties"]["max_page_bytes"]["minimum"],
        16 * 1024
    );
    assert_eq!(
        recovery["properties"]["max_page_bytes"]["maximum"],
        192 * 1024
    );
    assert!(recovery["required"]
        .as_array()
        .unwrap()
        .iter()
        .any(|field| field == "max_page_bytes"));
}

#[test]
fn git_log_and_directory_listing_expose_parser_ready_next_pages() {
    let specs = registered_tool_specs();

    let git_log =
        &spec_named(&specs, "read_git_log").output_schema["properties"]["output"]["properties"];
    assert!(git_log["next_skip"]["anyOf"].is_array());
    assert!(git_log["next_skip"]["description"]
        .as_str()
        .unwrap()
        .contains("Domain metadata"));
    let continuation = &git_log["suggested_call"]["properties"]["arguments"];
    assert!(continuation["required"]
        .as_array()
        .unwrap()
        .iter()
        .any(|field| field == "head_commit"));
    assert_eq!(continuation["properties"]["head_commit"]["minLength"], 40);
    assert_eq!(continuation["properties"]["head_commit"]["maxLength"], 40);

    let files = &spec_named(&specs, "list_project_files").output_schema["properties"]["output"]
        ["properties"];
    for field in [
        "returned",
        "total_entries",
        "offset",
        "next_offset",
        "truncated",
    ] {
        assert!(
            files.get(field).is_some(),
            "missing list_project_files.{field}"
        );
    }
    assert!(files["next_offset"]["anyOf"].is_array());
    assert!(files["total_entries"]["description"]
        .as_str()
        .unwrap()
        .contains("live directory observation"));
    let next = &files["next_call"];
    assert_eq!(next["properties"]["tool"]["const"], "list_project_files");
    assert!(next["properties"]["arguments"]["properties"]
        .get("offset")
        .is_some());
    assert_eq!(
        next["properties"]["arguments"]["additionalProperties"],
        false
    );
}

#[test]
fn cargo_fmt_output_schema_exposes_bounded_ensure_format_effect_state() {
    let specs = registered_tool_specs();
    let output = output_schema_properties(&specs, "cargo_fmt");
    for field in ["changed", "state_changed"] {
        assert!(output[field]["anyOf"].is_array(), "cargo_fmt.{field}");
        let description = output[field]["description"].as_str().unwrap_or_default();
        assert!(
            description.contains("check=false"),
            "{field}: {description}"
        );
    }
}

#[test]
fn tracked_listing_schema_separates_source_incomplete_from_safe_page_truncation() {
    let specs = registered_tool_specs();
    let properties = output_schema_properties(&specs, "list_project_tracked_files");
    let truncated = properties["truncated"]["description"]
        .as_str()
        .unwrap()
        .to_ascii_lowercase();
    let next_offset = properties["next_offset"]["description"]
        .as_str()
        .unwrap()
        .to_ascii_lowercase();
    let list_truncated = properties["list_truncated"]["description"]
        .as_str()
        .unwrap()
        .to_ascii_lowercase();
    assert!(truncated.contains("completely acquired source"));
    assert!(truncated.contains("list_truncated=true"));
    assert!(next_offset.contains("null"));
    assert!(next_offset.contains("list_truncated=true"));
    assert!(list_truncated.contains("source acquisition"));
    assert!(list_truncated.contains("narrow path"));
}

#[test]
fn continuation_feedback_output_schemas_are_synchronized() {
    let specs = registered_tool_specs();
    for name in ["finish_coding_task", "read_session_handoff"] {
        let spec = spec_named(&specs, name);
        let properties = &spec.output_schema["properties"]["output"]["properties"];
        assert!(
            properties
                .as_object()
                .is_some_and(|properties| properties.contains_key("continuation_feedback")),
            "{name} output schema should expose continuation_feedback"
        );
    }

    let validation_spec = spec_named(&specs, "read_validation_summary");
    let validation_properties =
        &validation_spec.output_schema["properties"]["output"]["properties"];
    assert!(
        validation_properties
            .as_object()
            .is_some_and(|properties| properties.contains_key("validation_delta")),
        "read_validation_summary output schema should expose validation_delta"
    );
}

#[test]
fn continuation_feedback_schema_is_strict_on_core_objects() {
    let specs = registered_tool_specs();
    let schema = continuation_feedback_subschema(&specs, "finish_coding_task");
    assert_all_objects_strict(&schema, "continuation_feedback", &[]);

    let validation_spec = spec_named(&specs, "read_validation_summary");
    let delta =
        &validation_spec.output_schema["properties"]["output"]["properties"]["validation_delta"];
    assert_eq!(
        delta["additionalProperties"].as_bool(),
        Some(false),
        "validation_delta root must be strict"
    );
    assert_all_objects_strict(delta, "validation_delta", &[]);
}

#[test]
fn continuation_feedback_schema_enums_and_signed_ints_are_stable() {
    let specs = registered_tool_specs();
    let schema = continuation_feedback_subschema(&specs, "finish_coding_task");

    let status_enum = schema["properties"]["status"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    assert_eq!(status_enum, ["available", "not_applicable", "unknown"]);

    let validation_status_enum = schema["properties"]["attempt"]["properties"]["validation"]
        ["properties"]["latest_status"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    assert_eq!(
        validation_status_enum,
        [
            "passed",
            "failed",
            "inconclusive",
            "not_run",
            "unknown",
            "unavailable"
        ]
    );

    let boundary_source_enum = schema["properties"]["attempt"]["properties"]["boundary"]
        ["properties"]["source"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    assert_eq!(
        boundary_source_enum,
        [
            "task_instruction",
            "session_start",
            "unavailable",
            "no_events"
        ]
    );

    let outcome_enum = schema["properties"]["attempt"]["properties"]["outcome"]["properties"]
        ["status"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    assert_eq!(outcome_enum, ["in_progress", "blocked", "clean", "unknown"]);

    let recovery_state_enum = schema["properties"]["attempt"]["properties"]["jobs"]["properties"]
        ["recovery_state"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    assert_eq!(
        recovery_state_enum,
        [
            "none",
            "recovering",
            "terminal_pending",
            "active",
            "unknown"
        ]
    );

    let comparison_reason_enum = schema["properties"]["validation_delta"]["properties"]
        ["comparison"]["properties"]["reason_code"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    assert_eq!(
        comparison_reason_enum,
        [
            "no_previous_validation",
            "validation_scope_changed",
            "previous_evidence_incomplete",
            "current_evidence_incomplete",
            "parser_changed",
            "parser_identity_unavailable",
            "test_identity_unavailable",
            "insufficient_scope_identity",
            "validation_not_requested"
        ]
    );

    for key in [
        "passed_delta",
        "failed_delta",
        "ignored_delta",
        "total_delta",
    ] {
        assert_eq!(
            schema["properties"]["validation_delta"]["properties"]["counts"]["properties"][key]
                ["type"],
            "integer",
            "{key} must be a signed integer"
        );
    }
}

#[test]
fn observe_jobs_failure_item_schema_closes_recovery_metadata() {
    let schema = output_schema_for_tool("observe_jobs");
    let validate = |value: &Value| test_support::validate_schema_instance(value, &schema);
    let result = json!({
        "success": true,
        "output": {
            "requested_count": 1,
            "returned_count": 1,
            "succeeded_count": 0,
            "failed_count": 1,
            "items": [{
                "index": 0,
                "job_id": "job-missing",
                "success": false,
                "output": null,
                "error_kind": "unknown_job",
                "suggested_call": {"follow_up_kind": "fallback_recovery", "tool": "list_jobs", "arguments": {}},
                "error": "unknown job"
            }],
            "wait": {
                "outcome": "item_error",
                "waited_ms": 0
            },
            "changed_count": 0,
            "terminal_count": 0,
            "output_truncated": false
        },
        "error": null
    });
    validate(&result).unwrap();

    let mut invalid_update_kind = result.clone();
    invalid_update_kind["output"]["wait"]["update_kind"] = json!("not_an_update_kind");
    assert!(validate(&invalid_update_kind).is_err());

    let mut duplicate_kind = result.clone();
    duplicate_kind["output"]["items"][0]["recovery_kind"] = json!("reobserve");
    assert!(validate(&duplicate_kind).is_err());

    let mut invalid_tool = result.clone();
    invalid_tool["output"]["items"][0]["suggested_call"]["tool"] = json!("computer_list_windows");
    assert!(validate(&invalid_tool).is_err());

    let mut inferred_scope = result.clone();
    inferred_scope["output"]["items"][0]["suggested_call"]["arguments"] =
        json!({"project": "agent:should-not-be-inferred:demo"});
    assert!(validate(&inferred_scope).is_err());

    let mut duplicate_alias = result;
    duplicate_alias["output"]["items"][0]["recovery_tool"] = json!("list_jobs");
    assert!(validate(&duplicate_alias).is_err());
}

#[test]
fn read_continuation_output_schemas_accept_one_action_and_snapshot_truth() {
    let schema = output_schema_for_tool("read_files");
    let mut result = json!({"success": true, "output": {
        "project": "agent:oe:demo", "requested_count": 3, "returned_count": 1,
        "succeeded_count": 1, "failed_count": 0,
        "items": [{"index": 0, "path": "src/0.rs", "success": true, "error": null,
            "output": {"text": "first", "format": "plain", "path": "src/0.rs",
                "read_revision": 3817291045227_u64, "start_line": 1, "limit": 100, "total_lines": 200,
                "returned_lines": 50, "end_line": 50, "has_more": true, "budget_truncated": true}}],
        "output_truncated": true, "truncation_reason": "batch_response_budget",
        "suggested_call": {"follow_up_kind": "mechanically_followable", "tool": "read_files", "arguments": {"project": "agent:oe:demo", "session_id": "wc_sess_abcdefghijklmnop",
            "items": [{"path": "src/0.rs", "start_line": 51, "limit": 50, "expected_read_revision": 3817291045227_u64}, {"path": "src/1.rs"}, {"path": "src/2.rs", "start_line": 4, "limit": 20}]}}
    }});
    test_support::validate_schema_instance(&result, &schema).unwrap();
    let mut invalid_fence = result.clone();
    invalid_fence["output"]["suggested_call"]["arguments"]["items"][0]["expected_read_revision"] =
        json!(0);
    assert!(test_support::validate_schema_instance(&invalid_fence, &schema).is_err());
    let mut digest_leak = result.clone();
    digest_leak["output"]["items"][0]["output"]["sha256"] = json!("b".repeat(64));
    assert!(test_support::validate_schema_instance(&digest_leak, &schema).is_err());
    for field in [
        "continuation",
        "next_index",
        "recommended_order",
        "safe_cursor",
        "continuation_semantics",
    ] {
        let mut duplicate = result.clone();
        duplicate["output"][field] = Value::Null;
        assert!(test_support::validate_schema_instance(&duplicate, &schema).is_err());
    }
    let mut duplicate = result.clone();
    duplicate["output"]["items"][0]["continuation"] = result["output"]["suggested_call"].clone();
    assert!(test_support::validate_schema_instance(&duplicate, &schema).is_err());
    let mut missing_snapshot = result.clone();
    missing_snapshot["output"]["items"][0]["output"]
        .as_object_mut()
        .unwrap()
        .remove("read_revision");
    assert!(test_support::validate_schema_instance(&missing_snapshot, &schema).is_err());
    result["output"]["items"] = json!([]);
    result["output"]["returned_count"] = json!(0);
    result["output"]["succeeded_count"] = json!(0);
    result["output"]["suggested_call"]["arguments"]["max_result_bytes"] = json!(524288);
    test_support::validate_schema_instance(&result, &schema).unwrap();
    result["output"]
        .as_object_mut()
        .unwrap()
        .remove("suggested_call");
    result["output"]["truncation_reason"] = json!("hard_result_cap");
    test_support::validate_schema_instance(&result, &schema).unwrap();
}

#[test]
fn read_recovery_schemas_keep_transport_and_recorder_identifiers_private() {
    for tool in ["read_files"] {
        let schema = output_schema_for_tool(tool);
        let serialized = serde_json::to_string(&schema).unwrap();
        for forbidden in ["window_id", "client_window", "recording_session_id"] {
            assert!(
                !serialized.contains(forbidden),
                "{tool} recovery schema must not publish {forbidden}: {serialized}"
            );
        }
    }
}

#[test]
fn model_visible_tool_definitions_have_explicit_output_schema_coverage() {
    let specs = registered_tool_specs();
    let default_fields = default_output_schema_field_names();
    let default_schema_names = specs
        .iter()
        .filter(|spec| output_schema_field_names(spec) == default_fields)
        .map(|spec| spec.name.as_str())
        .collect::<Vec<_>>();

    assert!(
        default_schema_names.is_empty(),
        "model-visible tools must declare explicit output schemas: {default_schema_names:?}"
    );
}

#[test]
fn ssh_resource_declares_explicit_canonical_action_output_fields() {
    let specs = registered_tool_specs();
    let spec = spec_named(&specs, "manage_ssh_resource");
    let fields = output_schema_field_names(spec);
    for field in [
        "runner",
        "binding",
        "resources",
        "resource",
        "persisted",
        "active",
        "restart_required",
        "error_kind",
        "dispatch_state",
    ] {
        assert!(
            fields.contains(field),
            "manage_ssh_resource missing {field}"
        );
    }
    assert_ne!(fields, default_output_schema_field_names());
}

#[test]
fn key_tool_output_schemas_include_expected_fields() {
    let specs = registered_tool_specs();
    let has_output_field = |name: &str, field: &str| {
        let spec = spec_named(&specs, name);
        spec.output_schema["properties"]["output"]["properties"]
            .as_object()
            .is_some_and(|props| props.contains_key(field))
    };

    for field in [
        "session_id",
        "project",
        "title",
        "execution_context",
        "previous_execution_context",
        "changed",
        "created_at",
        "updated_at",
    ] {
        assert!(
            has_output_field("update_session_context", field),
            "update_session_context missing {field}"
        );
    }

    for field in [
        "duration_ms",
        "exit_code",
        "stdout_tail",
        "stderr_tail",
        "stdout_lines",
        "stderr_lines",
        "stdout_truncated",
        "stderr_truncated",
        "command_started",
        "command_completed",
        "command_ok",
        "failure_kind",
        "tool_failure",
        "purpose",
        "process_summary",
        "cwd",
        "executor",
        "execution_source",
        "execution_state",
        "expectation_satisfied",
        "promoted_to_job",
        "terminal",
        "job_id",
        "job_status",
        "observation_token",
        "effective_timeout_secs",
        "continuation",
        "sync_wait_secs",
        "async_handoff_available",
    ] {
        assert!(
            has_output_field("run_process", field),
            "run_process missing {field}"
        );
    }
    assert_eq!(
        output_schema_property(&specs, "run_process", "execution_state")["enum"],
        serde_json::json!([
            "not_started",
            "outcome_unknown",
            "completed",
            "timed_out",
            "pending",
            "queued",
            "running"
        ])
    );
    let run_process_schema = &spec_named(&specs, "run_process").output_schema;
    for (state, command_started, command_completed) in [
        ("not_started", false, false),
        ("outcome_unknown", true, false),
        ("completed", true, true),
        ("timed_out", true, false),
    ] {
        test_support::validate_schema_instance(
            &serde_json::json!({
                "success": false,
                "output": {
                    "execution_state": state,
                    "command_started": command_started,
                    "command_completed": command_completed
                },
                "error": null
            }),
            run_process_schema,
        )
        .unwrap_or_else(|error| panic!("run_process state {state} should validate: {error}"));
    }
    for (state, command_started, job_status) in [
        ("queued", false, "agent_queued"),
        ("running", true, "running"),
    ] {
        test_support::validate_schema_instance(
            &structured_execution_output(
                "run_process",
                state,
                command_started,
                false,
                true,
                false,
                Some("job-1"),
                Some(job_status),
            ),
            run_process_schema,
        )
        .unwrap_or_else(|error| {
            panic!("run_process handoff state {state} should validate: {error}")
        });
    }
    assert!(
        test_support::validate_schema_instance(
            &serde_json::json!({
                "success": false,
                "output": {
                    "execution_state": "started",
                    "command_started": true,
                    "command_completed": false
                },
                "error": null
            }),
            run_process_schema,
        )
        .is_err(),
        "run_process must reject lifecycle states outside the terminal and handoff contract"
    );
    assert!(
        test_support::validate_schema_instance(
            &serde_json::json!({
                "success": false,
                "output": {
                    "execution_state": "not_started",
                    "command_started": true,
                    "command_completed": false
                },
                "error": null
            }),
            run_process_schema,
        )
        .is_err(),
        "run_process must reject lifecycle booleans that contradict execution_state"
    );
    assert!(
        test_support::validate_schema_instance(
            &serde_json::json!({
                "success": false,
                "output": {
                    "failure_kind": "permission_denied",
                    "tool_failure": true
                },
                "error": "permission denied"
            }),
            run_process_schema,
        )
        .is_err(),
        "an execution-style run_process denial must include the canonical lifecycle tuple"
    );
    for (tool_name, schema) in [
        ("run_process", run_process_schema),
        (
            "run_script",
            &spec_named(&specs, "run_script").output_schema,
        ),
    ] {
        assert!(
            test_support::validate_schema_instance(
                &serde_json::json!({
                    "success": true,
                    "output": {
                        "execution_state": "completed",
                        "command_started": true,
                        "command_completed": true,
                        "command_ok": true,
                        "exit_code": 0,
                        "observation_token": "orphan-observation"
                    },
                    "error": null
                }),
                schema,
            )
            .is_err(),
            "{tool_name} must reject an observation_token without the full continuation tuple"
        );
    }
    let process_started_description =
        output_schema_property(&specs, "run_process", "command_started")["description"]
            .as_str()
            .expect("run_process command_started description");
    assert!(process_started_description.contains("outcome_unknown"));

    for field in [
        "duration_ms",
        "exit_code",
        "stdout_tail",
        "stderr_tail",
        "stdout_lines",
        "stderr_lines",
        "stdout_truncated",
        "stderr_truncated",
        "command_started",
        "command_completed",
        "command_ok",
        "failure_kind",
        "tool_failure",
        "purpose",
        "script_summary",
        "language",
        "cwd",
        "executor",
        "execution_source",
        "execution_state",
        "promoted_to_job",
        "terminal",
        "job_id",
        "job_status",
        "observation_token",
        "effective_timeout_secs",
        "continuation",
        "sync_wait_secs",
        "async_handoff_available",
    ] {
        assert!(
            has_output_field("run_script", field),
            "run_script missing {field}"
        );
    }
    assert_eq!(
        output_schema_property(&specs, "run_script", "language")["enum"],
        serde_json::json!([
            "sh",
            "bash",
            "powershell",
            "python",
            "javascript",
            "typescript"
        ])
    );
    assert_eq!(
        output_schema_property(&specs, "run_script", "execution_source")["const"],
        "run_script"
    );
    let run_script_schema = &spec_named(&specs, "run_script").output_schema;
    for (state, command_started, command_completed) in [
        ("not_started", false, false),
        ("outcome_unknown", true, false),
        ("completed", true, true),
        ("timed_out", true, false),
    ] {
        test_support::validate_schema_instance(
            &serde_json::json!({
                "success": false,
                "output": {
                    "execution_source": "run_script",
                    "execution_state": state,
                    "command_started": command_started,
                    "command_completed": command_completed
                },
                "error": null
            }),
            run_script_schema,
        )
        .unwrap_or_else(|error| panic!("run_script state {state} should validate: {error}"));
    }
    for (state, command_started, job_status) in [
        ("queued", false, "agent_queued"),
        ("running", true, "running"),
    ] {
        test_support::validate_schema_instance(
            &structured_execution_output(
                "run_script",
                state,
                command_started,
                false,
                true,
                false,
                Some("job-1"),
                Some(job_status),
            ),
            run_script_schema,
        )
        .unwrap_or_else(|error| {
            panic!("run_script handoff state {state} should validate: {error}")
        });
    }
    assert!(
        test_support::validate_schema_instance(
            &serde_json::json!({
                "success": false,
                "output": {
                    "execution_source": "run_script",
                    "execution_state": "completed",
                    "command_started": true,
                    "command_completed": false
                },
                "error": null
            }),
            run_script_schema,
        )
        .is_err(),
        "run_script must reject lifecycle booleans that contradict execution_state"
    );
    assert!(
        test_support::validate_schema_instance(
            &serde_json::json!({
                "success": false,
                "output": {
                    "failure_kind": "permission_denied",
                    "tool_failure": true
                },
                "error": "permission denied"
            }),
            run_script_schema,
        )
        .is_err(),
        "an execution-style run_script denial must include the canonical lifecycle tuple"
    );

    for (tool, execution_source, schema) in [
        ("run_process", "run_process", run_process_schema),
        ("run_script", "run_script", run_script_schema),
    ] {
        let mut uncertain = structured_execution_output(
            execution_source,
            "outcome_unknown",
            true,
            false,
            true,
            false,
            Some("job-1"),
            Some("lost"),
        );
        uncertain["success"] = json!(false);
        uncertain["error"] = json!("execution outcome is unknown");
        uncertain["output"]["promoted_to_job"] = json!(true);
        uncertain["output"]["observation_token"] = json!("observation");
        uncertain["output"]["async_handoff_available"] = json!(true);
        uncertain["output"]["command_ok"] = json!(false);
        uncertain["output"]["failure_kind"] = json!("outcome_unknown");
        uncertain["output"]["tool_failure"] = json!(true);
        test_support::validate_schema_instance(&uncertain, schema).unwrap_or_else(|error| {
            panic!("{tool} must admit an uncertain execution with its exact recovery Job: {error}")
        });
    }

    for (tool, execution_source, schema) in [
        ("run_process", "run_process", run_process_schema),
        ("run_script", "run_script", run_script_schema),
    ] {
        let mut promoted_without_job_id = structured_execution_output(
            execution_source,
            "running",
            true,
            false,
            true,
            false,
            Some("job-1"),
            Some("running"),
        );
        promoted_without_job_id["output"]
            .as_object_mut()
            .expect("output object")
            .remove("job_id");
        let impossible = [
            ("promoted execution without job_id", promoted_without_job_id),
            (
                "running execution with command_started=false",
                structured_execution_output(
                    execution_source,
                    "running",
                    false,
                    false,
                    true,
                    false,
                    Some("job-1"),
                    Some("running"),
                ),
            ),
            ("promoted execution with async_handoff_available=false", {
                let mut instance = structured_execution_output(
                    execution_source,
                    "running",
                    true,
                    false,
                    true,
                    false,
                    Some("job-1"),
                    Some("running"),
                );
                instance["output"]["async_handoff_available"] = serde_json::json!(false);
                instance
            }),
            (
                "queued execution with command_completed=true",
                structured_execution_output(
                    execution_source,
                    "queued",
                    false,
                    true,
                    true,
                    false,
                    Some("job-1"),
                    Some("agent_queued"),
                ),
            ),
            (
                "completed execution promoted to a Job",
                structured_execution_output(
                    execution_source,
                    "completed",
                    true,
                    true,
                    true,
                    false,
                    Some("job-1"),
                    Some("completed"),
                ),
            ),
            ("handoff without its observation token", {
                let mut instance = structured_execution_output(
                    execution_source,
                    "running",
                    true,
                    false,
                    true,
                    false,
                    Some("job-1"),
                    Some("running"),
                );
                instance["output"]["continuation"]["arguments"]["items"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("after_observation_token");
                instance
            }),
            (
                "not_started execution with command_started=true",
                structured_execution_output(
                    execution_source,
                    "not_started",
                    true,
                    false,
                    false,
                    true,
                    None,
                    None,
                ),
            ),
            (
                "timed_out execution with command_completed=true",
                structured_execution_output(
                    execution_source,
                    "timed_out",
                    true,
                    true,
                    false,
                    true,
                    None,
                    None,
                ),
            ),
        ];
        for (description, instance) in impossible {
            assert!(
                test_support::validate_schema_instance(&instance, schema,).is_err(),
                "{tool} schema must reject {description}"
            );
        }
    }

    for field in [
        "duration_ms",
        "exit_code",
        "stdout_tail",
        "stderr_tail",
        "stdout_lines",
        "stderr_lines",
        "stdout_truncated",
        "stderr_truncated",
        "command_started",
        "command_completed",
        "command_ok",
        "failure_kind",
        "tool_failure",
        "purpose",
        "command_summary",
        "cwd",
        "shell",
        "executor",
        "ssh_resource",
        "execution_state",
    ] {
        assert!(
            has_output_field("run_shell", field),
            "run_shell missing {field}"
        );
    }
    let run_shell_started_description =
        output_schema_property(&specs, "run_shell", "command_started")["description"]
            .as_str()
            .expect("run_shell command_started description");
    assert!(
        run_shell_started_description.contains("outcome_unknown"),
        "run_shell command_started must describe conservative unknown-outcome semantics: {run_shell_started_description}"
    );
    let run_shell_state_description =
        output_schema_property(&specs, "run_shell", "execution_state")["description"]
            .as_str()
            .expect("run_shell execution_state description");
    for state in ["not_started", "outcome_unknown", "completed", "timed_out"] {
        assert!(
            run_shell_state_description.contains(state),
            "run_shell execution_state description missing {state}: {run_shell_state_description}"
        );
    }
    for name in ["cargo_fmt", "cargo_check", "cargo_test", "go_test"] {
        for redundant in [
            "observation_token",
            "continuation_semantics",
            "execution_source",
            "purpose",
            "executor",
            "shell",
        ] {
            assert!(
                !has_output_field(name, redundant),
                "{name} model projection must not expose {redundant}"
            );
        }
        let continuation = output_schema_property(&specs, name, "continuation");
        assert_eq!(continuation["properties"]["tool"]["const"], "observe_jobs");
        assert_eq!(
            continuation["properties"]["arguments"]["properties"]["wait_secs"]["maximum"],
            webcodex_core::runtime_contract::MAX_JOB_OBSERVATION_WAIT_SECS
        );
        assert_eq!(
            continuation["properties"]["arguments"]["properties"]["wait_secs"]["minimum"],
            1
        );
        assert!(
            continuation["properties"]["arguments"]["properties"]["wait_secs"]
                .get("const")
                .is_none()
        );
        assert_eq!(
            continuation["properties"]["arguments"]["properties"]["wake_on"]["const"],
            "terminal"
        );
        assert!(continuation["properties"]["arguments"]["required"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("items")));
        assert_eq!(
            continuation["properties"]["arguments"]["properties"]["items"]["items"]["properties"]
                ["page"]["type"],
            "boolean"
        );
        assert!(!has_output_field(name, "pending_strategy"));
        assert!(
            has_output_field(name, "failure_kind"),
            "{name} missing failure_kind"
        );
        let description = output_schema_property(&specs, name, "failure_kind")["description"]
            .as_str()
            .expect("cargo failure_kind description");
        assert!(
            description.contains("validation_failed"),
            "{name} failure_kind description should mention validation_failed: {description}"
        );
        assert!(
            description.contains("outcome_unknown"),
            "{name} failure_kind description should mention outcome_unknown: {description}"
        );
        let state_description = output_schema_property(&specs, name, "execution_state")
            ["description"]
            .as_str()
            .expect("cargo execution_state description");
        for state in [
            "pending",
            "not_started",
            "outcome_unknown",
            "completed",
            "timed_out",
        ] {
            assert!(
                state_description.contains(state),
                "{name} execution_state description missing {state}: {state_description}"
            );
        }
    }
    for field in ["tests_detected", "tests_run_count", "zero_tests_run"] {
        for name in ["cargo_test", "go_test"] {
            assert!(has_output_field(name, field), "{name} missing {field}");
        }
        assert!(
            !has_output_field("cargo_fmt", field),
            "cargo_fmt should not expose cargo_test zero-tests metadata field {field}"
        );
        assert!(
            !has_output_field("cargo_check", field),
            "cargo_check should not expose cargo_test zero-tests metadata field {field}"
        );
    }
    assert!(has_output_field("cargo_test", "diagnostics"));
    assert!(has_output_field("cargo_check", "diagnostics"));
    assert!(!has_output_field("cargo_fmt", "diagnostics"));
    let diagnostics_schema = output_schema_property(&specs, "cargo_test", "diagnostics");
    assert_eq!(diagnostics_schema["type"], "object");
    let diagnostics_props = diagnostics_schema["properties"]
        .as_object()
        .expect("cargo_test diagnostics schema properties");
    for field in [
        "available",
        "parser",
        "reason",
        "diagnostic_count",
        "diagnostics",
        "returned_diagnostic_count",
        "diagnostics_truncated",
        "invalid_diagnostics_omitted",
        "test_summary",
        "failed_test_details",
        "failed_test_details_truncated",
        "truncated",
    ] {
        assert!(
            diagnostics_props.contains_key(field),
            "cargo_test diagnostics schema missing {field}"
        );
    }
    for removed in [
        "first_diagnostic",
        "failed_tests",
        "first_failed_test",
        "failed_tests_truncated",
    ] {
        assert!(
            !diagnostics_props.contains_key(removed),
            "cargo_test diagnostics schema must not retain removed field {removed}"
        );
    }
    assert_eq!(diagnostics_props["diagnostics"]["maxItems"], 20);
    assert_eq!(diagnostics_props["failed_test_details"]["maxItems"], 20);
    assert_eq!(
        diagnostics_props["parser"]["enum"],
        json!(["structured_validation_parser"])
    );
    assert_eq!(
        diagnostics_props["failed_test_details_truncated"]["type"],
        "boolean"
    );
    assert_eq!(
        diagnostics_schema["additionalProperties"], false,
        "cargo_test diagnostics schema must close undeclared fields"
    );
    assert_eq!(
        diagnostics_props["test_summary"]["additionalProperties"], false,
        "cargo_test diagnostics.test_summary schema must close undeclared fields"
    );
    let summary_props = diagnostics_props["test_summary"]["properties"]
        .as_object()
        .expect("cargo_test diagnostics.test_summary properties");
    for field in ["passed", "failed", "ignored"] {
        assert!(
            summary_props.contains_key(field),
            "cargo_test diagnostics.test_summary missing {field}"
        );
    }
    for field in ["project", "path", "entries", "truncated"] {
        assert!(
            has_output_field("list_project_files", field),
            "list_project_files missing {field}"
        );
    }
    for field in [
        "schema_version",
        "project",
        "path",
        "deterministic",
        "project_types",
        "manifests",
        "key_files",
        "roots",
        "top_level",
        "suggested_next_reads",
        "scan",
        "warnings",
    ] {
        assert!(
            has_output_field("read_project_overview", field),
            "read_project_overview missing {field}"
        );
    }
    assert!(
        !output_schema_properties(&specs, "list_project_files").contains_key("count"),
        "list_project_files schema must not invent a count field absent from runtime output"
    );
    let file_entries = output_schema_property(&specs, "list_project_files", "entries");
    let file_entry_props = file_entries["items"]["properties"]
        .as_object()
        .expect("list_project_files entries item properties");
    for field in ["path", "kind"] {
        assert!(
            file_entry_props.contains_key(field),
            "list_project_files entry missing {field}"
        );
    }
    for field in [
        "job_id",
        "kind",
        "status",
        "project",
        "ssh_resource",
        "last_update_seq",
        "continuation",
    ] {
        assert!(
            has_output_field("run_job", field),
            "run_job missing {field}"
        );
    }
    for field in [
        "already_finished",
        "already_stop_requested",
        "stop_request_accepted",
        "target_was_active_at_request",
        "terminal",
        "terminal_pending",
        "final_status",
        "stop_effect",
        "job_id",
        "project",
        "status_before",
        "status_after",
        "command_started",
        "ownership_basis",
    ] {
        assert!(
            has_output_field("stop_job", field),
            "stop_job missing {field}"
        );
    }
    for field in ["jobs", "count", "truncated"] {
        assert!(
            has_output_field("list_jobs", field),
            "list_jobs missing {field}"
        );
    }
    let jobs_schema = output_schema_property(&specs, "list_jobs", "jobs");
    let jobs_description = jobs_schema["description"]
        .as_str()
        .expect("list_jobs jobs description")
        .to_lowercase();
    assert!(
        jobs_description.contains("bounded") && jobs_description.contains("never includes stdout"),
        "list_jobs jobs description must describe bounded metadata without stdout/stderr bodies: {jobs_description}"
    );
    let job_summary_props = jobs_schema["items"]["properties"]
        .as_object()
        .expect("list_jobs item properties");
    for field in [
        "job_id",
        "kind",
        "status",
        "project",
        "session_id",
        "ssh_resource",
        "executor",
        "created_at",
        "started_at",
        "ended_at",
        "exit_code",
        "command_execution_state",
        "structured_execution",
    ] {
        assert!(
            job_summary_props.contains_key(field),
            "list_jobs summary missing {field}"
        );
    }
    for forbidden in ["stdout", "stderr"] {
        assert!(
            !job_summary_props.contains_key(forbidden),
            "list_jobs summary schema must not expose {forbidden} bodies"
        );
    }
    for field in [
        "path",
        "exists",
        "missing",
        "bytes",
        "sha256",
        "mime_type",
        "modified_at",
    ] {
        assert!(
            has_output_field("read_project_artifact_metadata", field),
            "read_project_artifact_metadata missing {field}"
        );
    }
    for field in [
        "path",
        "file_bytes",
        "offset",
        "bytes_returned",
        "content_base64",
        "next_offset",
        "truncated",
        "eof",
        "suggested_call",
    ] {
        assert!(
            has_output_field("read_project_artifact_chunk", field),
            "read_project_artifact_chunk missing {field}"
        );
    }
    let artifact_specs = registered_tool_specs();
    let artifact_next = &spec_named(&artifact_specs, "read_project_artifact_chunk").output_schema
        ["properties"]["output"]["properties"]["suggested_call"]["properties"]["arguments"];
    assert_eq!(
        artifact_next["required"],
        json!([
            "project",
            "path",
            "encoding",
            "offset",
            "length",
            "expected_sha256"
        ])
    );
    assert_eq!(artifact_next["properties"]["encoding"]["const"], "base64");
    assert_eq!(
        artifact_next["properties"]["expected_sha256"]["minLength"],
        64
    );
    assert_eq!(
        artifact_next["properties"]["expected_sha256"]["maxLength"],
        64
    );
    assert_eq!(
        artifact_next["properties"]["expected_sha256"]["pattern"],
        "^[0-9a-f]{64}$"
    );

    let upload_progress_fields = [
        "path",
        "upload_id",
        "received_bytes",
        "next_offset",
        "expected_bytes",
        "expected_sha256",
        "committed",
    ];
    for field in upload_progress_fields {
        assert!(
            has_output_field("begin_artifact_upload", field),
            "begin_artifact_upload missing {field}"
        );
        assert!(
            has_output_field("upload_artifact_chunk", field),
            "upload_artifact_chunk missing {field}"
        );
    }
    for field in [
        "path",
        "upload_id",
        "bytes",
        "received_bytes",
        "expected_bytes",
        "expected_sha256",
        "sha256",
        "committed",
    ] {
        assert!(
            has_output_field("finish_artifact_upload", field),
            "finish_artifact_upload missing {field}"
        );
    }
    for field in [
        "path",
        "upload_id",
        "received_bytes",
        "aborted",
        "temp_file_removed",
        "sidecar_removed",
        "final_file_touched",
        "final_file_exists",
        "changed_path_details",
    ] {
        assert!(
            has_output_field("abort_artifact_upload", field),
            "abort_artifact_upload missing {field}"
        );
    }
    for field in [
        "service",
        "version",
        "build",
        "auth_enabled",
        "configured_public_url",
        "effective_config",
        "runners",
        "projects",
        "jobs",
        "tools",
        "authority",
        "quic",
    ] {
        assert!(
            has_output_field("get_runtime_status", field),
            "get_runtime_status missing {field}"
        );
    }
    assert!(!has_output_field("get_runtime_status", "agents"));
    for field in ["runners", "summary", "count"] {
        assert!(has_output_field("list_runners", field));
    }
    for legacy in ["agents", "clients"] {
        assert!(!has_output_field("list_runners", legacy));
    }
    for field in ["projects", "count", "recommended_for_smoke"] {
        assert!(
            has_output_field("list_projects", field),
            "list_projects missing {field}"
        );
    }
}

#[test]
fn project_onboarding_output_schemas_include_result_metadata_fields() {
    let specs = registered_tool_specs();

    for field in [
        "id",
        "agent_project_id",
        "client_id",
        "name",
        "path",
        "description",
        "project_record_path",
        "created_config",
        "overwritten",
        "allow_patch",
    ] {
        assert!(
            output_schema_properties(&specs, "register_project").contains_key(field),
            "register_project missing {field}"
        );
    }

    for field in [
        "id",
        "agent_project_id",
        "client_id",
        "name",
        "path",
        "description",
        "project_record_path",
        "created_directory",
        "created_config",
        "overwritten",
        "allow_patch",
        "template",
        "git_initialized",
    ] {
        assert!(
            output_schema_properties(&specs, "create_project").contains_key(field),
            "create_project missing {field}"
        );
    }

    for tool in ["register_project", "create_project"] {
        let props = output_schema_properties(&specs, tool);
        for forbidden in [
            "token",
            "secret",
            "env",
            "stdout",
            "stderr",
            "command",
            "file_content",
            "content",
        ] {
            assert!(
                !props.contains_key(forbidden),
                "{tool} output schema must not advertise {forbidden}"
            );
        }

        let descriptions = output_schema_description_text(props);
        for phrase in [
            "result metadata",
            "does not include file content",
            "does not expose environment, token, or secret values",
            "does not bypass authorization, permission, allowed-root, or runner path policy",
        ] {
            assert!(
                descriptions.contains(phrase),
                "{tool} output schema descriptions should mention {phrase}: {descriptions}"
            );
        }

        for field in ["path", "project_record_path"] {
            let description = output_schema_property(&specs, tool, field)["description"]
                .as_str()
                .expect("path-like field description")
                .to_lowercase();
            assert!(
                description.contains("result metadata path")
                    && description.contains("not file content"),
                "{tool} {field} description must describe metadata path only: {description}"
            );
        }

        for field in ["created_config", "overwritten"] {
            let description = output_schema_property(&specs, tool, field)["description"]
                .as_str()
                .expect("outcome field description")
                .to_lowercase();
            assert!(
                description.contains("result outcome metadata"),
                "{tool} {field} description must describe outcome metadata: {description}"
            );
        }
    }

    let created_directory_description =
        output_schema_property(&specs, "create_project", "created_directory")["description"]
            .as_str()
            .expect("created_directory description")
            .to_lowercase();
    assert!(
        created_directory_description.contains("result outcome metadata"),
        "create_project created_directory description must describe outcome metadata: {created_directory_description}"
    );

    let template_description = output_schema_property(&specs, "create_project", "template")
        ["description"]
        .as_str()
        .expect("template description")
        .to_lowercase();
    assert!(
        template_description.contains("does not change")
            && template_description.contains("template behavior"),
        "create_project template description must not imply behavior changes: {template_description}"
    );

    let git_description = output_schema_property(&specs, "create_project", "git_initialized")
        ["description"]
        .as_str()
        .expect("git_initialized description")
        .to_lowercase();
    assert!(
        git_description.contains("does not change") && git_description.contains("git-init"),
        "create_project git_initialized description must not imply behavior changes: {git_description}"
    );
}

#[test]
fn cleanup_tool_output_schemas_include_metadata_fields() {
    let specs = registered_tool_specs();

    for field in ["restored_paths", "command_result"] {
        assert!(
            output_schema_properties(&specs, "restore_git_paths").contains_key(field),
            "restore_git_paths missing {field}"
        );
    }
    for field in ["discarded_untracked_paths", "command_result"] {
        assert!(
            output_schema_properties(&specs, "discard_untracked").contains_key(field),
            "discard_untracked missing {field}"
        );
    }

    let restored = output_schema_property(&specs, "restore_git_paths", "restored_paths");
    assert_eq!(restored["type"], "array");
    assert_eq!(restored["items"]["type"], "string");

    let discarded =
        output_schema_property(&specs, "discard_untracked", "discarded_untracked_paths");
    assert_eq!(discarded["type"], "array");
    assert_eq!(discarded["items"]["type"], "string");
}

#[test]
fn cleanup_output_schemas_describe_result_metadata_only() {
    let specs = registered_tool_specs();

    for tool in ["restore_git_paths", "discard_untracked"] {
        let props = output_schema_properties(&specs, tool);
        for forbidden in [
            "content",
            "file_content",
            "stdout",
            "stderr",
            "stdin",
            "env",
            "token",
            "secret",
            "command",
            "shell_command",
        ] {
            assert!(
                !props.contains_key(forbidden),
                "{tool} output schema must not advertise {forbidden}"
            );
        }

        let description = output_schema_property(&specs, tool, "command_result")["description"]
            .as_str()
            .unwrap_or("")
            .to_lowercase();
        for phrase in [
            "fixed git cleanup",
            "result metadata",
            "not a general shell-execution interface",
        ] {
            assert!(
                description.contains(phrase),
                "{tool} command_result description should mention {phrase}: {description}"
            );
        }
    }
}

#[test]
fn write_project_file_output_schema_include_metadata_fields() {
    let specs = exact_manifest_specialist_tool_specs();

    // The removed legacy edit tools (`replace_in_file` and friends) are no
    // longer known tools, so they have no public ToolSpec/output schema.
    // Only the visible whole-file write tool's metadata schema is asserted
    // here.

    for field in [
        "path",
        "created",
        "overwritten",
        "bytes_written",
        "sha256",
        "changed",
        "state_changed",
        "execution_state",
        "error_kind",
        "failure_kind",
        "recovery",
    ] {
        assert!(
            output_schema_properties(&specs, "write_project_file").contains_key(field),
            "write_project_file missing {field}"
        );
    }
    assert!(!output_schema_properties(&specs, "write_project_file").contains_key("warning"));
    for removed in [
        "recovery_action",
        "retry_guidance",
        "expected_read_revision",
        "reread_required",
        "suggested_call",
        "error",
    ] {
        assert!(
            !output_schema_properties(&specs, "write_project_file").contains_key(removed),
            "write_project_file still exposes {removed}"
        );
    }
    assert_eq!(
        output_schema_property(&specs, "write_project_file", "bytes_written")["type"],
        "integer"
    );
    assert!(
        output_schema_property(&specs, "write_project_file", "state_changed")["anyOf"].is_array()
    );
    assert_eq!(
        output_schema_property(&specs, "write_project_file", "execution_state")["enum"],
        json!(["not_started", "completed", "outcome_unknown"])
    );
}

#[test]
fn cleanup_and_compatibility_write_output_schemas_do_not_advertise_broad_exfiltration() {
    let mut specs = registered_tool_specs();
    specs.extend(exact_manifest_specialist_tool_specs());

    for tool in [
        "restore_git_paths",
        "discard_untracked",
        "write_project_file",
    ] {
        let props = output_schema_properties(&specs, tool);
        for forbidden in [
            "content",
            "file_content",
            "stdout",
            "stderr",
            "stdin",
            "env",
            "environment",
            "token",
            "secret",
            "old",
            "new",
            "command",
            "shell_command",
        ] {
            assert!(
                !props.contains_key(forbidden),
                "{tool} output schema must not advertise {forbidden}"
            );
        }
    }

    for tool in ["write_project_file"] {
        let descriptions = output_schema_description_text(output_schema_properties(&specs, tool));
        for phrase in [
            "result metadata",
            "does not include file content",
            "not a shell-execution interface",
            "does not expose environment, token, or secret values",
        ] {
            assert!(
                descriptions.contains(phrase),
                "{tool} output schema descriptions should mention {phrase}: {descriptions}"
            );
        }
    }
}

#[test]
fn computer_recovery_output_schemas_use_canonical_action_shapes() {
    let specs = registered_tool_specs();
    for spec in specs.iter().filter(|spec| {
        crate::lookup_tool_definition(&spec.name)
            .is_some_and(|d| d.category == crate::TOOL_CATEGORY_COMPUTER)
    }) {
        let props = spec.output_schema["properties"]["output"]["properties"]
            .as_object()
            .unwrap_or_else(|| panic!("{} output properties", spec.name));
        assert!(
            !props.contains_key("recovery_tool"),
            "{} still declares legacy recovery_tool",
            spec.name
        );
        assert!(
            props.contains_key("suggested_call"),
            "{} suggested_call",
            spec.name
        );
        assert!(
            props.contains_key("reconcile_with"),
            "{} reconcile_with",
            spec.name
        );
    }

    let suggested = output_schema_property(&specs, "control_computer", "suggested_call");
    let variants = suggested["oneOf"]
        .as_array()
        .expect("Computer suggested_call oneOf");
    for (action, required) in [
        ("windows", vec!["action", "client_id"]),
        ("applications", vec!["action", "client_id"]),
        ("displays", vec!["action", "client_id"]),
        (
            "snapshot_display",
            vec!["action", "client_id", "display_id"],
        ),
    ] {
        let variant = variants
            .iter()
            .find(|variant| {
                variant["properties"]["tool"]["const"] == "observe_computer"
                    && variant["properties"]["arguments"]["properties"]["action"]["const"] == action
            })
            .unwrap_or_else(|| panic!("missing Computer recovery action {action}"));
        assert_eq!(
            variant["properties"]["arguments"]["required"],
            serde_json::json!(required)
        );
        assert_eq!(
            variant["properties"]["arguments"]["additionalProperties"],
            false
        );
    }
    assert!(variants.iter().any(|variant| {
        variant["properties"]["tool"]["const"] == "read_project_artifact_metadata"
    }));

    let schema = output_schema_for_tool("observe_computer");
    let canonical_recovery = json!({
        "success": false,
        "output": {
            "suggested_call": {
                "follow_up_kind": "fallback_recovery",
                "tool": "observe_computer",
                "arguments": {"action": "windows", "client_id": "special"}
            }
        },
        "error": "reobserve"
    });
    test_support::validate_schema_instance(&canonical_recovery, &schema).unwrap();
    let mut duplicate_kind = canonical_recovery.clone();
    duplicate_kind["output"]["recovery_kind"] = json!("reobserve");
    assert!(test_support::validate_schema_instance(&duplicate_kind, &schema).is_err());

    let mut legacy = canonical_recovery.clone();
    legacy["output"]["recovery_tool"] = json!("computer_list_windows");
    assert!(test_support::validate_schema_instance(&legacy, &schema).is_err());

    let mut duplicate_recovery_shape = canonical_recovery;
    duplicate_recovery_shape["output"]["reconcile_with"] = json!("observe_computer");
    assert!(test_support::validate_schema_instance(&duplicate_recovery_shape, &schema).is_err());
}

#[test]
fn skill_load_declares_exact_loading_and_ambiguity_output_contract() {
    let specs = registered_tool_specs();
    let fields = output_schema_field_names(spec_named(&specs, "load_skill"));
    for field in [
        "catalog_revision",
        "descriptor",
        "skill_id",
        "skill_path",
        "project_path",
        "name",
        "text",
        "definition_revision",
        "package_revision",
        "candidate_count",
        "candidates",
        "candidates_truncated",
        "discovery_truncated",
        "error_kind",
    ] {
        assert!(fields.contains(field), "load_skill missing {field}");
    }
    assert!(!fields.contains("path"));
    let skill_specs = crate::registry::skill_runtime_tool_specs();
    let read_fields = output_schema_field_names(spec_named(&skill_specs, "read_skill_file"));
    assert!(read_fields.contains("skill_path"));
    assert!(read_fields.contains("project_path"));
    assert!(!read_fields.contains("path"));
    assert_ne!(fields, default_output_schema_field_names());
}

#[test]
fn skill_recovery_output_schema_accepts_canonical_shapes_and_declares_legacy_rejection() {
    let schema = output_schema_for_tool("install_skill");
    let actionable = json!({
        "success": false,
        "output": {
            "error_kind": "skill_store_outcome_unknown",
            "project": "agent:test:demo",
            "skill_key": "demo",
            "outcome_unknown": true,
            "state_changed": null,
            "suggested_call": {
                "follow_up_kind": "fallback_recovery",
                "tool": "list_skill_versions",
                "arguments": {
                    "project": "agent:test:demo",
                    "skill_key": "demo"
                }
            },
            "retry_same_idempotency_key": true
        },
        "error": "skill_store_outcome_unknown"
    });
    test_support::validate_schema_instance(&actionable, &schema).unwrap();

    let mut family_only = actionable.clone();
    family_only["output"]
        .as_object_mut()
        .unwrap()
        .remove("suggested_call");
    family_only["output"]["recovery_kind"] = json!("reconcile");
    family_only["output"]["reconcile_with"] = json!("list_skill_versions");
    test_support::validate_schema_instance(&family_only, &schema).unwrap();

    let mut legacy = actionable.clone();
    legacy["output"]["recovery_tool"] = json!("list_skill_versions");
    assert!(test_support::validate_schema_instance(&legacy, &schema).is_err());

    let mut duplicate_recovery_shape = actionable.clone();
    duplicate_recovery_shape["output"]["reconcile_with"] = json!("list_skill_versions");
    assert!(test_support::validate_schema_instance(&duplicate_recovery_shape, &schema).is_err());

    let recovery_constraints = schema["properties"]["output"]["allOf"]
        .as_array()
        .expect("Skill recovery constraints");
    assert!(recovery_constraints
        .iter()
        .any(|constraint| constraint["not"]["required"] == json!(["recovery_tool"])));
    assert!(recovery_constraints.iter().any(|constraint| {
        constraint["if"]["required"] == json!(["suggested_call"])
            && constraint["then"]["not"]["anyOf"]
                .as_array()
                .is_some_and(|forbidden| {
                    forbidden
                        .iter()
                        .any(|entry| entry["required"] == json!(["recovery_kind"]))
                })
    }));
    assert!(recovery_constraints.iter().any(|constraint| {
        constraint["if"]["required"] == json!(["reconcile_with"])
            && constraint["then"]["not"]["required"] == json!(["suggested_call"])
    }));

    let mut guessed_extra = actionable;
    guessed_extra["output"]["suggested_call"]["arguments"]["package_revision"] =
        json!("wc_skillpkg_deadbeef");
    assert!(test_support::validate_schema_instance(&guessed_extra, &schema).is_err());
}

fn default_output_schema_field_names() -> BTreeSet<&'static str> {
    BTreeSet::from(["session_hint", "permission", "recovery_kind"])
}

#[test]
fn model_visible_output_schemas_admit_bounded_passive_job_attention() {
    let attention = json!({
        "items": [{
            "job_id": "wc_job_schema",
            "tool": "cargo_test",
            "status": "completed",
            "state": "terminal",
            "outcome": "passed",
            "exit_code": 0,
            "command_ok": true,
            "validation": {
                "tool": "cargo_test",
                "kind": "test",
                "state": "completed",
                "passed": null,
                "source_state": {
                    "freshness": "unproven",
                    "observed_mutation_fence": "unknown"
                }
            },
            "details": {
                "follow_up_kind": "fallback_recovery",
                "tool": "observe_jobs",
                "arguments": {"items": [{"job_id": "wc_job_schema"}]}
            }
        }]
    });
    let specs = registered_tool_specs();
    for spec in &specs {
        let fields = output_schema_field_names(spec);
        assert_eq!(
            fields.contains("job_attention"),
            runtime_tool_supports_passive_job_attention(&spec.name),
            "{} passive-attention schema eligibility must match canonical runtime policy",
            spec.name
        );
    }

    let cargo_check = spec_named(&specs, "cargo_check");
    let field = cargo_check.output_schema["properties"]["output"]["properties"]
        .get("job_attention")
        .expect("cargo_check must declare passive job_attention");
    test_support::validate_schema_instance(&attention, field)
        .expect("cargo_check passive job_attention shape must validate");
    let pending = json!({
        "success": true,
        "output": {
            "execution_state": "pending",
            "continuation": {
                "follow_up_kind": "fallback_recovery",
                "tool": "observe_jobs",
                "arguments": {
                    "items": [{"job_id": "wc_job_pending", "after_observation_token": "wj3_AAAAAAAAAAAAAAAAAAAAAA.1.0.0"}],
                    "wait_secs": 5,
                    "wake_on": "terminal"
                }
            },
            "job_attention": attention
        },
        "error": null
    });
    test_support::validate_schema_instance(&pending, &cargo_check.output_schema)
        .expect("strict cargo_check output must admit the generic passive sidecar");
}

#[test]
fn passive_failure_diagnostics_schema_rejects_overflow_and_private_fields() {
    let schema = output_schema_for_tool("cargo_check");
    let field = &schema["properties"]["output"]["properties"]["job_attention"]["properties"]
        ["items"]["items"]["properties"]["validation"]["properties"]["diagnostics"];
    let safe = json!({"available": true, "diagnostic_count": 1,
        "diagnostics": [{"severity": "error", "code": "E0308", "file": "src/foo.rs", "line": 123, "column": 9, "message": "expected X, found Y"}],
        "returned_diagnostic_count": 1, "diagnostics_truncated": false,
        "failed_test_details": [], "failed_test_details_truncated": false});
    test_support::validate_schema_instance(&safe, field).unwrap();
    let mut overflow = safe.clone();
    overflow["diagnostics"] = json!(vec![safe["diagnostics"][0].clone(); 4]);
    assert!(test_support::validate_schema_instance(&overflow, field).is_err());
    for key in [
        "stdout",
        "stderr",
        "command",
        "argv",
        "cwd",
        "env",
        "observation_token",
        "provider_payload",
    ] {
        let mut leak = safe.clone();
        leak[key] = json!("private");
        assert!(
            test_support::validate_schema_instance(&leak, field).is_err(),
            "{key}"
        );
    }
}

#[test]
fn model_facing_output_schemas_do_not_publish_retired_recovery_tool() {
    for spec in registered_tool_specs() {
        let serialized = serde_json::to_string(&spec.output_schema).unwrap();
        assert!(
            !serialized.contains("\"recovery_tool\":"),
            "{} still declares a retired recovery_tool property",
            spec.name
        );
    }
}

#[test]
fn model_facing_output_schemas_do_not_publish_recorder_only_telemetry() {
    let specs = registered_tool_specs();
    for spec in &specs {
        let serialized = serde_json::to_string(&spec.output_schema).unwrap();
        for field in ["session_recorded", "session_event_id"] {
            assert!(
                !serialized.contains(&format!("\"{field}\"")),
                "{} still publishes recorder-only {field}",
                spec.name
            );
        }
    }

    for tool in ["read_files", "search_project_texts", "cargo_check"] {
        let fields = output_schema_field_names(spec_named(&specs, tool));
        assert!(
            !fields.contains("session_id"),
            "{tool} still publishes synthetic recorder session_id"
        );
    }

    let specialist_specs = exact_manifest_specialist_tool_specs();
    let patch_fields = output_schema_field_names(spec_named(&specialist_specs, "apply_patch"));
    assert!(
        !patch_fields.contains("session_id"),
        "apply_patch still publishes synthetic recorder session_id"
    );

    assert!(
        output_schema_field_names(spec_named(&specs, "update_session_context"))
            .contains("session_id"),
        "business Workflow Session tools must retain their business session_id"
    );
}

fn output_schema_field_names(spec: &ToolSpec) -> BTreeSet<&str> {
    let mut fields = BTreeSet::new();
    collect_envelope_output_fields(&spec.output_schema, &mut fields);
    assert!(
        !fields.is_empty(),
        "{} output schema properties or variants",
        spec.name
    );
    fields
}

fn collect_envelope_output_fields<'a>(schema: &'a Value, fields: &mut BTreeSet<&'a str>) {
    if let Some(output) = schema
        .get("properties")
        .and_then(Value::as_object)
        .and_then(|properties| properties.get("output"))
    {
        collect_output_variant_fields(output, fields);
    }
    for keyword in ["oneOf", "anyOf", "allOf"] {
        if let Some(variants) = schema.get(keyword).and_then(Value::as_array) {
            for variant in variants {
                collect_envelope_output_fields(variant, fields);
            }
        }
    }
}

fn collect_output_variant_fields<'a>(schema: &'a Value, fields: &mut BTreeSet<&'a str>) {
    if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
        fields.extend(properties.keys().map(String::as_str));
    }
    for keyword in ["oneOf", "anyOf", "allOf"] {
        if let Some(variants) = schema.get(keyword).and_then(Value::as_array) {
            for variant in variants {
                collect_output_variant_fields(variant, fields);
            }
        }
    }
    for keyword in ["then", "else"] {
        if let Some(branch) = schema.get(keyword) {
            collect_output_variant_fields(branch, fields);
        }
    }
}

fn output_schema_properties<'a>(
    specs: &'a [ToolSpec],
    name: &str,
) -> &'a serde_json::Map<String, Value> {
    let spec = spec_named(specs, name);
    spec.output_schema["properties"]["output"]["properties"]
        .as_object()
        .unwrap_or_else(|| panic!("{} output schema properties", spec.name))
}

fn output_schema_property<'a>(specs: &'a [ToolSpec], name: &str, field: &str) -> &'a Value {
    output_schema_properties(specs, name)
        .get(field)
        .unwrap_or_else(|| panic!("{name} missing output field {field}"))
}

fn output_schema_description_text(props: &serde_json::Map<String, Value>) -> String {
    props
        .values()
        .filter_map(|schema| schema["description"].as_str())
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

#[test]
fn validation_summary_schema_exposes_optional_recoverable_assertion_label_only() {
    let schema = output_schema_for_tool("read_validation_summary");
    let event = &schema["properties"]["output"]["properties"]["validation"]["properties"]["events"]
        ["items"];
    let properties = event["properties"].as_object().unwrap();
    let expected_purposes = webcodex_core::workflow_session_contract::EXECUTION_PURPOSE_VALUES
        .iter()
        .copied()
        .filter(|purpose| {
            webcodex_core::workflow_session_contract::is_validation_like_execution_purpose(purpose)
        })
        .map(Value::from)
        .collect::<Vec<_>>();
    assert_eq!(
        properties["purpose"]["enum"],
        Value::Array(expected_purposes),
        "validation summary purpose vocabulary must derive from canonical ExecutionPurpose classification"
    );
    assert!(properties.contains_key("tests_passed"));
    assert!(properties.contains_key("tests_failed"));
    let representative_test_event = json!({
        "tool_name": "cargo_test",
        "identity": "structured:demo",
        "purpose": "test",
        "validation_kind": "test",
        "success": true,
        "validation_passed": true,
        "failure_class": "none",
        "failure_kind": "unknown",
        "unresolved_failure": false,
        "cwd": ".",
        "shell": "configured",
        "execution_state": "completed",
        "tests_detected": true,
        "tests_run_count": 3,
        "tests_passed": 3,
        "tests_failed": 0,
        "zero_tests_run": false,
        "stdout_truncated": false,
        "stderr_truncated": false
    });
    test_support::validate_schema_instance(&representative_test_event, event).unwrap();
    let assertion = &properties["assertion_name"];
    assert_eq!(assertion["type"], "string");
    assert_eq!(assertion["minLength"], 1);
    assert_eq!(
        assertion["maxLength"],
        webcodex_core::workflow_session_contract::MAX_MODEL_VALIDATION_ASSERTION_NAME_CHARS
    );
    let required = event["required"].as_array().unwrap();
    assert!(!required.iter().any(|field| field == "assertion_name"));
    for hidden in [
        "expected_failure",
        "expected_failure_kind",
        "execution_success",
        "failure_category",
        "execution_source",
        "summary",
        "session_id",
    ] {
        assert!(
            !properties.contains_key(hidden),
            "validation event schema must not expose internal expectation field {hidden}"
        );
    }
}

#[test]
fn finish_coding_task_output_schema_describes_ledger_validation_summary() {
    let schema = output_schema_for_tool("finish_coding_task");
    let output_props = schema["properties"]["output"]["properties"]
        .as_object()
        .unwrap();
    assert!(
        output_props.contains_key("permissions"),
        "finish_coding_task output schema should include permissions"
    );
    assert!(
        output_props.contains_key("tool_failures"),
        "finish_coding_task output schema should include classified tool failures"
    );
    assert!(
        output_props.contains_key("summary_only"),
        "finish_coding_task output schema should include summary_only for compact output"
    );
    assert!(
        output_props.contains_key("review_evidence"),
        "finish_coding_task output schema should include review_evidence"
    );
    assert!(
        !output_props.contains_key("verdict"),
        "finish_coding_task output schema should omit legacy verdict"
    );
    assert!(
        !output_props.contains_key("finish_verdict"),
        "finish_coding_task output schema should omit finish_verdict alias"
    );
    for field in [
        "task_outcome",
        "evidence_history",
        "evidence_integrity",
        "informational_notes",
    ] {
        assert!(
            output_props.contains_key(field),
            "finish_coding_task output schema should include {field}"
        );
    }
    assert_outcome_model_schema_fields(output_props);
    assert!(
        output_props.contains_key("suggested_next_actions"),
        "finish_coding_task output schema should include top-level suggested_next_actions"
    );
    assert_permission_summary_schema_fields(&output_props["permissions"]);
    assert_job_lifecycle_summary_schema_fields(&output_props["jobs"]);
    assert_review_evidence_schema_fields(&output_props["review_evidence"]);
    let nested_show_changes = &output_props["changes"]["properties"]["read_workspace_changes"];
    let nested_recovery =
        &nested_show_changes["properties"]["diff_review_handoff"]["properties"]["next_call"];
    assert_eq!(
        nested_recovery["properties"]["tool"]["const"], "read_git_diff_hunks",
        "finish_coding_task must formally expose nested read_workspace_changes recovery"
    );
    assert_eq!(
        nested_recovery["properties"]["arguments"]["additionalProperties"],
        false
    );
    let description = schema["properties"]["output"]["properties"]["validation"]["description"]
        .as_str()
        .unwrap();
    let description = description.to_lowercase();
    for phrase in [
        "validation closeout evidence",
        "full closeout",
        "historical",
        "resolved",
        "unresolved",
        "stable identity",
        "summary_only",
        "final status/reason",
        "success/failure counts",
        "zero-test integrity flag",
    ] {
        assert!(
            description.contains(phrase),
            "validation output schema should mention {phrase}: {description}"
        );
    }
    for forbidden in [
        "backward-compatible",
        "first_diagnostic",
        "first_failed_test",
        "failed_tests,",
    ] {
        assert!(
            !description.contains(forbidden),
            "validation output schema must not mention removed compatibility phrase {forbidden}: {description}"
        );
    }
    let review_description = output_props["review_evidence"]["description"]
        .as_str()
        .unwrap()
        .to_lowercase();
    for phrase in [
        "full-closeout",
        "ledger-derived",
        "non-cargo review evidence",
        "omitted from summary_only",
        "internally in canonical task_outcome",
        "does not include file contents",
    ] {
        assert!(
            review_description.contains(phrase),
            "finish review_evidence schema should mention {phrase}: {review_description}"
        );
    }
    let suggested_description = output_props["suggested_next_actions"]["description"]
        .as_str()
        .unwrap()
        .to_lowercase();
    for phrase in [
        "top-level",
        "final closeout actions",
        "summary_only",
        "task outcome",
        "evidence integrity",
    ] {
        assert!(
            suggested_description.contains(phrase),
            "finish suggested_next_actions schema should mention {phrase}: {suggested_description}"
        );
    }
}

#[test]
fn session_handoff_summary_schema_exposes_ledger_validation_summary() {
    let specs = registered_tool_specs();
    let spec = spec_named(&specs, "read_session_handoff");
    let input_props = spec.input_schema["properties"].as_object().unwrap();
    assert!(
        input_props.contains_key("include_validation"),
        "read_session_handoff input schema should include include_validation"
    );
    assert!(
        input_props.contains_key("diagnostic"),
        "read_session_handoff input schema should include diagnostic"
    );

    let schema = output_schema_for_tool("read_session_handoff");
    let output_props = schema["properties"]["output"]["properties"]
        .as_object()
        .unwrap();
    assert!(
        output_props.contains_key("validation"),
        "read_session_handoff output schema should include validation"
    );
    assert!(
        output_props.contains_key("review_evidence"),
        "read_session_handoff output schema should include review_evidence"
    );
    assert!(
        output_props.contains_key("permissions"),
        "read_session_handoff output schema should include permissions"
    );
    assert!(
        output_props.contains_key("tool_failures"),
        "read_session_handoff output schema should include classified tool failures"
    );
    assert!(
        output_props.contains_key("expected_failed_tool_calls"),
        "read_session_handoff output schema should include expected failed tool calls"
    );
    assert!(
        output_props.contains_key("unexpected_failed_tool_calls"),
        "read_session_handoff output schema should include unexpected failed tool calls"
    );
    assert!(
        output_props.contains_key("expectation_mismatches"),
        "read_session_handoff output schema should include expectation mismatches"
    );
    for field in [
        "task_outcome",
        "evidence_history",
        "evidence_integrity",
        "informational_notes",
    ] {
        assert!(
            output_props.contains_key(field),
            "read_session_handoff output schema should include {field}"
        );
    }
    assert_outcome_model_schema_fields(output_props);
    assert_permission_summary_schema_fields(&output_props["permissions"]);
    assert_job_lifecycle_summary_schema_fields(&output_props["jobs"]);
    assert_review_evidence_schema_fields(&output_props["review_evidence"]);
    let description = output_props["validation"]["description"]
        .as_str()
        .unwrap()
        .to_lowercase();
    for phrase in [
        "ledger-derived",
        "validation-like tool-call summary",
        "status/reason",
        "does not include stdout/stderr",
        "structured diagnostics",
        "bounded validation metadata",
        "parser version 3",
        "canonical diagnostics",
        "failed_test_details",
        "no root-cause inference",
        "parser.available remains false when session ledger events lack those fields",
        "latest_status",
        "historical_failures",
    ] {
        assert!(
            description.contains(phrase),
            "handoff validation output schema should mention {phrase}: {description}"
        );
    }
    for forbidden in [
        "backward-compatible",
        "first_diagnostic",
        "first_failed_test",
        "failed_tests,",
    ] {
        assert!(
            !description.contains(forbidden),
            "handoff validation output schema must not mention removed compatibility phrase {forbidden}: {description}"
        );
    }
    let review_description = output_props["review_evidence"]["description"]
        .as_str()
        .unwrap()
        .to_lowercase();
    for phrase in [
        "ledger-derived",
        "non-cargo review evidence",
        "diagnostic",
        "read/search/diff/workspace/hygiene",
        "bounded tools",
        "does not include file contents",
        "does not change validation.status",
    ] {
        assert!(
            review_description.contains(phrase),
            "handoff review_evidence schema should mention {phrase}: {review_description}"
        );
    }
}

fn assert_permission_summary_schema_fields(schema: &Value) {
    let props = schema["properties"].as_object().unwrap();
    for field in [
        "manual_approved_count",
        "auto_approved_count",
        "total_approved_count",
    ] {
        assert!(props.contains_key(field), "permissions missing {field}");
    }
    assert!(
        !props.contains_key("approved_count"),
        "permission schema must not retain the approved_count compatibility alias"
    );
}

fn assert_job_lifecycle_summary_schema_fields(schema: &Value) {
    let props = schema["properties"].as_object().unwrap();
    for field in [
        "active_count",
        "running_count",
        "stop_requested_count",
        "terminal_pending_count",
        "blocking_active_count",
        "nonblocking_active_count",
        "warnings",
    ] {
        assert!(props.contains_key(field), "jobs summary missing {field}");
    }
}

fn assert_review_evidence_schema_fields(schema: &Value) {
    let props = schema["properties"].as_object().unwrap();
    for field in [
        "available",
        "total",
        "read_only_inspection_count",
        "search_count",
        "diff_review_count",
        "workspace_review_count",
        "hygiene_review_count",
        "tools",
    ] {
        assert!(props.contains_key(field), "review_evidence missing {field}");
    }
    assert_eq!(props["tools"]["type"], "array");
    assert_eq!(props["tools"]["items"]["type"], "string");
}

fn assert_outcome_model_schema_fields(output_props: &serde_json::Map<String, Value>) {
    assert_eq!(
        output_props["task_outcome"]["properties"]["status"]["enum"],
        json!(["pass", "warn", "fail"])
    );
    assert_eq!(
        output_props["evidence_history"]["properties"]["status"]["enum"],
        json!(["clean", "mixed_resolved", "mixed_unresolved", "failed"])
    );
    assert_eq!(
        output_props["evidence_integrity"]["properties"]["status"]["enum"],
        json!(["clean", "warning", "error"])
    );
    assert_eq!(output_props["informational_notes"]["type"], "array");
}

#[test]
fn agent_wait_model_schema_preserves_bounded_join_sources_without_private_bookkeeping() {
    let specs = registered_tool_specs();
    let wait_id = "wc_agent_wait_ERERERERERERERER".to_string();
    let source = serde_json::json!({
        "kind": "agent_task_terminal",
        "task_id": "wc_agent_task_IiIiIiIiIiIiIiIi".to_string(),
    });
    let matched = serde_json::json!({
        "task_id": "wc_agent_task_IiIiIiIiIiIiIiIi".to_string(),
        "task_attempt_id": "wc_agent_task_attempt_MzMzMzMzMzMzMzMz".to_string(),
        "terminal_task_state": "succeeded"
    });
    for tool in [
        "wait_for_agent_events",
        "read_agent_wait",
        "cancel_agent_wait",
    ] {
        let schema = &spec_named(&specs, tool).output_schema["properties"]["output"]["properties"]
            ["agent_wait"];
        let wait = serde_json::json!({
            "wait_id": wait_id,
            "goal_id": null,
            "state": "waiting",
            "mode": "all",
            "source_count": 2,
            "match_count": 1,
            "sources": [source, {"kind":"agent_task_terminal","task_id":"wc_agent_task_7u7u7u7u7u7u7u7u"}],
            "matches": [matched]
        });
        test_support::validate_schema_instance(&wait, schema).unwrap();
        for required in [
            "goal_id",
            "mode",
            "source_count",
            "match_count",
            "sources",
            "matches",
        ] {
            let mut missing = wait.clone();
            missing.as_object_mut().unwrap().remove(required);
            assert!(test_support::validate_schema_instance(&missing, schema).is_err());
        }
        let mut scoped = wait.clone();
        scoped["goal_id"] = serde_json::json!("wc_goal_GoGoGoGoGoGoGoGo");
        test_support::validate_schema_instance(&scoped, schema).unwrap();
        assert_eq!(
            schema["properties"]["goal_id"]["anyOf"][0]["pattern"],
            "^wc_goal_[A-Za-z0-9_-]{16}$"
        );
        let mut private_source = wait.clone();
        private_source["sources"][0]["ordinal"] = serde_json::json!(0);
        assert!(test_support::validate_schema_instance(&private_source, schema).is_err());
        let mut private_match = wait.clone();
        private_match["matches"][0]["sequence"] = serde_json::json!(1);
        assert!(test_support::validate_schema_instance(&private_match, schema).is_err());
    }
}

#[test]
fn run_process_shell_normalization_schema_is_success_only_and_payload_free() {
    let specs = registered_tool_specs();
    let spec = spec_named(&specs, "run_process");
    let normalized = json!({"success":true,"output":{
        "requested_surface":"run_process", "execution_source":"run_shell",
        "input_normalization":{"code":"run_process_bash_c_to_run_shell",
            "hint":"normalized run_process bash -c → run_shell"}
    },"error":null});
    test_support::validate_schema_instance(&normalized, &spec.output_schema).unwrap();
    let mut invalid = normalized;
    invalid["output"]["input_normalization"]["command"] = json!("private command");
    assert!(test_support::validate_schema_instance(&invalid, &spec.output_schema).is_err());
}

#[test]
fn run_skill_resource_success_requires_provenance_and_keeps_lifecycle_constraints() {
    let specs = registered_tool_specs();
    let schema = &spec_named(&specs, "run_skill_resource").output_schema;
    let complete = json!({
        "success": true,
        "output": {
            "skill_id": "wc_skill_ExExExExExExExExExExEA",
            "skill_path": "scripts/probe.py",
            "skill_sha256": "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
            "skill_trust": "operator_configured_guidance",
            "skill_definition_revision": "abababababababababababababababababababababababababababababababab",
            "skill_package_revision": null
        },
        "error": null
    });
    test_support::validate_schema_instance(&complete, schema).unwrap_or_else(|error| {
        panic!("complete configured execution provenance must validate: {error}")
    });

    for field in [
        "skill_id",
        "skill_path",
        "skill_sha256",
        "skill_trust",
        "skill_definition_revision",
        "skill_package_revision",
    ] {
        let mut missing = complete.clone();
        missing["output"].as_object_mut().unwrap().remove(field);
        assert!(
            test_support::validate_schema_instance(&missing, schema).is_err(),
            "successful run_skill_resource output must require {field}"
        );
    }

    let mut contradictory_lifecycle = complete;
    contradictory_lifecycle["output"]["execution_state"] = json!("not_started");
    contradictory_lifecycle["output"]["command_started"] = json!(true);
    contradictory_lifecycle["output"]["command_completed"] = json!(false);
    assert!(
        test_support::validate_schema_instance(&contradictory_lifecycle, schema).is_err(),
        "run_skill_resource must retain structured execution lifecycle constraints"
    );
}

#[test]
fn node_project_check_success_schema_preserves_unproven_counts_and_native_identity() {
    let specs = registered_tool_specs();
    let schema = &spec_named(&specs, "project_validate").output_schema;
    let rich = json!({
        "success": true, "error": null,
        "output": {
            "source_state":{"freshness":"unproven","observed_mutation_fence":"unknown"},
            "backend":"node", "action":"check", "adapter":"node:script:check",
            "validation_target_id":"target:0123456789abcdef01234567",
            "warnings_count":null, "errors_count":null,
            "diagnostics":{
                "available":false,
                "parser":"structured_validation_parser",
                "reason":"project script has no trusted structured diagnostics",
                "diagnostic_count":null,
                "diagnostics":[],
                "returned_diagnostic_count":0,
                "diagnostics_truncated":false,
                "invalid_diagnostics_omitted":0,
                "failed_test_details":[],
                "failed_test_details_truncated":false,
                "truncated":false
            }
        }
    });
    test_support::validate_schema_instance(&rich, schema).unwrap();
    let mut fake_count = rich.clone();
    fake_count["output"]["warnings_count"] = json!(0);
    assert!(test_support::validate_schema_instance(&fake_count, schema).is_err());
    let mut fake_tests = rich.clone();
    fake_tests["output"]["tests_run_count"] = json!(12);
    assert!(test_support::validate_schema_instance(&fake_tests, schema).is_err());
    let mut forged_parser = rich.clone();
    forged_parser["output"]["diagnostics"]["parser"] = json!("node_script_exit_status_v1");
    assert!(test_support::validate_schema_instance(&forged_parser, schema).is_err());

    let compact = json!({
        "success":true, "error":null,
        "output":{
            "source_state":{"freshness":"unproven","observed_mutation_fence":"uncrossed"},
            "adapter":"node:script:check",
            "validation_target_id":"target:0123456789abcdef01234567"
        }
    });
    test_support::validate_schema_instance(&compact, schema).unwrap();
    let mut invalid = compact;
    invalid["output"]["tests_run_count"] = json!(3);
    assert!(test_support::validate_schema_instance(&invalid, schema).is_err());
}

#[test]
fn node_project_check_unavailable_responses_keep_project_validate_schema_closed() {
    let specs = registered_tool_specs();
    let schema = &spec_named(&specs, "project_validate").output_schema;
    for failure_kind in [
        "validation_manifest_invalid",
        "validation_check_unavailable",
        "validation_scope_unsupported",
        "validation_action_unsupported",
        "dependency_policy_unsupported",
    ] {
        let output = json!({
            "success": false,
            "output": {
                "execution_source": "project_validate",
                "execution_state": "not_started",
                "command_started": false,
                "command_completed": false,
                "failure_kind": failure_kind,
                "detected_backend": "node"
            },
            "error": "Project validation unavailable"
        });
        test_support::validate_schema_instance(&output, schema)
            .unwrap_or_else(|e| panic!("{failure_kind}: {e}"));
    }
    let invalid = json!({
        "success": false,
        "output": {
            "execution_state": "not_started",
            "command_started": true,
            "command_completed": false,
            "failure_kind": "validation_manifest_invalid",
            "detected_backend": "node"
        },
        "error": "invalid lifecycle"
    });
    assert!(test_support::validate_schema_instance(&invalid, schema).is_err());
}

#[test]
fn project_validate_schema_admits_canonical_planning_and_replan_failures() {
    let specs = registered_tool_specs();
    let schema = &spec_named(&specs, "project_validate").output_schema;
    for failure_kind in [
        "unknown_project",
        "invalid_project_path",
        "validation_recipe_not_found",
        "validation_recipe_mismatch",
        "validation_recipe_ambiguous",
        "validation_manifest_invalid",
        "validation_adapter_unavailable",
        "validation_scope_invalid",
        "validation_scope_unsupported",
        "validation_scope_unavailable",
        "validation_action_unsupported",
        "dependency_policy_unsupported",
        "dependency_resolution_policy_unsupported",
        "test_filter_unsupported",
        "validation_check_unavailable",
    ] {
        let result = json!({
            "success": false,
            "output": {
                "execution_state": "not_started",
                "command_started": false,
                "command_completed": false,
                "failure_kind": failure_kind,
                "detected_backend": "python"
            },
            "error": "project validation planning unavailable"
        });
        test_support::validate_schema_instance(&result, schema).unwrap_or_else(|error| {
            panic!("project_validate schema must admit planning failure {failure_kind}: {error}")
        });
    }

    for failure_kind in [
        "validation_plan_stale",
        "validation_tool_unavailable",
        "validation_unavailable",
    ] {
        let result = json!({
            "success": false,
            "output": {
                "project": "agent:special:demo",
                "command_summary": "python -I -B -m ruff check",
                "cwd": ".",
                "execution_state": "not_started",
                "exit_code": null,
                "duration_ms": null,
                "stdout_tail": "",
                "stderr_tail": "",
                "stdout_lines": 0,
                "stderr_lines": 0,
                "stdout_truncated": false,
                "stderr_truncated": false,
                "promoted_to_job": false,
                "terminal": true,
                "command_started": false,
                "command_completed": false,
                "passed": false,
                "effective_timeout_secs": 60,
                "sync_wait_secs": 5,
                "failure_kind": failure_kind
            },
            "error": "project validation did not start"
        });
        test_support::validate_schema_instance(&result, schema).unwrap_or_else(|error| {
            panic!("project_validate schema must admit fenced failure {failure_kind}: {error}")
        });
    }
}

#[test]
fn browser_observation_schema_accepts_canonical_runner_output_and_rejects_private_ids() {
    let observe = crate::output_schema_for_tool("observe_browser");
    let act = crate::output_schema_for_tool("control_browser");
    let observe_ok = |output: Value| {
        test_support::validate_schema_instance(
            &json!({"success": true, "output": output, "error": null}),
            &observe,
        )
    };
    let act_ok = |output: Value| {
        test_support::validate_schema_instance(
            &json!({"success": true, "output": output, "error": null}),
            &act,
        )
    };

    let snapshot = json!({
        "execution_state": "completed",
        "state_changed": false,
        "browser_id": "browser_abcdefghijklmnop",
        "page_id": "page_abcdefghijklmnop",
        "snapshot_generation": 4,
        "snapshot_mode": "interactive",
        "auto_compacted": true,
        "max_nodes": 256,
        "max_depth": 32,
        "node_count": 3,
        "truncated": false,
        "nodes": [
            {
                "role": "combobox",
                "name": "Fruit",
                "description": "Choose one",
                "required": true,
                "disabled": false,
                "element_id": "element_abcdefghijklmnop",
                "actions": ["select_option"],
                "actionable": true
            },
            {
                "role": "option",
                "name": "Apple",
                "value": "a",
                "group_id": "group_1",
                "group_role": "combobox",
                "group_label": "Fruit",
                "selected": true,
                "disabled": false,
                "actionable": false
            },
            {
                "role": "checkbox",
                "name": "Agree",
                "checked": "true",
                "read_only": true,
                "disabled": false,
                "element_id": "element_bbcdefghijklmnop",
                "actions": ["click"],
                "actionable": true
            }
        ]
    });
    observe_ok(snapshot.clone()).expect("canonical compact snapshot");

    let diagnostics = json!({
        "execution_state": "completed",
        "state_changed": false,
        "cursor": 5,
        "since_cursor": 3,
        "delta_truncated": false,
        "new_console_errors": 1,
        "new_console_warnings": 0,
        "new_failed_requests": 0,
        "new_4xx": 1,
        "new_5xx": 0,
        "console_retained": 1,
        "console_count": 1,
        "console_truncated": false,
        "console": [{"level": "error", "text": "boom", "source": null, "timestamp": 1.0}],
        "network_retained": 1,
        "network_count": 1,
        "network_truncated": false,
        "network": [{
            "method": "GET",
            "url": "https://example.test/api",
            "resource_type": "Fetch",
            "status": 404,
            "failed_reason": null,
            "timestamp": 2.0
        }]
    });
    observe_ok(diagnostics).expect("canonical diagnostics delta");

    let console = json!({
        "execution_state": "completed",
        "state_changed": false,
        "cursor": 3,
        "retained_count": 1,
        "count": 1,
        "truncated": false,
        "entries": [{"level": "warning", "text": "warn", "source": null, "timestamp": 1.0}]
    });
    observe_ok(console).expect("canonical console observation");

    let effect = json!({
        "execution_state": "completed",
        "state_changed": true,
        "stability": {
            "stable": false,
            "waited_ms": 250,
            "reason": "dom_quiet_with_long_lived_network"
        }
    });
    act_ok(effect.clone()).expect("canonical effect stability");

    let mut leaked_target = snapshot.clone();
    leaked_target["target_id"] = json!("private-cdp-target");
    assert!(observe_ok(leaked_target).is_err());
    let mut leaked_backend = snapshot;
    leaked_backend["nodes"][1]["backend_node_id"] = json!(11);
    assert!(observe_ok(leaked_backend).is_err());
    let mut unknown_action = json!({
        "execution_state": "completed",
        "state_changed": false,
        "browser_id": "browser_abcdefghijklmnop",
        "page_id": "page_abcdefghijklmnop",
        "snapshot_generation": 1,
        "node_count": 1,
        "truncated": false,
        "nodes": [{
            "role": "button",
            "actions": ["spinbutton"],
            "actionable": true
        }]
    });
    assert!(observe_ok(unknown_action.clone()).is_err());
    unknown_action["nodes"][0]["actions"] = json!(["click"]);
    observe_ok(unknown_action).expect("known click action");
    let mut leaked_endpoint = effect;
    leaked_endpoint["debug_endpoint"] = json!("ws://127.0.0.1/devtools");
    assert!(act_ok(leaked_endpoint).is_err());
}

#[test]
fn observe_browser_surface_geometry_is_not_capped_by_screenshot_dimensions() {
    let observe = crate::output_schema_for_tool("observe_browser");
    let admit = |output: Value| {
        test_support::validate_schema_instance(
            &json!({"success": true, "output": output, "error": null}),
            &observe,
        )
    };
    let screenshot = |width: u64, height: u64| {
        json!({
            "execution_state": "completed",
            "state_changed": false,
            "browser_id": "browser_abcdefghijklmnop",
            "page_id": "page_abcdefghijklmnop",
            "content_base64": "iVBORw0KGgo=",
            "mime_type": "image/png",
            "width": width,
            "height": height,
            "file_bytes": 8,
            "sha256": "a".repeat(64)
        })
    };

    admit(screenshot(4096, 1440)).expect("screenshot at the encoded-image bound must stay valid");
    let oversized_screenshot = admit(screenshot(4097, 1440));
    assert!(
        oversized_screenshot.as_ref().is_err_and(|error| {
            error.contains("$.output.width") && error.contains("above maximum")
        }),
        "screenshot width 4097 must stay outside the encoded-image contract, got {oversized_screenshot:?}"
    );
    let zero_screenshot = admit(screenshot(0, 1440));
    assert!(
        zero_screenshot
            .as_ref()
            .is_err_and(|error| error.contains("$.output.width") && error.contains("below minimum")),
        "screenshot width 0 must stay outside the encoded-image contract, got {zero_screenshot:?}"
    );

    let surface = json!({
        "execution_state": "completed",
        "state_changed": false,
        "surface_id": "surface_abcdefghijklmnop",
        "application": "Browser",
        "title": "Wide window",
        "width": 5120,
        "height": 1440,
        "focused": null,
        "active": true
    });
    admit(surface.clone())
        .expect("observe_browser surface width is native window geometry and must accept 5120");
    let mut minimized_surface = surface.clone();
    minimized_surface["minimized"] = json!(true);
    minimized_surface["focused"] = json!(false);
    minimized_surface["active"] = json!(false);
    admit(minimized_surface.clone()).expect("minimized native window metadata is accepted");
    minimized_surface["minimized"] = json!("yes");
    assert!(admit(minimized_surface).is_err());
    let mut tall_surface = surface.clone();
    tall_surface["width"] = json!(1440);
    tall_surface["height"] = json!(4320);
    admit(tall_surface).expect("surface height above 4096 is window geometry, not a screenshot");
    let mut surface_floor = surface.clone();
    surface_floor["width"] = json!(0);
    let zero_surface = admit(surface_floor);
    assert!(
        zero_surface
            .as_ref()
            .is_err_and(|error| error.contains("$.output.width") && error.contains("below minimum")),
        "surface width 0 is not emitted and stays below the published floor, got {zero_surface:?}"
    );
    let mut leaked = surface.clone();
    leaked["process_id"] = json!(4242);
    assert!(
        admit(leaked).is_err(),
        "surface observation must stay closed"
    );

    // Mirrors adapt_native_image_output_schema_for_mcp: it renames content_base64
    // and does not rewrite allOf. The screenshot cap has to follow mime_type.
    let mut mcp_schema = observe;
    {
        let properties = mcp_schema
            .pointer_mut("/properties/output/properties")
            .and_then(Value::as_object_mut)
            .expect("observe_browser output properties");
        properties.remove("content_base64");
        properties.insert(
            "content_delivery".to_string(),
            json!({"type": "string", "const": "mcp_image"}),
        );
    }
    let admit_mcp = |output: Value| {
        test_support::validate_schema_instance(
            &json!({"success": true, "output": output, "error": null}),
            &mcp_schema,
        )
    };
    admit_mcp(surface).expect("MCP surface geometry must keep the uncapped window size");
    let mut mcp_screenshot = screenshot(4097, 1440);
    mcp_screenshot
        .as_object_mut()
        .expect("screenshot object")
        .remove("content_base64");
    mcp_screenshot["content_delivery"] = json!("mcp_image");
    let oversized_mcp = admit_mcp(mcp_screenshot);
    assert!(
        oversized_mcp.as_ref().is_err_and(|error| {
            error.contains("$.output.width") && error.contains("above maximum")
        }),
        "MCP screenshot width 4097 must stay capped after the image-field rename, got {oversized_mcp:?}"
    );
}

#[test]
fn browser_batch_schema_is_closed_bounded_and_reports_partial_certainty() {
    let schema = crate::input_schema_for_tool("control_browser");
    let request = json!({
        "action": "batch", "client_id": "mini",
        "browser_id": "browser_abcdefghijklmnop", "page_id": "page_abcdefghijklmnop",
        "operations": [
            {"action": "input_text", "element_id": "element_abcdefghijklmnop", "text": "Alice"},
            {"action": "select_option", "element_id": "element_abcdefghijklmnop", "option": "Bachelor"},
            {"action": "set_value", "element_id": "element_abcdefghijklmnop", "value": "2027-06"},
            {"action": "click", "element_id": "element_abcdefghijklmnop"},
            {"action": "upload_file", "element_id": "element_abcdefghijklmnop", "project": "agent:mini:resume", "path": "resume.pdf"}
        ]
    });
    test_support::validate_schema_instance(&request, &schema).unwrap();
    let call: crate::tool_call::BrowserActToolCall =
        serde_json::from_value(request.clone()).unwrap();
    assert_eq!(call.action_name(), "batch");
    for field in [
        "page_id",
        "browser_id",
        "selector",
        "xpath",
        "backend_node_id",
        "script",
        "method",
    ] {
        let mut invalid = request.clone();
        invalid["operations"][0][field] = json!("forbidden");
        assert!(
            test_support::validate_schema_instance(&invalid, &schema).is_err(),
            "{field}"
        );
        assert!(serde_json::from_value::<crate::tool_call::BrowserActToolCall>(invalid).is_err());
    }
    for operations in [
        vec![],
        vec![request["operations"][0].clone(); 33],
        vec![json!({"action": "navigate", "url": "https://example.test"})],
    ] {
        let mut invalid = request.clone();
        invalid["operations"] = json!(operations);
        assert!(test_support::validate_schema_instance(&invalid, &schema).is_err());
    }
    let output = crate::output_schema_for_tool("control_browser");
    for (state, stopped_state, remaining) in [
        ("completed", "not_started", 2),
        ("outcome_unknown", "outcome_unknown", 1),
        ("completed", "completed", 2),
    ] {
        test_support::validate_schema_instance(
            &json!({"success": false, "error": "stopped", "output": {
                "execution_state": state, "state_changed": true, "requested_count": 3,
                "completed_count": 1, "stopped_at_index": 1, "remaining_count": remaining,
                "stopped_execution_state": stopped_state, "needs_snapshot": true
            }}),
            &output,
        )
        .unwrap();
    }
}

#[test]
fn browser_complex_control_schema_has_bounded_semantics_and_no_raw_escape_hatch() {
    let schema = crate::input_schema_for_tool("control_browser");
    for operation in [
        json!({"action": "select_choice", "element_id": "element_abcdefghijklmnop", "choice_path": ["硕士"]}),
        json!({"action": "select_choice", "element_id": "element_abcdefghijklmnop", "choice_path": ["四川省", "成都市", "武侯区"]}),
        json!({"action": "set_date", "element_id": "element_abcdefghijklmnop", "value": "2027-06"}),
        json!({"action": "set_date", "element_id": "element_abcdefghijklmnop", "value": "2027-06-30"}),
    ] {
        let mut single = operation.clone();
        single["client_id"] = json!("mini");
        single["browser_id"] = json!("browser_abcdefghijklmnop");
        single["page_id"] = json!("page_abcdefghijklmnop");
        test_support::validate_schema_instance(&single, &schema).unwrap();
        let parsed: crate::tool_call::BrowserActToolCall =
            serde_json::from_value(single.clone()).unwrap();
        assert_eq!(parsed.action_name(), operation["action"].as_str().unwrap());
        let batch = json!({"action": "batch", "client_id": "mini",
            "browser_id": "browser_abcdefghijklmnop", "page_id": "page_abcdefghijklmnop",
            "operations": [operation.clone()]});
        test_support::validate_schema_instance(&batch, &schema).unwrap();
        for field in ["selector", "script", "method", "backend_node_id"] {
            let mut invalid = single.clone();
            invalid[field] = json!("forbidden");
            assert!(test_support::validate_schema_instance(&invalid, &schema).is_err());
            assert!(
                serde_json::from_value::<crate::tool_call::BrowserActToolCall>(invalid).is_err()
            );
        }
    }
    for path in [
        json!([]),
        json!(vec!["a"; 5]),
        json!([""]),
        json!(["x".repeat(4097)]),
    ] {
        let invalid = json!({"action": "batch", "client_id": "mini",
            "browser_id": "browser_abcdefghijklmnop", "page_id": "page_abcdefghijklmnop",
            "operations": [{"action":"select_choice","element_id":"element_abcdefghijklmnop","choice_path":path}]});
        assert!(test_support::validate_schema_instance(&invalid, &schema).is_err());
    }
    for value in [
        "2027",
        "June 2027",
        "2027/06/30",
        "2027-6-30",
        "2027-06-30T00:00",
    ] {
        let invalid = json!({"action":"set_date","client_id":"mini",
            "browser_id":"browser_abcdefghijklmnop","page_id":"page_abcdefghijklmnop",
            "element_id":"element_abcdefghijklmnop","value":value});
        assert!(test_support::validate_schema_instance(&invalid, &schema).is_err());
    }
}

#[test]
fn structured_validation_definitions_receive_the_validation_output_family() {
    let mut count = 0;
    for definition in tool_definitions().filter(|definition| {
        definition
            .execution
            .is_some_and(|execution| execution.form == ToolExecutionForm::StructuredValidation)
    }) {
        count += 1;
        let schema = output_schema_for_tool(definition.name);
        let properties = schema["properties"]["output"]["properties"]
            .as_object()
            .unwrap_or_else(|| panic!("{} validation output properties", definition.name));
        for field in [
            "source_state",
            "execution_state",
            "failure_kind",
            "continuation",
        ] {
            assert!(
                properties.contains_key(field),
                "{} missing {field}",
                definition.name
            );
        }
    }
    assert!(count > 0);
}

#[test]
fn passive_success_schema_keeps_source_truth_and_distinguishes_rich_failures() {
    let schema = output_schema_for_tool("cargo_check");
    let field = &schema["properties"]["output"]["properties"]["job_attention"];
    let compact = json!({"items":[{
        "job_id":"wc_job_success", "tool":"cargo_test", "outcome":"passed",
        "validation":{"kind":"test", "tests_run_count":3, "zero_tests_run":false,
            "source_state":{"freshness":"unproven","observed_mutation_fence":"uncrossed"}}
    }]});
    test_support::validate_schema_instance(&compact, field).unwrap();
    for pointer in ["/items/0/outcome", "/items/0/validation/source_state"] {
        let mut missing = compact.clone();
        *missing.pointer_mut(pointer).unwrap() = Value::Null;
        assert!(
            test_support::validate_schema_instance(&missing, field).is_err(),
            "{pointer}"
        );
    }
    for (freshness, fence) in [("stale", "crossed"), ("unproven", "unknown")] {
        let mut misleading = compact.clone();
        misleading["items"][0]["validation"]["source_state"] =
            json!({"freshness":freshness,"observed_mutation_fence":fence});
        assert!(test_support::validate_schema_instance(&misleading, field).is_err());
    }
    for outcome in ["failed", "timed_out", "cancelled"] {
        let mut failure = compact.clone();
        failure["items"][0]["outcome"] = json!(outcome);
        assert!(test_support::validate_schema_instance(&failure, field).is_err());
    }
}

#[test]
fn structured_validation_sparse_assertion_never_weakens_rejection_or_uncertainty() {
    let schema = registry::output_schema_for_tool("cargo_test");
    for output in [
        serde_json::json!({"command_started":false,"command_completed":false,"failure_kind":"capability_unavailable"}),
        serde_json::json!({"execution_state":"outcome_unknown","command_started":true,"command_completed":false,"terminal":false,"failure_kind":"outcome_unknown"}),
    ] {
        let mut wire =
            serde_json::json!({"success":false,"error":"validation unavailable","output":output});
        test_support::validate_schema_instance(&wire, &schema).unwrap();
        wire["output"]["test_count_assertion"] = serde_json::json!({"minimum_tests":1});
        assert!(test_support::validate_schema_instance(&wire, &schema).is_err());
    }
}

fn retained_structured_execution_object(tool: &str) -> Value {
    let schema = output_schema_for_tool(tool);
    let node = match tool {
        "list_jobs" => {
            &schema["properties"]["output"]["properties"]["jobs"]["items"]["properties"]
                ["structured_execution"]
        }
        "observe_jobs" => {
            &schema["properties"]["output"]["anyOf"][0]["properties"]["items"]["items"]
                ["properties"]["output"]["anyOf"][0]["properties"]["structured_execution"]
        }
        "read_job_tail" => &schema["properties"]["output"]["properties"]["structured_execution"],
        other => panic!("no retained structured_execution projection for {other}"),
    };
    assert_eq!(
        node["anyOf"][1]["type"],
        json!("null"),
        "{tool} structured_execution must stay nullable"
    );
    let object = node["anyOf"][0].clone();
    assert_eq!(
        object["additionalProperties"],
        json!(false),
        "{tool} structured_execution must stay closed"
    );
    assert!(
        object["properties"]["execution_source"]["enum"]
            .as_array()
            .is_some_and(|values| values.iter().any(|value| value == "run_script")),
        "{tool} did not expose the shared structured_execution object"
    );
    object
}

fn list_jobs_result_with_structured_execution(metadata: Value) -> Value {
    json!({
        "success": true,
        "output": {
            "jobs": [{
                "job_id": "job_structured",
                "kind": "structured",
                "status": "running",
                "project": "agent:client:demo",
                "executor": "agent",
                "created_at": 1,
                "started_at": null,
                "ended_at": null,
                "exit_code": null,
                "activity": null,
                "structured_execution": metadata
            }],
            "count": 1,
            "matched_count": 1,
            "truncated": false
        },
        "error": null
    })
}

#[test]
fn job_metadata_schema_accepts_runtime_structured_execution_values() {
    let tools = ["list_jobs", "observe_jobs", "read_job_tail"];
    let schemas = tools.map(retained_structured_execution_object);
    assert_eq!(schemas[0], schemas[1]);
    assert_eq!(schemas[0], schemas[2]);
    let object = &schemas[0];
    let list_jobs = output_schema_for_tool("list_jobs");
    let language_enum = &object["properties"]["language"]["anyOf"][0];

    let accept = |metadata: Value| {
        for (tool, schema) in tools.into_iter().zip(schemas.iter()) {
            test_support::validate_schema_instance(&metadata, schema).unwrap_or_else(|error| {
                panic!("{tool} rejected retained metadata {metadata}: {error}")
            });
        }
        test_support::validate_schema_instance(
            &list_jobs_result_with_structured_execution(metadata.clone()),
            &list_jobs,
        )
        .unwrap_or_else(|error| panic!("list_jobs envelope rejected {metadata}: {error}"));
    };

    for (execution_source, language, script_bytes, stdin_present) in [
        ("run_process", Value::Null, Value::Null, false),
        ("run_process_interactive", Value::Null, Value::Null, false),
        ("run_detached_process", Value::Null, Value::Null, false),
        ("run_script", json!("sh"), json!(4), false),
        ("run_script", json!("bash"), json!(4), true),
        ("run_script", json!("powershell"), json!(4), false),
        ("run_script", json!("javascript"), json!(4), false),
        ("run_script", json!("typescript"), json!(4), false),
    ] {
        accept(json!({
            "execution_source": execution_source,
            "language": language,
            "script_bytes": script_bytes,
            "arg_count": 0,
            "stdin_present": stdin_present
        }));
    }

    let run_shell = json!({
        "execution_source": "run_shell",
        "language": null,
        "script_bytes": null,
        "arg_count": 0,
        "stdin_present": false
    });
    let run_shell_error = test_support::validate_schema_instance(&run_shell, object)
        .expect_err("run_shell is not retained structured metadata");
    assert!(
        run_shell_error.contains("execution_source")
            && run_shell_error.contains("outside the declared enum"),
        "{run_shell_error}"
    );
    assert!(test_support::validate_schema_instance(
        &list_jobs_result_with_structured_execution(run_shell),
        &list_jobs,
    )
    .is_err());

    let ruby = json!({
        "execution_source": "run_script",
        "language": "ruby",
        "script_bytes": 4,
        "arg_count": 0,
        "stdin_present": false
    });
    let ruby_error = test_support::validate_schema_instance(&json!("ruby"), language_enum)
        .expect_err("ruby is not a script language");
    assert!(
        ruby_error.contains("outside the declared enum"),
        "{ruby_error}"
    );
    assert!(test_support::validate_schema_instance(&ruby, object).is_err());
    assert!(test_support::validate_schema_instance(
        &list_jobs_result_with_structured_execution(ruby),
        &list_jobs,
    )
    .is_err());

    let project_build = json!({
        "execution_source": "project_build",
        "language": null,
        "script_bytes": null,
        "arg_count": 2,
        "stdin_present": false
    });
    let run_skill_resource = json!({
        "execution_source": "run_skill_resource",
        "language": null,
        "script_bytes": null,
        "arg_count": 1,
        "stdin_present": true
    });
    let python = json!({
        "execution_source": "run_script",
        "language": "python",
        "script_bytes": 24,
        "arg_count": 1,
        "stdin_present": false
    });
    let mut rejected = Vec::new();
    for (label, metadata) in [
        ("project_build", &project_build),
        ("run_skill_resource", &run_skill_resource),
        ("python", &python),
    ] {
        if let Err(error) = test_support::validate_schema_instance(metadata, object) {
            rejected.push(format!("{label}: {error}"));
        }
    }
    if let Err(error) = test_support::validate_schema_instance(&json!("python"), language_enum) {
        rejected.push(format!("python language enum: {error}"));
    }
    assert!(
        rejected.is_empty(),
        "retained job metadata schema rejected runtime values:\n{}",
        rejected.join("\n")
    );
    accept(project_build);
    accept(run_skill_resource);
    accept(python);
}

#[test]
fn detached_replay_execution_schema_accepts_retained_terminal_states() {
    let schema = output_schema_for_tool("run_detached_process");
    let execution = &schema["properties"]["output"]["properties"]["execution_state"];
    for valid in [
        "pending",
        "not_started",
        "outcome_unknown",
        "timed_out",
        "completed",
    ] {
        test_support::validate_schema_instance(&json!(valid), execution)
            .unwrap_or_else(|error| panic!("{valid} rejected: {error}"));
    }
    for invalid in ["running", "unknown"] {
        assert!(
            test_support::validate_schema_instance(&json!(invalid), execution).is_err(),
            "{invalid} must not expand the closed detached execution vocabulary"
        );
    }
}
