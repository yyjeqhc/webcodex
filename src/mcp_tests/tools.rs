use super::*;

#[test]
fn mcp_extension_route_lookup_preserves_membership_without_schema_materialization() {
    use webcodex_tool_contracts::registry::{
        stateless_operator_extension_tool_specs, take_tool_materialization_counts_for_test,
    };
    use webcodex_tool_contracts::{
        runtime_tool_operator_extension_family, tool_definition::tool_definitions,
    };
    let names = stateless_operator_extension_tool_specs()
        .into_iter()
        .map(|spec| spec.name)
        .collect::<std::collections::BTreeSet<_>>();
    for definition in tool_definitions() {
        assert_eq!(
            runtime_tool_operator_extension_family(definition.name).is_some(),
            names.contains(definition.name),
            "{}",
            definition.name
        );
    }
    take_tool_materialization_counts_for_test();
    for name in names
        .iter()
        .map(String::as_str)
        .chain(["read_files", "unknown-tool"])
    {
        let ordinary =
            crate::mcp::tools::adaptive_runtime_gateway_target_admitted_for_test(name, false);
        let modern =
            crate::mcp::tools::adaptive_runtime_gateway_target_admitted_for_test(name, true);
        if names.contains(name) {
            assert!(!ordinary);
            assert!(modern);
        }
        if name == "unknown-tool" {
            assert!(!ordinary);
            assert!(!modern);
        }
    }
    assert_eq!(take_tool_materialization_counts_for_test(), (0, 0));
}

#[tokio::test]
async fn mcp_route_recovery_rejects_unavailable_tools_without_gateway_retry() {
    let runtime = test_runtime_with_mcp_settings(true, false);
    for stateless in [false, true] {
        for name in [
            "job_write_input",
            "session_handoff_summary",
            "unknown_tool_name",
            "get_work_result_state",
        ] {
            let params = json!({"name": name, "arguments": {}});
            let params = if stateless {
                mcp_2026_params(params)
            } else {
                params
            };
            let outcome =
                handle_mcp_request(&runtime, rpc("tools/call", Some(json!(8100)), params), None)
                    .await;
            let McpOutcome::BadRequest(value) = outcome else {
                panic!("unavailable tool must be rejected before execution: {name}");
            };
            assert_eq!(value["error"]["code"], -32602);
            let message = value["error"]["message"].as_str().unwrap();
            assert!(message.contains("unavailable"), "{name}: {message}");
            assert!(message.contains("tools/list"), "{name}: {message}");
            assert!(!message.contains("call_runtime_tool"), "{name}: {message}");
        }
    }
}

#[tokio::test]
async fn cached_diagnostic_names_are_direct_only_in_both_protocols() {
    let runtime = test_runtime_with_mcp_settings(true, false);
    for stateless in [false, true] {
        for (name, canonical) in [
            ("runtime_status", "get_runtime_status"),
            ("tool_manifest", "read_tool_manifest"),
        ] {
            let call = |params| {
                let params = if stateless {
                    mcp_2026_params(params)
                } else {
                    params
                };
                handle_mcp_request(&runtime, rpc("tools/call", Some(json!(8100)), params), None)
            };
            let McpOutcome::Ok(value) = call(json!({
                "name": "read_tool_manifest", "arguments": {"tool_name": name}
            }))
            .await
            else {
                panic!("manifest lookup failed for {name}")
            };
            assert_eq!(
                value["result"]["structuredContent"]["output"]["name"],
                canonical
            );
            let McpOutcome::Ok(value) =
                call(adaptive_runtime_gateway_params(name, json!({}))).await
            else {
                panic!("expected gateway rejection for {name}")
            };
            assert_eq!(value["result"]["structuredContent"]["success"], false);
        }
    }
}

#[tokio::test]
async fn mcp_route_recovery_suggests_gateway_only_with_current_scope() {
    let runtime = test_runtime_with_mcp_settings(true, false);
    let mut restricted = crate::auth::AuthContext::new(crate::auth::AuthKind::OAuth2Token);
    restricted.scopes = vec!["runtime:read".to_string()];
    for stateless in [false, true] {
        for auth in [None, Some(&restricted)] {
            let params = json!({"name": "list_projects", "arguments": {}});
            let params = if stateless {
                mcp_2026_params(params)
            } else {
                params
            };
            let outcome =
                handle_mcp_request(&runtime, rpc("tools/call", Some(json!(8101)), params), auth)
                    .await;
            let McpOutcome::BadRequest(value) = outcome else {
                panic!("gateway-only tool must not execute directly");
            };
            assert_eq!(value["error"]["code"], -32602);
            let message = value["error"]["message"].as_str().unwrap();
            assert_eq!(
                message.contains("call_runtime_tool"),
                auth.is_none(),
                "{message}"
            );
            if auth.is_some() {
                assert!(message.contains("authorization"), "{message}");
            }
        }
    }
}

#[tokio::test]
async fn mcp_route_recovery_current_discovery_matches_callable_contracts() {
    let runtime = test_runtime_with_mcp_settings(true, false);
    let outcome = handle_mcp_request(
        &runtime,
        rpc("tools/list", Some(json!(8102)), mcp_2026_params(json!({}))),
        None,
    )
    .await;
    let McpOutcome::Ok(value) = outcome else {
        panic!("expected discovery");
    };
    let tools = value["result"]["tools"].as_array().unwrap();
    for retired in [
        "tool_manifest",
        "runtime_status",
        "apply_text_edits",
        "session_handoff_summary",
    ] {
        assert!(!tools.iter().any(|tool| tool["name"] == retired));
    }
    let bootstrap = tools
        .iter()
        .find(|tool| tool["name"] == "work_on_project")
        .unwrap();
    for retired in [
        "include_project_instructions",
        "include_workflow_guidance",
        "recording_session_id",
    ] {
        assert!(bootstrap["inputSchema"]["properties"]
            .get(retired)
            .is_none());
    }
    assert!(bootstrap["inputSchema"]["properties"].get("_wc").is_some());
    for (name, arguments) in [
        ("get_runtime_status", json!({"compact": true})),
        ("read_tool_manifest", json!({"tool_name": "read_files"})),
    ] {
        let descriptor = tools.iter().find(|tool| tool["name"] == name).unwrap();
        for key in arguments.as_object().unwrap().keys() {
            assert!(descriptor["inputSchema"]["properties"].get(key).is_some());
        }
        let outcome = handle_mcp_request(
            &runtime,
            rpc(
                "tools/call",
                Some(json!(8103)),
                mcp_2026_params(json!({"name": name, "arguments": arguments})),
            ),
            None,
        )
        .await;
        let McpOutcome::Ok(value) = outcome else {
            panic!("advertised callable failed: {name}");
        };
        assert_eq!(
            value["result"]["structuredContent"]["success"], true,
            "{name}: {value}"
        );
    }
}

async fn wait_for_mcp_agent_request(
    registry: &crate::runner_http::RunnerRegistry,
    client_id: &str,
    runner_instance_id: &str,
    label: &str,
) -> crate::runner_protocol::RunnerRequest {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if let Some(request) = registry
            .poll(RunnerPollRequest {
                client_id: client_id.to_string(),
                runner_instance_id: runner_instance_id.to_string(),
            })
            .await
            .unwrap()
        {
            return request;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{label} did not dispatch within 10 seconds"
        );
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn mcp_tools_list_uses_adaptive_inventory_in_both_schema_modes() {
    for compact in [false, true] {
        let runtime = with_workflow_tools(test_runtime_with_mcp_settings(compact, true));
        let outcome = handle_mcp_request(
            &runtime,
            rpc("tools/list", Some(Value::from(3)), json!({})),
            None,
        )
        .await;
        let McpOutcome::Ok(value) = outcome else {
            panic!("expected legacy tools/list success (compact={compact})");
        };
        let tools = value["result"]["tools"].as_array().unwrap();
        let names = tools
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert!(names.contains(&crate::model_surface::ADAPTIVE_RUNTIME_GATEWAY_TOOL_NAME));
        assert!(names.contains(&"run_script"));
        assert!(!names.contains(&"search_memory"));
        for direct in crate::model_surface::adaptive_runtime_direct_tool_specs() {
            if direct.name == crate::plugin_gateway::PLUGIN_TOOL_NAME {
                continue;
            }
            assert!(
                names.contains(&direct.name.as_str()),
                "missing {}",
                direct.name
            );
        }

        let stateless = handle_mcp_request(
            &runtime,
            rpc(
                "tools/list",
                Some(Value::from(3003)),
                mcp_2026_params(json!({})),
            ),
            None,
        )
        .await;
        let McpOutcome::Ok(stateless_value) = stateless else {
            panic!("expected stateless tools/list success (compact={compact})");
        };
        let stateless_tools = stateless_value["result"]["tools"].as_array().unwrap();
        let stateless_names = stateless_tools
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert!(stateless_names.contains(&crate::model_surface::ADAPTIVE_RUNTIME_GATEWAY_TOOL_NAME));
        assert!(!stateless_names.contains(&"list_skills"));
        assert!(!stateless_names.contains(&"read_skill_file"));
        assert!(!stateless_names.contains(&"search_memory"));
        assert!(!stateless_names.contains(&"read_tool_trace"));
        for tool in stateless_tools {
            let properties = tool["inputSchema"]["properties"].as_object().unwrap();
            assert!(properties.contains_key("_wc"), "{}", tool["name"]);
            for legacy in [
                "recording_session_id",
                "ack_session_message_ids",
                "ack_ref",
                "window_reply",
                "session_message_resolution",
                "context_request",
                "_control",
            ] {
                assert!(
                    !properties.contains_key(legacy),
                    "{} exposes {legacy}",
                    tool["name"]
                );
            }
            if compact {
                assert!(tool.get("outputSchema").is_none(), "{}", tool["name"]);
            } else {
                assert!(tool["outputSchema"].is_object(), "{}", tool["name"]);
            }
        }
    }
}

#[tokio::test]
async fn stateless_mcp_gateway_advertises_peer_ack_without_session_wrappers() {
    let mut auth = crate::auth::AuthContext::new(crate::auth::AuthKind::OAuth2Token);
    auth.scopes = vec![crate::auth::SCOPE_MCP_LOCAL.to_string()];

    let legacy =
        crate::mcp::tools::handle_list(Some(Value::from(3004)), Some(&auth), false, false, false)
            .await;
    let McpOutcome::Ok(legacy) = legacy else {
        panic!("expected legacy tools/list success");
    };
    let legacy_mcp_tool = legacy["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == crate::mcp_gateway::MCP_TOOL_NAME)
        .expect("legacy mcp_tool spec");
    assert!(!legacy_mcp_tool["inputSchema"]["properties"]
        .as_object()
        .unwrap()
        .contains_key(crate::tool_runtime::sessions::TOOL_CALL_ACK_SESSION_MESSAGE_IDS_FIELD));

    let stateless =
        crate::mcp::tools::handle_list(Some(Value::from(3005)), Some(&auth), true, false, false)
            .await;
    let McpOutcome::Ok(stateless) = stateless else {
        panic!("expected stateless tools/list success");
    };
    let stateless_mcp_tool = stateless["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == crate::mcp_gateway::MCP_TOOL_NAME)
        .expect("stateless mcp_tool spec");
    let properties = stateless_mcp_tool["inputSchema"]["properties"]
        .as_object()
        .unwrap();
    let envelope_properties = properties["_wc"]["properties"].as_object().unwrap();
    assert_eq!(
        envelope_properties
            .keys()
            .map(String::as_str)
            .collect::<std::collections::BTreeSet<_>>(),
        ["ack", "ack_ref", "record"].into_iter().collect()
    );
    for field in [
        "recording_session_id",
        "ack_session_message_ids",
        "ack_ref",
        "session_message_resolution",
        "window_reply",
        "context_request",
        "_control",
    ] {
        assert!(
            !properties.contains_key(field),
            "legacy root wrapper leaked: {field}"
        );
    }
}

#[test]
fn memory_tools_remain_canonical_extensions_without_top_level_advertising() {
    let specs = crate::tool_runtime::memory_runtime_tool_specs()
        .into_iter()
        .chain(crate::tool_runtime::memory_management_tool_specs())
        .collect::<Vec<_>>();
    assert_eq!(specs.len(), 6);
    let mut full_auth = crate::auth::shared_key_context("memory-tools-test");
    full_auth.scopes.push(crate::auth::SCOPE_ADMIN.to_string());
    for compact in [false, true] {
        for auth in [None, Some(&full_auth)] {
            let payload = mcp_tools_list_payload_with_features_for_auth(compact, false, true, auth);
            for spec in &specs {
                assert!(!payload["tools"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|tool| tool["name"] == spec.name));
                assert!(
                    crate::mcp::tools::adaptive_runtime_gateway_target_admitted_for_test(
                        &spec.name, true
                    )
                );
                assert!(
                    !crate::mcp::tools::adaptive_runtime_gateway_target_admitted_for_test(
                        &spec.name, false
                    )
                );
            }
        }
    }
    let search = specs
        .iter()
        .find(|spec| spec.name == "search_memory")
        .unwrap();
    assert!(search.output_schema["properties"]["output"]["properties"]["memories"].is_object());
    let set = specs.iter().find(|spec| spec.name == "set_memory").unwrap();
    for required in [
        "project:write",
        "memory:manage",
        "permission",
        "credentials",
        "execution authority",
    ] {
        assert!(set.description.contains(required), "{}", set.description);
    }
}

#[tokio::test]
async fn hidden_extensions_keep_exact_manifest_and_gateway_execution() {
    let tmp = tempfile::tempdir().unwrap();
    let db = std::sync::Arc::new(crate::Database::open(&tmp.path().join("memory.db")).unwrap());
    let runtime = test_runtime()
        .with_memory_database(db)
        .with_permission_evaluator(
            crate::tool_runtime::permissions::PermissionEvaluator::with_mode(
                crate::tool_runtime::permissions::AuthorityMode::TrustedAgent,
            ),
        );
    let mut auth = crate::auth::AuthContext::new(crate::auth::AuthKind::OAuth2Token);
    auth.username = Some("memory-owner".to_string());
    auth.user_id = Some("user-memory-owner".to_string());
    auth.token_kind = Some("oauth2".to_string());
    auth.scopes = [
        "runtime:read",
        "project:read",
        "project:write",
        "memory:read",
        "memory:manage",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    runtime
        .runner_registry
        .register_with_auth(
            crate::test_support::current_runner_registration(RunnerRegisterRequest {
                computer_session_availability: None,
                computer_control_epoch: None,
                client_id: "hidden-extension-runner".to_string(),
                runner_instance_id: "inst".to_string(),
                runner_protocol_generation: crate::runner_protocol::RUNNER_PROTOCOL_GENERATION_V2,
                display_name: None,
                owner: auth.username.clone(),
                hostname: None,
                host_context: None,
                capabilities: RunnerCapabilities::default(),
                policy: None,
                process_started_at: None,
                build: None,
                job_concurrency_limit: None,
                job_inventory: None,
                coding_agent_providers: None,
                coding_agent_inventory: None,
            }),
            Some(&crate::test_support::runner_access(&auth)),
        )
        .await
        .unwrap();
    crate::test_support::apply_project_inventory_snapshot(
        &runtime.runner_registry,
        "hidden-extension-runner",
        "inst",
        vec![RunnerProjectSummary {
            deferred_root_path: None,
            registration_incarnation: None,
            id: "demo".to_string(),
            name: None,
            path: tmp.path().display().to_string(),
            allow_patch: true,
            kind: None,
            registration_source: None,
            description: None,
            hooks: Vec::new(),
            disabled: false,
            revision: None,
            root_fingerprint: None,
            lineage: None,
            git_branch: None,
            git_head: None,
            git_dirty: None,
            updated_at: 1,
            shell_profile: None,
        }],
    )
    .await;
    let project = crate::tool_runtime::runner_project_runtime_id("hidden-extension-runner", "demo");
    for name in ["search_memory", "list_skills", "read_skill_file"] {
        let McpOutcome::Ok(value) = handle_mcp_request(
            &runtime,
            rpc(
                "tools/call",
                Some(json!(1)),
                mcp_2026_params(json!({
                    "name": "read_tool_manifest", "arguments": {"tool_name": name},
                })),
            ),
            Some(&auth),
        )
        .await
        else {
            panic!("manifest {name}");
        };
        let output = &value["result"]["structuredContent"]["output"];
        assert_eq!(output["route"]["primary"]["mode"], "gateway");
        assert_eq!(output["route"]["primary"]["tool"], "call_runtime_tool");
        assert_eq!(output["route"]["primary"]["target"], name);
        assert!(output["route"]["fallback"].is_null());
        let spec = crate::tool_runtime::stateless_operator_extension_tool_specs()
            .into_iter()
            .find(|spec| spec.name == name)
            .unwrap();
        assert_eq!(output["description"], spec.description);
        assert_eq!(output["input_schema"], spec.input_schema);
    }
    for (name, arguments, context) in [
        (
            "set_memory",
            json!({"project": project, "memory_key": "discovery", "summary": "Keep gateway reachability", "bootstrap": true}),
            false,
        ),
        ("search_memory", json!({"project": project}), true),
        (
            "read_memory",
            json!({"project": project, "memory_key": "discovery"}),
            false,
        ),
    ] {
        let mut params = adaptive_runtime_gateway_params(name, arguments);
        if context {
            params["arguments"]["_wc"] = json!({"context": ["memory.bootstrap"]});
        }
        let McpOutcome::Ok(value) = handle_mcp_request(
            &runtime,
            rpc("tools/call", Some(json!(2)), mcp_2026_params(params)),
            Some(&auth),
        )
        .await
        else {
            panic!("gateway {name}");
        };
        let result = &value["result"]["structuredContent"];
        assert_eq!(result["success"], true, "{name}: {result}");
        if name == "search_memory" {
            let material = &result["output"]["context_projection"]["materials"][0];
            assert_eq!(material["key"], "memory.bootstrap");
            assert_eq!(material["status"], "available");
            assert!(material["projection"]
                .to_string()
                .contains("Keep gateway reachability"));
        }
    }
    // Both compatibility paths reach the same Project authority boundary;
    // gateway admission never makes an unknown Project available.
    for (name, arguments) in [
        ("list_skills", json!({"project": "missing-project"})),
        (
            "read_skill_file",
            json!({"project": "missing-project", "skill_id": "wc_skill_AAAAAAAAAAAAAAAAAAAAAA", "path": "SKILL.md"}),
        ),
    ] {
        let mut results = Vec::new();
        for params in [
            json!({"name": name, "arguments": arguments}),
            adaptive_runtime_gateway_params(name, arguments),
        ] {
            let McpOutcome::Ok(value) = handle_mcp_request(
                &runtime,
                rpc("tools/call", Some(json!(3)), mcp_2026_params(params)),
                Some(&auth),
            )
            .await
            else {
                panic!("compatibility call {name}");
            };
            let result = value["result"]["structuredContent"].clone();
            assert_eq!(result["success"], false, "{name}: {result}");
            assert_eq!(
                result["output"]["error_kind"], "unknown_project",
                "{name}: {result}"
            );
            results.push(result);
        }
        assert_eq!(results[0], results[1]);
    }
}

#[test]
fn trace_reader_is_stateless_protocol_extension_admin_scoped_and_schema_static() {
    let render = |stateless_2026: bool, auth: Option<&crate::auth::AuthContext>| {
        mcp_tools_list_payload_with_features_for_auth(false, false, stateless_2026, auth)
    };
    let names = |payload: &Value| {
        payload["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|tool| tool["name"].as_str().map(str::to_string))
            .collect::<Vec<_>>()
    };
    let admin = crate::auth::AuthContext {
        role: Some("admin".to_string()),
        scopes: vec![crate::auth::SCOPE_ADMIN.to_string()],
        is_bootstrap: true,
        ..crate::auth::AuthContext::new(crate::auth::AuthKind::Bootstrap)
    };
    let ordinary = crate::auth::AuthContext {
        scopes: vec![crate::auth::SCOPE_PROJECT_READ.to_string()],
        ..crate::auth::AuthContext::new(crate::auth::AuthKind::OAuth2Token)
    };

    assert!(!names(&render(true, None)).contains(&"read_tool_trace".to_string()));
    assert!(!names(&render(true, Some(&ordinary))).contains(&"read_tool_trace".to_string()));
    assert!(!names(&render(false, Some(&admin))).contains(&"read_tool_trace".to_string()));
    assert!(
        names(&render(true, Some(&admin))).contains(&"read_tool_trace".to_string()),
        "Stateless MCP 2026 plus admin authority must admit the trace extension"
    );

    let full = render(true, Some(&admin));
    let tool = full["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "read_tool_trace")
        .expect("admin Stateless MCP 2026 trace reader");
    // An omitted trace selects the bounded ActionAudit query; exact trace and
    // query remain mutually exclusive at the shared reader boundary.
    assert_eq!(tool["inputSchema"]["required"], json!([]));
    assert!(tool["inputSchema"]["properties"]["query"].is_object());
    assert!(tool["inputSchema"]["properties"]["trace_ref"].is_object());
    assert_eq!(tool["inputSchema"]["additionalProperties"], false);
    assert!(tool["inputSchema"]["properties"]["payload_index"].is_object());
    assert!(tool["outputSchema"]["properties"]["output"]["properties"]["payload"].is_object());
}

#[test]
fn skill_runtime_tools_are_stateless_protocol_extensions_and_schema_static() {
    let generic_names = registered_tool_specs()
        .into_iter()
        .map(|spec| spec.name)
        .collect::<Vec<_>>();
    assert!(generic_names.iter().any(|name| name == "load_skill"));
    assert!(generic_names
        .iter()
        .any(|name| name == "run_skill_resource"));
    assert!(!generic_names.iter().any(|name| name == "list_skills"));
    assert!(!generic_names.iter().any(|name| name == "read_skill_file"));

    let render_full = || {
        let mut payload = mcp_tools_list_payload_with_features_for_auth(false, false, true, None);
        add_stateless_workflow_recorder_metadata(&mut payload);
        payload
    };
    let before = render_full();
    let skill_names = before["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .filter(|name| {
            webcodex_tool_contracts::lookup_tool_definition(name)
                .is_some_and(|d| d.category == webcodex_tool_contracts::TOOL_CATEGORY_SKILL)
        })
        .collect::<Vec<_>>();
    assert_eq!(skill_names, vec!["load_skill"]);

    assert!(!before["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|tool| tool["name"] == "run_skill_resource"));
    // The trusted execution contract stays canonical behind exact discovery.
    let run_skill_resource = serde_json::to_value(
        registered_tool_specs()
            .into_iter()
            .find(|spec| spec.name == "run_skill_resource")
            .unwrap(),
    )
    .unwrap();
    assert!(run_skill_resource["inputSchema"]["properties"]
        .get("stdin")
        .is_none());
    assert!(run_skill_resource["inputSchema"]["properties"]
        .get("executable")
        .is_none());
    assert_eq!(
        run_skill_resource["inputSchema"]["properties"]["path"]["pattern"],
        "^scripts/.+$"
    );
    assert!(run_skill_resource["inputSchema"]["required"]
        .as_array()
        .unwrap()
        .iter()
        .any(|value| value == "expected_definition_revision"));
    assert_eq!(
        run_skill_resource["outputSchema"]["properties"]["output"]["properties"]["skill_trust"]
            ["enum"],
        json!([
            "operator_configured_guidance",
            "operator_installed_guidance"
        ])
    );

    let compatibility_specs = crate::tool_runtime::stateless_operator_extension_tool_specs();
    let skill_list = compatibility_specs
        .iter()
        .find(|spec| spec.name == "list_skills")
        .unwrap();
    assert_eq!(
        skill_list.input_schema["properties"]["limit"]["maximum"],
        64
    );
    assert_eq!(
        skill_list.output_schema["properties"]["output"]["properties"]["skills"]["type"],
        "array"
    );
    for name in ["list_skills", "read_skill_file"] {
        assert!(crate::mcp::tools::adaptive_runtime_gateway_target_admitted_for_test(name, true));
        assert!(!crate::mcp::tools::adaptive_runtime_gateway_target_admitted_for_test(name, false));
    }

    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join(".agents/skills/foo")).unwrap();
    std::fs::write(
        tmp.path().join(".agents/skills/foo/SKILL.md"),
        "---\nname: foo\ndescription: first\n---\nbody\n",
    )
    .unwrap();
    let one_package = render_full();
    std::fs::create_dir_all(tmp.path().join(".agents/skills/bar")).unwrap();
    std::fs::write(
        tmp.path().join(".agents/skills/bar/SKILL.md"),
        "---\nname: bar\ndescription: second\n---\nbody\n",
    )
    .unwrap();
    let two_packages = render_full();
    assert_eq!(before, one_package);
    assert_eq!(
        one_package, two_packages,
        "Skill package count must not alter MCP tool schemas"
    );

    let legacy_full = mcp_tools_list_payload_with_compact(false);
    assert!(legacy_full["tools"]
        .as_array()
        .unwrap()
        .iter()
        .all(|tool| !matches!(
            tool["name"].as_str(),
            Some("list_skills" | "read_skill_file")
        )));
}

#[test]
fn skill_management_tools_require_admin_and_remain_fixed_schema() {
    let render = |auth: Option<&crate::auth::AuthContext>| {
        mcp_tools_list_payload_with_features_for_auth(false, false, true, auth)
    };
    let shared = crate::auth::shared_key_context("skill-management-test");
    let shared_payload = render(Some(&shared));
    let shared_names = shared_payload["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .filter(|name| {
            webcodex_tool_contracts::lookup_tool_definition(name)
                .is_some_and(|d| d.category == webcodex_tool_contracts::TOOL_CATEGORY_SKILL)
        })
        .collect::<Vec<_>>();
    assert_eq!(shared_names, vec!["load_skill"]);

    let admin = crate::auth::AuthContext {
        role: Some("admin".to_string()),
        scopes: vec![crate::auth::SCOPE_ADMIN.to_string()],
        is_bootstrap: true,
        ..crate::auth::AuthContext::new(crate::auth::AuthKind::Bootstrap)
    };
    let first = render(Some(&admin));
    let names = first["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .filter(|name| {
            webcodex_tool_contracts::lookup_tool_definition(name)
                .is_some_and(|d| d.category == webcodex_tool_contracts::TOOL_CATEGORY_SKILL)
        })
        .collect::<Vec<_>>();
    assert_eq!(
        names,
        vec![
            "load_skill",
            "list_skill_versions",
            "install_skill",
            "activate_skill",
            "remove_skill_revision",
        ]
    );
    assert_eq!(
        crate::tool_runtime::skill_management_tool_specs()
            .into_iter()
            .map(|spec| spec.name)
            .collect::<Vec<_>>(),
        vec![
            "list_skill_versions",
            "install_skill",
            "activate_skill",
            "remove_skill_revision",
        ]
    );
    for name in ["install_skill", "activate_skill", "remove_skill_revision"] {
        let description = first["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == name)
            .and_then(|tool| tool["description"].as_str())
            .unwrap_or_else(|| panic!("missing {name} retention description"));
        for required in ["24 hours", "7 days", "list_skill_versions", "not proof"] {
            assert!(
                description.contains(required),
                "{name} must document replay retention: {description}"
            );
        }
    }
    assert_eq!(
        first,
        render(Some(&admin)),
        "management schemas are content-independent"
    );
}

#[test]
fn stateless_workflow_recorder_metadata_adds_protocol_projection() {
    let mut full = mcp_tools_list_payload_with_compact(false);
    add_stateless_workflow_recorder_metadata(&mut full);
    for tool in full["tools"].as_array().unwrap() {
        if tool["name"] != "work_on_project" {
            let serialized = serde_json::to_string(tool).unwrap();
            assert!(
                !serialized.contains("work_on_project"),
                "{} pollutes exact work_on_project discovery",
                tool["name"]
            );
        }
    }
    let read_files = full["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "read_files")
        .expect("Adaptive direct read_files schema");
    let read_files_output = serde_json::to_string(&read_files["outputSchema"]).unwrap();
    let read_files_input = read_files["inputSchema"]["properties"]
        .as_object()
        .expect("read_files input properties");
    let read_files_envelope = &read_files_input["_wc"];
    assert_eq!(read_files_envelope["additionalProperties"], false);
    assert!(
        read_files_envelope["properties"].get("reply").is_some(),
        "ordinary model-visible tools must advertise Window replies inside _wc"
    );
    assert!(
        read_files_output.contains("\"window_reply\""),
        "ordinary model-visible output must admit the post-result reply receipt"
    );
    let mut gateway_payload = json!({
        "tools": [{
            "name": "call_runtime_tool",
            "inputSchema": {"type": "object", "properties": {}},
            "outputSchema": {"type": "object", "properties": {"output": {"type": "object", "properties": {}}}}
        }]
    });
    add_stateless_workflow_recorder_metadata(&mut gateway_payload);
    assert!(
        gateway_payload["tools"][0]["inputSchema"]["properties"]["_wc"]["properties"]
            .get("reply")
            .is_some(),
        "adaptive wrapper must advertise Window reply metadata inside _wc"
    );
    assert!(!serde_json::to_string(&full)
        .unwrap()
        .contains("\"recovery_required\""));
    assert!(!serde_json::to_string(&full)
        .unwrap()
        .contains("\"session_context_continuation\""));
    assert!(read_files_output.contains("context_projection"));
    assert!(read_files_output.contains("post-tool context sidecar"));
    for tool in full["tools"].as_array().unwrap() {
        let input = &tool["inputSchema"]["properties"];
        assert!(input.get("ack_session_context_revision").is_none());
        let output = tool["outputSchema"].to_string();
        for retired in [
            "session_context_revision",
            "session_continuity",
            "session_recovery",
            "ignored_invocation_metadata",
        ] {
            assert!(
                !output.contains(retired),
                "{} exposes {retired}",
                tool["name"]
            );
        }
        if let Some(envelope) = input.get("_wc") {
            assert!(envelope["properties"].get("ack").is_some());
            assert!(envelope["properties"].get("ack_ref").is_some());
        }
    }
    assert!(!read_files_output.contains("session_continuity"));
    assert!(!read_files_output.contains("session_recovery"));
    assert!(full["tools"]
        .as_array()
        .unwrap()
        .iter()
        .all(|tool| tool["name"] != "list_tools"));
    assert_eq!(
        crate::model_surface::adaptive_runtime_tool_invocation_route("list_tools"),
        ("gateway", Some("call_runtime_tool"))
    );

    let generic = registered_tool_specs()
        .into_iter()
        .find(|tool| tool.name == "complete_session_message")
        .expect("generic complete_session_message spec");
    let generic_properties = generic.input_schema["properties"].as_object().unwrap();
    assert!(!generic_properties
        .contains_key(crate::tool_runtime::sessions::TOOL_CALL_RECORDING_SESSION_ID_FIELD));
    assert!(!generic_properties
        .contains_key(crate::tool_runtime::sessions::TOOL_CALL_ACK_SESSION_MESSAGE_IDS_FIELD));
    assert!(
        !generic_properties.contains_key(crate::tool_runtime::sessions::TOOL_CALL_ACK_REF_FIELD)
    );
    assert!(!generic_properties
        .contains_key(crate::tool_runtime::sessions::TOOL_CALL_SESSION_MESSAGE_RESOLUTION_FIELD));
    assert!(!generic_properties
        .contains_key(crate::tool_runtime::window_collaboration::TOOL_CALL_WINDOW_REPLY_FIELD));
    assert!(!generic_properties.contains_key("ack_session_context_revision"));
    assert!(!generic_properties
        .contains_key(crate::tool_runtime::context_projection::TOOL_CALL_CONTEXT_REQUEST_FIELD));
}

#[test]
fn stateless_invocation_metadata_stays_typed_and_business_arguments_stay_clean() {
    let mut arguments = json!({
        "project": "proj",
        "items": [{"path": "src/lib.rs"}],
        "_wc": {
            "record": "wc_sess_adapter",
            "ack": ["wc_msg_abcd-efgh_ijklmn"],
            "ack_ref": "wc_ack1_fixture",
            "resolve": {
                "message_id": "wc_msg_abcd-efgh_ijklmn",
                "resolution": "handled"
            },
            "reply": {
                "reply_to": "wc_msg_abcd-efgh_ijklmn",
                "message": "Tests are clean"
            },
            "context": ["webcodex.workflow"]
        }
    });
    let invocation = parse_mcp_invocation_envelope("read_files", &mut arguments, true).unwrap();
    let metadata = invocation.metadata;

    assert_eq!(
        invocation.recording_session_selector.as_deref(),
        Some("wc_sess_adapter")
    );
    assert_eq!(
        metadata.ack_session_message_ids,
        vec!["wc_msg_abcd-efgh_ijklmn"]
    );
    assert_eq!(metadata.ack_ref.as_deref(), Some("wc_ack1_fixture"));
    assert_eq!(metadata.context_request, vec!["webcodex.workflow"]);
    assert!(metadata.session_message_resolution.is_some());
    assert_eq!(
        metadata
            .window_reply
            .as_ref()
            .map(|reply| reply.message.as_str()),
        Some("Tests are clean")
    );
    assert!(arguments.get("_wc").is_none());
    for field in [
        crate::tool_runtime::sessions::TOOL_CALL_RECORDING_SESSION_ID_FIELD,
        crate::tool_runtime::sessions::TOOL_CALL_ACK_SESSION_MESSAGE_IDS_FIELD,
        crate::tool_runtime::sessions::TOOL_CALL_ACK_REF_FIELD,
        crate::tool_runtime::sessions::TOOL_CALL_SESSION_MESSAGE_RESOLUTION_FIELD,
        crate::tool_runtime::window_collaboration::TOOL_CALL_WINDOW_REPLY_FIELD,
        crate::tool_runtime::context_projection::TOOL_CALL_CONTEXT_REQUEST_FIELD,
        crate::tool_runtime::control_sidecar::CONTROL_FIELD,
    ] {
        assert!(
            arguments.get(field).is_none(),
            "legacy wrapper leaked into business args: {field}"
        );
    }
    crate::tool_runtime::ToolCall::from_tool_name("read_files", arguments)
        .expect("typed invocation metadata must stay outside concrete ToolCall parsing");
}

#[test]
fn read_project_artifact_stays_gateway_only_without_changing_generic_schema() {
    let payload = mcp_tools_list_payload_with_compact(false);
    assert!(payload["tools"]
        .as_array()
        .unwrap()
        .iter()
        .all(|tool| tool["name"] != "read_project_artifact_chunk"));
    assert_eq!(
        crate::model_surface::adaptive_runtime_tool_invocation_route("read_project_artifact_chunk"),
        ("gateway", Some("call_runtime_tool"))
    );

    let generic_tool = registered_tool_specs()
        .into_iter()
        .find(|tool| tool.name == "read_project_artifact_chunk")
        .expect("generic read_project_artifact_chunk");
    assert!(
        generic_tool.input_schema["properties"]
            .get("as_image")
            .is_none(),
        "MCP image presentation must not change the generic REST schema"
    );

    assert!(generic_tool.description.to_lowercase().contains("bounded"));
}

#[test]
fn mcp_tools_list_exposes_host_file_params_for_conversation_import() {
    for compact in [false, true] {
        let payload = mcp_tools_list_payload_with_compact(compact);
        let tool = payload["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == "import_host_files")
            .expect("MCP conversation import tool");

        assert_eq!(
            tool["_meta"]["openai/fileParams"],
            json!(["openaiFileIdRefs"])
        );
        let refs = &tool["inputSchema"]["properties"]["openaiFileIdRefs"];
        assert_eq!(refs["type"], "array");
        assert_eq!(refs["minItems"], 1);
        assert_eq!(refs["maxItems"], 10);
        assert_eq!(
            refs["items"]["required"],
            json!(["download_url", "file_id"])
        );
        for property in ["download_url", "file_id", "mime_type", "file_name"] {
            assert_eq!(refs["items"]["properties"][property]["type"], "string");
        }
        assert!(tool["description"]
            .as_str()
            .unwrap()
            .contains("External Code Mode binding depends on its Host"));
        assert!(tool["description"]
            .as_str()
            .unwrap()
            .contains("host file-reference mechanism"));
    }
}

#[test]
fn mcp_file_params_keep_raw_object_shape_and_reject_model_mask_strings() {
    // ChatGPT masks openai/fileParams to string[] for the model, then rewrites
    // those selections back to the raw provided-file object[] below before the
    // MCP request reaches WebCodex. WebCodex intentionally accepts only that
    // post-host-rewrite object form; it never interprets model-facing strings.
    let _string_error = crate::tool_runtime::ToolCall::from_tool_name(
        "import_host_files",
        json!({
            "project": "agent:test:demo",
            "openaiFileIdRefs": ["file-model-selection"]
        }),
    )
    .expect_err("model-facing string[] must not deserialize at the server");

    let call = crate::tool_runtime::ToolCall::from_tool_name(
        "import_host_files",
        json!({
            "project": "agent:test:demo",
            "openaiFileIdRefs": [{
                "download_url": "https://download.example/file",
                "file_id": "file_host_rewritten",
                "mime_type": "application/pdf",
                "file_name": "paper.pdf"
            }]
        }),
    )
    .expect("post-host-rewrite provided-file object[] must deserialize");
    let crate::tool_runtime::ToolCall::ImportConversationFilesToProject {
        openai_file_id_refs,
        host_file_import_provenance,
        ..
    } = call
    else {
        unreachable!()
    };
    assert_eq!(openai_file_id_refs.len(), 1);
    assert_eq!(
        openai_file_id_refs[0].file_id.as_deref(),
        Some("file_host_rewritten")
    );
    assert_eq!(
        host_file_import_provenance,
        HostFileImportTrust::Untrusted,
        "raw input cannot set provenance"
    );
}

#[test]
fn mcp_file_import_trust_distinguishes_exact_tier1_from_active_oauth_tier2() {
    const CALLBACK: &str = "https://chatgpt.example/connector/oauth/test";
    let mut config = (*test_config_oauth2(Some("secret"))).clone();
    let (_tmp, db) = test_db();
    let user = seed_user(&db, "alice");

    let make_client = |name: &str, redirect_uris: &str| crate::models::OAuthClientRecord {
        id: uuid::Uuid::new_v4().to_string(),
        client_id: crate::auth::generate_oauth_client_id(),
        dynamic_registration: None,
        client_secret_hash: crate::auth::hash_token("test-secret"),
        name: name.to_string(),
        owner_user_id: Some(user.id.clone()),
        owner_project_grant_id: None,
        owner_shared_key_hash: None,
        redirect_uris: redirect_uris.to_string(),
        allowed_scopes: "project:write".to_string(),
        created_at: chrono::Utc::now().timestamp(),
        revoked_at: None,
    };
    let auth_for = |client_id: &str| {
        let mut auth = crate::auth::AuthContext::new(crate::auth::AuthKind::OAuth2Token);
        auth.username = Some("alice".to_string());
        auth.token_kind = Some("oauth2".to_string());
        auth.scopes = vec![crate::auth::SCOPE_PROJECT_WRITE.to_string()];
        auth.allowed_client_id = Some(client_id.to_string());
        auth
    };

    let trusted = make_client("ChatGPT WebCodex", CALLBACK);
    db.insert_oauth_client(&trusted).unwrap();
    config.oauth2.trusted_mcp_file_client_ids = vec![trusted.client_id.clone()];
    let trusted_auth = auth_for(&trusted.client_id);
    assert_eq!(
        mcp_host_file_import_trust_from_state(&config, &db, Some(&trusted_auth)),
        HostFileImportTrust::TrustedMcpHostFile,
        "the exact configured active OAuth client ID is trusted"
    );

    let same_redirect = make_client("Different Client", CALLBACK);
    db.insert_oauth_client(&same_redirect).unwrap();
    assert_eq!(
        mcp_host_file_import_trust_from_state(
            &config,
            &db,
            Some(&auth_for(&same_redirect.client_id))
        ),
        HostFileImportTrust::AuthenticatedMcpOpenAiHostFile,
        "sharing a redirect URI must not grant Tier 1 authority"
    );
    assert_eq!(
        mcp_host_file_import_trust_from_state(&config, &db, Some(&trusted_auth)),
        HostFileImportTrust::TrustedMcpHostFile,
        "multiple active clients sharing the callback must not revoke explicit client-ID trust"
    );

    let same_name = make_client("ChatGPT WebCodex", "https://other.example/callback");
    db.insert_oauth_client(&same_name).unwrap();
    assert_eq!(
        mcp_host_file_import_trust_from_state(&config, &db, Some(&auth_for(&same_name.client_id))),
        HostFileImportTrust::AuthenticatedMcpOpenAiHostFile,
        "sharing the display name must not grant Tier 1 authority"
    );

    let unknown_client_id = crate::auth::generate_oauth_client_id();
    let mut unknown_config = config.clone();
    unknown_config.oauth2.trusted_mcp_file_client_ids = vec![unknown_client_id.clone()];
    assert_eq!(
        mcp_host_file_import_trust_from_state(
            &unknown_config,
            &db,
            Some(&auth_for(&unknown_client_id))
        ),
        HostFileImportTrust::Untrusted,
        "a configured ID without an active OAuth client record must fail closed"
    );

    let mut empty_config = config.clone();
    empty_config.oauth2.trusted_mcp_file_client_ids.clear();
    assert_eq!(
        mcp_host_file_import_trust_from_state(&empty_config, &db, Some(&trusted_auth)),
        HostFileImportTrust::AuthenticatedMcpOpenAiHostFile,
        "empty Tier 1 config still permits only authenticated OpenAI-host import"
    );

    db.revoke_oauth_client(&trusted.id, chrono::Utc::now().timestamp())
        .unwrap();
    assert_eq!(
        mcp_host_file_import_trust_from_state(&config, &db, Some(&trusted_auth)),
        HostFileImportTrust::Untrusted,
        "revoked configured client registrations must fail closed"
    );

    let replacement = make_client("ChatGPT WebCodex", CALLBACK);
    db.insert_oauth_client(&replacement).unwrap();
    assert_ne!(replacement.client_id, trusted.client_id);
    assert_eq!(
        mcp_host_file_import_trust_from_state(
            &config,
            &db,
            Some(&auth_for(&replacement.client_id))
        ),
        HostFileImportTrust::AuthenticatedMcpOpenAiHostFile,
        "recreated active client cannot inherit Tier 1 but keeps OpenAI-host-only Tier 2"
    );

    let api_auth = crate::auth::AuthContext::new(crate::auth::AuthKind::ApiToken);
    assert_eq!(
        mcp_host_file_import_trust_from_state(&config, &db, Some(&api_auth)),
        HostFileImportTrust::Untrusted
    );
}

#[test]
fn ordinary_artifact_result_keeps_existing_text_and_structured_base64_shape() {
    let value = mcp_runtime_tool_result(
        "read_project_artifact_chunk",
        false,
        ToolResult::ok(json!({
            "path": "sample.pdf",
            "mime_type": "application/pdf",
            "file_bytes": 100_000,
            "sha256": "a".repeat(64),
            "offset": 0,
            "bytes_returned": 32_768,
            "content_base64": "JVBERg==",
            "next_offset": 32_768,
            "truncated": true,
            "eof": false,
        })),
    );
    assert_eq!(value["content"].as_array().unwrap().len(), 1);
    assert_eq!(value["content"][0]["type"], "text");
    assert_eq!(
        value["structuredContent"]["output"]["content_base64"],
        "JVBERg=="
    );
    assert_eq!(
        value["structuredContent"]["output"]["truncated"], true,
        "ordinary artifact reads must retain chunk continuation metadata"
    );
}

#[tokio::test]
async fn project_artifact_image_call_returns_native_image_for_remote_agent_project() {
    // Exercise the unified facade through the real MCP dispatch and native-image
    // framing path while the canonical registry retains the legacy specialist behavior.
    let runtime = test_runtime();
    let client_id = "mcp-vision-agent";
    let runner_instance_id = "inst-mcp-vision";
    let project_name = "remote-images";
    runtime
        .runner_registry
        .register(crate::test_support::current_runner_registration(
            RunnerRegisterRequest {
                computer_session_availability: None,
                computer_control_epoch: None,
                client_id: client_id.to_string(),
                runner_instance_id: runner_instance_id.to_string(),
                runner_protocol_generation: crate::runner_protocol::RUNNER_PROTOCOL_GENERATION_V2,
                display_name: None,
                owner: None,
                hostname: None,
                host_context: None,
                capabilities: RunnerCapabilities {
                    file_read: true,
                    ..Default::default()
                },
                policy: None,
                process_started_at: None,
                build: None,
                job_concurrency_limit: None,
                job_inventory: None,
                coding_agent_providers: None,
                coding_agent_inventory: None,
            },
        ))
        .await
        .unwrap();
    crate::test_support::apply_project_inventory_snapshot(
        &runtime.runner_registry,
        client_id,
        runner_instance_id,
        vec![RunnerProjectSummary {
            deferred_root_path: None,
            registration_incarnation: None,
            id: project_name.to_string(),
            name: Some(project_name.to_string()),
            path: "/remote/session-atlas".to_string(),
            allow_patch: true,
            kind: Some("repo".to_string()),
            registration_source: None,
            description: None,
            hooks: Vec::new(),
            disabled: false,
            revision: None,
            root_fingerprint: None,
            lineage: None,
            git_branch: None,
            git_head: None,
            git_dirty: None,
            updated_at: 1,
            shell_profile: None,
        }],
    )
    .await;
    let project = crate::tool_runtime::runner_project_runtime_id(client_id, project_name);
    let mut auth = crate::auth::AuthContext::new(crate::auth::AuthKind::Bootstrap);
    auth.is_bootstrap = true;

    // Larger than the legacy 1 MiB image cap and the ordinary 256 KiB runner
    // stdout cap: this proves the widened native-image path carries a real large
    // image without silently tail-truncating its JSON/base64.
    let mut image_bytes = vec![0u8; 2 * 1024 * 1024];
    image_bytes[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
    let image_base64 = general_purpose::STANDARD.encode(&image_bytes);
    let sha256 = format!("{:x}", Sha256::digest(&image_bytes));
    let path = "docs/images/console-overview-dark.png";

    let call = tokio::spawn({
        let runtime = runtime.clone();
        let project = project.clone();
        let auth = auth.clone();
        async move {
            handle_mcp_request(
                &runtime,
                rpc(
                    "tools/call",
                    Some(json!(77)),
                    json!({
                        "name": "inspect_project_artifact",
                        "arguments": {
                            "project": project,
                            "path": path,
                            "action": "image"
                        }
                    }),
                ),
                Some(&auth),
            )
            .await
        }
    });

    let request = wait_for_mcp_agent_request(
        &runtime.runner_registry,
        client_id,
        runner_instance_id,
        "MCP image call",
    )
    .await;
    assert_eq!(request.kind, "file_read_project_artifact");
    assert_eq!(request.cwd.as_deref(), Some("/remote/session-atlas"));
    let payload: Value = serde_json::from_str(request.content.as_deref().unwrap()).unwrap();
    assert_eq!(payload["path"], path);
    assert_eq!(payload["offset"], 0);
    assert_eq!(
        payload["length"],
        crate::artifact_policy::MAX_MCP_IMAGE_BYTES
    );
    assert_eq!(
        payload["max_file_bytes"],
        crate::artifact_policy::MAX_MCP_IMAGE_BYTES
    );
    assert_eq!(payload["mcp_image"], true);

    let stdout = json!({
        "path": path,
        "mime_type": "image/png",
        "file_bytes": image_bytes.len(),
        "sha256": sha256,
        "offset": 0,
        "bytes_returned": image_bytes.len(),
        "content_base64": &image_base64,
        "next_offset": image_bytes.len(),
        "truncated": false,
        "eof": true,
    })
    .to_string();
    assert!(stdout.len() > 256 * 1024);
    runtime
        .runner_registry
        .complete(RunnerResultRequest {
            client_id: client_id.to_string(),
            runner_instance_id: runner_instance_id.to_string(),
            request_id: request.request_id,
            exit_code: Some(0),
            stdout: Some(stdout),
            stderr: Some(String::new()),
            stdout_truncated: false,
            stderr_truncated: false,
            duration_ms: Some(1),
            error: None,
        })
        .await
        .unwrap();

    let outcome = call.await.unwrap();
    let McpOutcome::Ok(value) = outcome else {
        panic!("expected MCP tool result, got {outcome:?}");
    };
    assert_eq!(value["result"]["isError"], false);
    let content = value["result"]["content"].as_array().unwrap();
    assert_eq!(content.len(), 2);
    assert_eq!(content[0]["type"], "text");
    assert!(content[0]["text"].as_str().unwrap().len() < 256);
    assert_eq!(content[1]["type"], "image");
    assert_eq!(content[1]["mimeType"], "image/png");
    assert_eq!(content[1]["data"], image_base64);
    let structured = &value["result"]["structuredContent"];
    assert_eq!(structured["success"], true);
    assert_eq!(structured["output"]["content_delivery"], "mcp_image");
    assert!(
        structured["output"].get("content_base64").is_none(),
        "structuredContent must not duplicate the image base64"
    );
}

#[test]
fn computer_observe_snapshot_frames_native_image_without_structured_base64() {
    let image_bytes = vec![0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, 0x4a, 0x46, 0x49, 0x46];
    let image_base64 = general_purpose::STANDARD.encode(&image_bytes);
    let result = ToolResult::ok(json!({
        "client_id": "msi",
        "surface": {
            "surface_id": "surface_test",
            "application": "Test App",
            "title": "Test Window",
            "width": 640,
            "height": 480,
            "focused": true,
            "active": true
        },
        "width": 640,
        "height": 480,
        "mime_type": "image/jpeg",
        "file_bytes": image_bytes.len(),
        "content_base64": image_base64
    }));

    let value = crate::mcp::mcp_runtime_tool_result("observe_computer", false, result);
    assert_eq!(value["isError"], false);
    let content = value["content"].as_array().expect("native content");
    assert_eq!(content.len(), 2);
    assert_eq!(content[1]["type"], "image");
    assert_eq!(content[1]["mimeType"], "image/jpeg");
    assert_eq!(content[1]["data"], image_base64);
    assert_eq!(
        value["structuredContent"]["output"]["content_delivery"],
        "mcp_image"
    );
    assert_eq!(value["structuredContent"]["output"]["client_id"], "msi");
    assert!(value["structuredContent"]["output"]
        .get("content_base64")
        .is_none());
}

#[test]
fn browser_observe_screenshot_uses_shared_native_image_framing_without_structured_base64() {
    let image_bytes = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 1, 2, 3, 4];
    let image_base64 = general_purpose::STANDARD.encode(&image_bytes);
    let result = ToolResult::ok(json!({
        "browser_id": "browser_abcdefghijklmnop",
        "page_id": "page_abcdefghijklmnop",
        "width": 1024,
        "height": 768,
        "mime_type": "image/png",
        "file_bytes": image_bytes.len(),
        "sha256": "a".repeat(64),
        "content_base64": image_base64
    }));

    let value = crate::mcp::mcp_runtime_tool_result("observe_browser", false, result);
    assert_eq!(value["isError"], false);
    let content = value["content"].as_array().expect("native content");
    assert_eq!(content.len(), 2);
    assert_eq!(content[1]["type"], "image");
    assert_eq!(content[1]["mimeType"], "image/png");
    assert_eq!(content[1]["data"], image_base64);
    assert_eq!(
        value["structuredContent"]["output"]["content_delivery"],
        "mcp_image"
    );
    assert_eq!(
        value["structuredContent"]["output"]["browser_id"],
        "browser_abcdefghijklmnop"
    );
    assert!(value["structuredContent"]["output"]
        .get("content_base64")
        .is_none());
}

#[test]
fn mcp_tools_list_explicit_full_projection_retains_output_schema() {
    // Pure renderer with explicit compact=false. Exposure-specific defaults
    // are covered through the request adapter rather than inferred here.
    let value = mcp_tools_list_payload_with_compact(false);
    let tools = value["tools"].as_array().expect("tools array");
    assert!(!tools.is_empty());
    for tool in tools {
        assert!(tool["name"].is_string());
        assert!(tool["description"].is_string());
        assert!(tool["inputSchema"].is_object());
        assert!(
            tool["outputSchema"].is_object(),
            "explicit full projection must keep outputSchema for {}",
            tool["name"]
        );
        assert!(tool["annotations"].is_object() || tool.get("annotations").is_some());
    }
}

#[test]
fn retired_start_coding_task_is_absent_from_mcp_discovery() {
    let payload = mcp_tools_list_payload_with_compact(false);
    assert!(payload["tools"]
        .as_array()
        .unwrap()
        .iter()
        .all(|tool| tool["name"] != "start_coding_task"));
}

#[test]
fn mcp_work_on_project_schema_exposes_managed_worktree_without_internal_operation() {
    let payload = mcp_tools_list_payload_with_compact(false);
    let tools = payload["tools"].as_array().expect("tools array");
    let work = tools
        .iter()
        .find(|tool| tool["name"] == "work_on_project")
        .expect("work_on_project MCP ToolSpec");
    let properties = work["inputSchema"]["properties"]
        .as_object()
        .expect("work_on_project input properties");
    assert_eq!(properties["mode"]["enum"], json!(["checkout", "worktree"]));
    assert_eq!(properties["mode"]["default"], "checkout");
    assert!(properties.contains_key("base_ref"));
    assert!(work["outputSchema"]["properties"]["output"]["properties"]["worktree"].is_object());
    assert!(tools
        .iter()
        .all(|tool| tool["name"] != "prepare_managed_worktree"));
}

#[test]
fn mcp_tools_list_compact_materializes_only_authorized_inputs() {
    use webcodex_tool_contracts::registry::take_tool_materialization_counts_for_test as counts;
    let admin = crate::auth::AuthContext {
        scopes: vec![crate::auth::SCOPE_ADMIN.to_string()],
        is_bootstrap: true,
        ..crate::auth::AuthContext::new(crate::auth::AuthKind::Bootstrap)
    };
    let reader = crate::auth::AuthContext {
        scopes: vec![crate::auth::SCOPE_PROJECT_READ.to_string()],
        ..crate::auth::AuthContext::new(crate::auth::AuthKind::OAuth2Token)
    };
    for auth in [None, Some(&reader), Some(&admin)] {
        for stateless in [false, true] {
            for apps in [false, true] {
                counts();
                let mut compact =
                    mcp_tools_list_payload_with_features_for_auth(true, apps, stateless, auth);
                let (inputs, outputs) = counts();
                let tools = compact["tools"].as_array().unwrap();
                let custom_count = tools
                    .iter()
                    .filter(|tool| {
                        matches!(
                            tool["name"].as_str(),
                            Some(
                                "work_result_thread_panel"
                                    | "search_mentions"
                                    | "read_workbench_state"
                                    | "update_workbench_settings"
                                    | "submit_workbench_work"
                            )
                        )
                    })
                    .count();
                assert_eq!(
                    outputs, 0,
                    "compact tools/list must never materialize discarded output schemas"
                );
                assert_eq!(
                    inputs,
                    tools.len() - custom_count,
                    "only returned canonical inputs are materialized once"
                );
                let mut full =
                    mcp_tools_list_payload_with_features_for_auth(false, apps, stateless, auth);
                for tool in full["tools"].as_array_mut().unwrap() {
                    tool.as_object_mut().unwrap().remove("outputSchema");
                    crate::mcp::discovery::compact_tool(tool);
                    if tool["name"] == "list_sessions" && apps && stateless {
                        // The App-only discovery overlay has an existing explicit
                        // compact description instead of the canonical full copy.
                        let expected = tools
                            .iter()
                            .find(|entry| entry["name"] == "list_sessions")
                            .unwrap();
                        tool["description"] = expected["description"].clone();
                    }
                }
                // App diagnostic fields are appended after the inner renderer;
                // normalize both as the final tools/list adapter does.
                for tool in compact["tools"].as_array_mut().unwrap() {
                    crate::mcp::discovery::compact_tool(tool);
                }
                assert_eq!(compact, full, "compact keeps order, scope, inputs, annotations and App metadata: apps={apps}, stateless={stateless}");
                counts();
            }
        }
    }
}

#[test]
fn mcp_tools_list_compact_omits_output_schema_and_preserves_annotations() {
    // Pure renderer with the explicit compact=true switch; the env-adapter
    // path for compact mode is covered end-to-end by
    // `mcp_tools_list_returns_same_names_as_runtime`.
    let value = mcp_tools_list_payload_with_compact(true);
    let tools = value["tools"].as_array().expect("tools array");
    assert!(!tools.is_empty());
    for tool in tools {
        assert!(tool["name"].is_string(), "{tool:?}");
        assert!(tool["description"].is_string(), "{tool:?}");
        assert!(tool["inputSchema"].is_object(), "{tool:?}");
        assert!(
            tool.get("outputSchema").is_none(),
            "compact mode must omit outputSchema for {}",
            tool["name"]
        );
        // Description compaction must preserve effect/approval annotations.
        assert!(
            tool.get("annotations").is_some(),
            "compact mode keeps annotations for {}",
            tool["name"]
        );
    }
}

fn strip_description_text(value: &mut Value) {
    match value {
        Value::Object(object) => {
            if object.get("description").is_some_and(Value::is_string) {
                object.remove("description");
            }
            // Normalize schema copy only, never descriptions inside literal
            // const/default/enum/examples or unrelated adapter metadata.
            for (keyword, child) in object {
                match keyword.as_str() {
                    "properties" | "patternProperties" | "$defs" | "definitions"
                    | "dependentSchemas" | "dependencies" => {
                        if let Some(children) = child.as_object_mut() {
                            for schema in children.values_mut() {
                                strip_description_text(schema);
                            }
                        }
                    }
                    "items"
                    | "prefixItems"
                    | "allOf"
                    | "anyOf"
                    | "oneOf"
                    | "additionalItems"
                    | "additionalProperties"
                    | "unevaluatedItems"
                    | "unevaluatedProperties"
                    | "propertyNames"
                    | "contains"
                    | "not"
                    | "if"
                    | "then"
                    | "else" => strip_description_text(child),
                    _ => {}
                }
            }
        }
        Value::Array(items) => {
            for child in items {
                strip_description_text(child);
            }
        }
        _ => {}
    }
}

fn description_chars(value: &Value) -> usize {
    match value {
        Value::Object(object) => object
            .iter()
            .map(|(key, child)| {
                if key == "description" && child.is_string() {
                    child.as_str().unwrap().chars().count()
                } else {
                    description_chars(child)
                }
            })
            .sum(),
        Value::Array(items) => items.iter().map(description_chars).sum(),
        _ => 0,
    }
}

#[test]
fn mcp_tools_list_inputs_equal_canonical_except_descriptions_and_host_file_overlay() {
    let mut auth = crate::auth::shared_key_context("canonical-mcp-test");
    auth.scopes.push(crate::auth::SCOPE_ADMIN.to_string());
    let specs = registered_tool_specs()
        .into_iter()
        .chain(crate::tool_runtime::stateless_operator_extension_tool_specs())
        .map(|spec| (spec.name.clone(), spec))
        .collect::<std::collections::HashMap<_, _>>();
    for compact in [false, true] {
        let payload =
            mcp_tools_list_payload_with_features_for_auth(compact, false, true, Some(&auth));
        for tool in payload["tools"].as_array().unwrap() {
            let name = tool["name"].as_str().unwrap();
            let canonical = &specs[name];
            let mut expected = canonical.input_schema.clone();
            // MCP owns Host-file requiredness and model-specific omission defaults;
            // neither overlay mutates the canonical schema.
            if name == "import_host_files" {
                expected["properties"]["openaiFileIdRefs"]["items"]["required"] =
                    json!(["download_url", "file_id"]);
            }
            let mut expected_description = if name == "work_on_project" {
                crate::mcp::discovery::bootstrap_description(false)
            } else {
                canonical.description.clone()
            };
            if name == "get_runtime_status" {
                assert_eq!(expected["properties"]["compact"]["default"], false);
                expected["properties"]["compact"]["default"] = json!(true);
                expected["properties"]["compact"]["description"] = json!("MCP defaults to sparse status. Set false for full diagnostics; summary_only=true still selects sparse.");
                expected_description.push_str(
                    " MCP defaults to sparse status; compact=false opts into full diagnostics.",
                );
            }
            if name == "list_projects" {
                assert_eq!(expected["properties"]["summary_only"]["default"], false);
                expected["properties"]["summary_only"]["default"] = json!(true);
                expected["properties"]["summary_only"]["description"] = json!("MCP defaults to a Project identity/path/state summary. Set false for revision, shell, policy and smoke capabilities.");
            }
            if name == "observe_jobs" {
                assert_eq!(expected["properties"]["wake_on"]["default"], "terminal");
                expected["properties"]["wake_on"]["default"] = json!("meaningful_change");
                expected["properties"]["wake_on"]["description"] = json!("MCP defaults to meaningful_change (ignores pure heartbeats). Set change for all updates; terminal/all_terminal for completion. Missing tokens return an immediate baseline.");
                assert_eq!(expected["properties"]["summary_only"]["default"], false);
                expected["properties"]["summary_only"]["default"] = json!(true);
                expected["properties"]["summary_only"]["description"] = json!("MCP defaults to compact proven-success validation logs. Set false to expand retained logs from the original cursor. Failures, unknown results and ordinary commands keep full evidence.");
                expected_description
                    .push_str(" MCP defaults: wake_on=meaningful_change, summary_only=true.");
            }
            let mut actual = tool["inputSchema"].clone();
            if compact {
                strip_description_text(&mut expected);
                strip_description_text(&mut actual);
            } else {
                assert_eq!(tool["description"], expected_description, "{name}");
                // Output schemas retain their existing MCP suggested-call
                // routing overlays; compact discovery must not remove them here.
                assert!(tool["outputSchema"].is_object(), "{name}");
            }
            assert_eq!(actual, expected, "{name} compact={compact}");
            assert_eq!(tool["annotations"], canonical.annotations, "{name}");
        }
    }
}

// The exact manifest must stay canonical even when the request adapter reads
// compact=true; the explicit flag below covers both projections.
#[tokio::test]
async fn mcp_compact_preserves_stateless_wrappers_app_metadata_and_exact_manifest() {
    let mut auth = crate::auth::shared_key_context("compact-overlays-test");
    auth.scopes.push(crate::auth::SCOPE_ADMIN.to_string());
    for stateless in [false, true] {
        for app_enabled in [false, true] {
            let mut payloads = Vec::new();
            for compact in [false, true] {
                let McpOutcome::Ok(value) = crate::mcp::tools::handle_list(
                    Some(json!(1)),
                    Some(&auth),
                    stateless,
                    compact,
                    app_enabled,
                )
                .await
                else {
                    panic!("tools/list");
                };
                let result = value["result"].clone();
                for tool in result["tools"].as_array().unwrap() {
                    if compact {
                        assert!(tool.get("outputSchema").is_none());
                        let properties = &tool["inputSchema"]["properties"];
                        if let Some(envelope) = properties.get("_wc") {
                            assert_eq!(envelope["type"], "object");
                            assert_eq!(envelope["additionalProperties"], false);
                            assert!(envelope["description"]
                                .as_str()
                                .unwrap()
                                .contains("Optional invocation sidecars"));
                            for property in envelope["properties"].as_object().unwrap().values() {
                                assert!(property.get("description").is_none());
                            }
                        }
                    }
                }
                payloads.push(result);
            }
            let full_tools = payloads[0]["tools"].as_array().unwrap();
            let compact_tools = payloads[1]["tools"].as_array().unwrap();
            assert_eq!(full_tools.len(), compact_tools.len());
            for (full, compact) in full_tools.iter().zip(compact_tools) {
                assert_compact_tool_diff(full, compact);
            }
            // Include the Stateless result envelope in the equality check.
            payloads[0].as_object_mut().unwrap().remove("tools");
            payloads[1].as_object_mut().unwrap().remove("tools");
            assert_eq!(
                payloads[0], payloads[1],
                "stateless={stateless} app={app_enabled}"
            );
        }
    }
    let runtime = test_runtime();
    let specs = registered_tool_specs();
    for name in [
        "run_process",
        "work_on_project",
        "run_skill_resource",
        "inspect_project_artifact",
        "read_git_diff_hunks",
        "import_host_files",
    ] {
        let McpOutcome::Ok(value) = handle_mcp_request(
            &runtime,
            rpc(
                "tools/call",
                Some(json!(2)),
                mcp_2026_params(json!({
                    "name": "read_tool_manifest", "arguments": {"tool_name": name},
                })),
            ),
            Some(&auth),
        )
        .await
        else {
            panic!("exact manifest: {name}");
        };
        let output = &value["result"]["structuredContent"]["output"];
        let canonical = specs.iter().find(|spec| spec.name == name).unwrap();
        let expected_description = if name == "work_on_project" {
            crate::mcp::discovery::bootstrap_description(true)
        } else {
            canonical.description.clone()
        };
        assert_eq!(output["description"], expected_description, "{name}");
        assert_eq!(output["input_schema"], canonical.input_schema, "{name}");
        assert!(
            output.get("output_schema").is_none(),
            "exact manifest is input-only: {name}"
        );
    }
}

fn assert_compact_tool_diff(full: &Value, compact: &Value) {
    let name = full["name"].as_str().unwrap();
    let mut expected = full.clone();
    let mut actual = compact.clone();
    if name == "mcp_tool" {
        assert!(
            full.get("outputSchema").is_none(),
            "gateway has no output schema"
        );
    } else {
        assert!(full["outputSchema"].is_object(), "{name}");
    }
    assert!(compact.get("outputSchema").is_none(), "{name}");
    expected.as_object_mut().unwrap().remove("outputSchema");
    // Independent, closed allowlist of actual removed annotations. A changed
    // regex, any other location, or any removed bound must fail equality.
    for (pointer, pattern) in [
        (
            "/properties/_wc/properties/record",
            "^(~s[1-9][0-9]{0,19}|wc_sess_([A-Za-z0-9_-]{16}|[0-9a-f]{32}))$",
        ),
        (
            "/properties/_wc/properties/ack/items",
            "^wc_msg_([A-Za-z0-9_-]{16}|[0-9a-f]{32})$",
        ),
        (
            "/properties/_wc/properties/resolve/properties/message_id",
            "^wc_msg_([A-Za-z0-9_-]{16}|[0-9a-f]{32})$",
        ),
    ] {
        if let Some(property) = expected["inputSchema"].pointer_mut(pointer) {
            assert_eq!(property["type"], "string", "{name} {pointer}");
            assert_eq!(property["pattern"], pattern, "{name} {pointer}");
            assert!(
                compact["inputSchema"]
                    .pointer(pointer)
                    .unwrap()
                    .get("pattern")
                    .is_none(),
                "opaque wrapper pattern survived: {name} {pointer}"
            );
            property.as_object_mut().unwrap().remove("pattern");
        }
    }
    if let (Some(full_envelope), Some(compact_envelope)) = (
        expected["inputSchema"].pointer("/properties/_wc").cloned(),
        actual["inputSchema"].pointer("/properties/_wc").cloned(),
    ) {
        assert_eq!(full_envelope["type"], "object", "{name}");
        assert_eq!(full_envelope["additionalProperties"], false, "{name}");
        if let Some(full_control) = full_envelope.pointer("/properties/control") {
            assert_eq!(full_control["type"], "object", "{name}");
            assert_eq!(full_control["additionalProperties"], false, "{name}");
            assert_eq!(
                full_control["properties"]["before"]["maxProperties"], 1,
                "{name}"
            );
            assert_eq!(
                compact_envelope["properties"]["control"],
                json!({"type": "object"}),
                "{name}"
            );
            expected["inputSchema"]["properties"]["_wc"]["properties"]["control"] =
                json!({"type": "object"});
        }
        if let Some(full_reply) = full_envelope.pointer("/properties/reply") {
            assert_eq!(full_reply["type"], "object", "{name}");
            assert_eq!(full_reply["additionalProperties"], false, "{name}");
            assert_eq!(
                full_reply["properties"]["reply_to"]["pattern"],
                "^wc_msg_([A-Za-z0-9_-]{16}|[0-9a-f]{32})$",
                "{name}"
            );
            assert_eq!(
                full_reply["properties"]["message"]["minLength"], 1,
                "{name}"
            );
            assert_eq!(
                full_reply["properties"]["message"]["maxLength"], 8_000,
                "{name}"
            );
            assert_eq!(
                full_reply["required"],
                json!(["reply_to", "message"]),
                "{name}"
            );
            assert_eq!(
                compact_envelope["properties"]["reply"],
                json!({"type": "object"}),
                "{name}"
            );
            expected["inputSchema"]["properties"]["_wc"]["properties"]["reply"] =
                json!({"type": "object"});
        }
    }
    for tool in [&mut expected, &mut actual] {
        tool.as_object_mut().unwrap().remove("description");
        strip_description_text(&mut tool["inputSchema"]);
    }
    // Includes annotations, App _meta/ui, Host-file overlays, requiredness,
    // additionalProperties, every non-wrapper pattern and every bound.
    assert_eq!(actual, expected, "unexpected compact difference: {name}");
}

#[tokio::test]
async fn mcp_compact_preserves_safety_patterns_and_wrapper_bounds() {
    let mut auth = crate::auth::shared_key_context("compact-bounds-test");
    auth.scopes.push(crate::auth::SCOPE_ADMIN.to_string());
    let McpOutcome::Ok(value) =
        crate::mcp::tools::handle_list(Some(json!(1)), Some(&auth), true, true, true).await
    else {
        panic!("tools/list");
    };
    let tools = value["result"]["tools"].as_array().unwrap();
    let registered = webcodex_tool_contracts::registered_tool_specs();
    let schema = |name: &str| -> &Value {
        if let Some(tool) = tools.iter().find(|tool| tool["name"] == name) {
            &tool["inputSchema"]
        } else {
            &registered
                .iter()
                .find(|spec| spec.name == name)
                .unwrap_or_else(|| panic!("missing canonical schema for {name}"))
                .input_schema
        }
    };
    for (name, field, pattern, min, max) in [
        (
            "inspect_project_artifact",
            "expected_sha256",
            "^[0-9a-f]{64}$",
            64,
            64,
        ),
        ("run_skill_resource", "path", "^scripts/.+$", 9, 512),
        (
            "read_git_review_summary",
            "base_commit",
            "^[0-9A-Fa-f]{40}$",
            40,
            40,
        ),
        (
            "read_git_review_summary",
            "head_commit",
            "^[0-9A-Fa-f]{40}$",
            40,
            40,
        ),
        (
            "read_git_diff_hunks",
            "base_commit",
            "^[0-9A-Fa-f]{40}$",
            40,
            40,
        ),
        (
            "read_git_diff_hunks",
            "head_commit",
            "^[0-9A-Fa-f]{40}$",
            40,
            40,
        ),
    ] {
        let property = &schema(name)["properties"][field];
        assert_eq!(property["pattern"], pattern, "{name}.{field}");
        assert_eq!(property["minLength"], min, "{name}.{field}");
        assert_eq!(property["maxLength"], max, "{name}.{field}");
    }
    assert_eq!(
        schema("run_skill_resource")["properties"]["expected_definition_revision"]["pattern"],
        "^[0-9a-f]{64}$"
    );
    // Business Session selectors retain the canonical-or-ref pattern in compact schemas.
    assert_eq!(
        schema("work_on_project")["properties"]["session_id"]["pattern"],
        "^(wc_sess_([A-Za-z0-9_-]{16}|[0-9a-f]{32})|~s[1-9][0-9]{0,18})$"
    );
    let properties = &schema("run_process")["properties"];
    let envelope = &properties["_wc"];
    assert_eq!(envelope["additionalProperties"], false);
    assert_eq!(
        envelope["properties"]["ack"]["maxItems"],
        crate::tool_runtime::sessions::MAX_TOOL_CALL_ACK_MESSAGE_IDS
    );
    assert_eq!(
        envelope["properties"]["resolve"]["properties"]["resolution"]["minLength"],
        1
    );
    assert_eq!(
        envelope["properties"]["resolve"]["properties"]["resolution"]["maxLength"],
        crate::tool_runtime::sessions::MAX_MESSAGE_RESOLUTION_CHARS
    );
    assert_eq!(
        envelope["properties"]["context"]["maxItems"],
        crate::tool_runtime::context_projection::MAX_CONTEXT_REQUEST_ITEMS
    );
    assert_eq!(envelope["properties"]["context"]["items"]["minLength"], 1);
    assert_eq!(
        envelope["properties"]["context"]["items"]["maxLength"],
        crate::tool_runtime::context_projection::MAX_CONTEXT_REQUEST_KEY_CHARS
    );
    assert_eq!(properties["timeout_secs"]["minimum"], 1);
    assert!(
        properties.get("sync_wait_secs").is_none(),
        "legacy sync_wait_secs must stay hidden from MCP discovery"
    );
}

#[test]
fn mcp_compact_opaque_patterns_require_exact_wrapper_location_and_format() {
    use crate::mcp::discovery::compact_tool;
    let session_pattern = "^(~s[1-9][0-9]{0,19}|wc_sess_([A-Za-z0-9_-]{16}|[0-9a-f]{32}))$";
    // Even at a known path, a future/different format must not silently vanish.
    for pattern in [
        "^wc_sess_[A-Za-z0-9_-]{16}$",
        "^[0-9a-f]{64}$",
        "^scripts/.+$",
    ] {
        let literal =
            json!({"type": "string", "pattern": session_pattern, "minLength": 24, "maxLength": 40});
        let mut tool = json!({"name": "fixture", "inputSchema": {
            "properties": {
                "_wc": {
                    "type": "object",
                    "properties": {
                        "record": {"type": "string", "pattern": pattern}
                    }
                },
                "session_id": literal,
                "nested": {"properties": {"_wc": {"properties": {"record": literal}}}}
            },
            "const": literal, "default": literal, "enum": [literal], "examples": [literal]
        }});
        let original = tool.clone();
        compact_tool(&mut tool);
        let expected = &original["inputSchema"]["properties"]["_wc"]["properties"]["record"];
        assert_eq!(
            tool["inputSchema"]["properties"]["_wc"]["properties"]["record"], *expected,
            "pattern={pattern}"
        );
        assert_eq!(tool["inputSchema"]["properties"]["session_id"], literal);
    }
    let mut tool = json!({"name": "fixture", "inputSchema": {"properties": {
        "_wc": {
            "type": "object",
            "properties": {
                "record": {"type": "string", "pattern": session_pattern, "minLength": 24, "maxLength": 40}
            }
        }
    }}});
    compact_tool(&mut tool);
    assert_eq!(
        tool["inputSchema"]["properties"]["_wc"]["properties"]["record"],
        json!({"type": "string", "minLength": 24, "maxLength": 40})
    );
    let once = tool.clone();
    compact_tool(&mut tool);
    assert_eq!(
        tool, once,
        "wrapper annotation projection must be idempotent"
    );
}

#[tokio::test]
async fn mcp_recording_session_ref_fails_closed_when_malformed() {
    let runtime = test_runtime();
    let outcome = handle_mcp_request(
        &runtime,
        rpc(
            "tools/call",
            Some(json!(1)),
            mcp_2026_params(json!({
                "name": "call_runtime_tool",
                "arguments": {
                    "tool": "list_projects",
                    "arguments": {},
                    "_wc": {"record": "~s01"}
                }
            })),
        ),
        None,
    )
    .await;
    let value = match outcome {
        McpOutcome::BadRequest(value) => value,
        other => panic!("expected malformed recorder ref BadRequest, got {other:?}"),
    };
    assert_eq!(value["error"]["code"], -32602);
    assert!(value["error"]["message"]
        .as_str()
        .is_some_and(|message| message.contains("unknown_session_ref")));
}

#[tokio::test]
async fn mcp_compact_stateless_wrapper_ids_still_reject_malformed_invocations() {
    for compact in [false, true] {
        let runtime = test_runtime_with_mcp_settings(compact, true);
        let session = runtime
            .sessions
            .start_session(None, Some("compact wrapper validation".to_string()));
        for malformed in ["not-an-id", "wc_msg_short", "wc_msg_0123456789abcde!"] {
            for field in ["record", "ack", "resolve"] {
                let mut envelope = json!({"record": session.session_id});
                envelope[field] = match field {
                    "record" => json!(malformed.replace("wc_msg_", "wc_sess_")),
                    "ack" => json!([malformed]),
                    _ => json!({"message_id": malformed, "resolution": "handled"}),
                };
                let outcome = handle_mcp_request(
                    &runtime,
                    rpc(
                        "tools/call",
                        Some(json!(1)),
                        mcp_2026_params(json!({
                            "name": "read_tool_manifest",
                            "arguments": {
                                "tool_name": "run_process",
                                "_wc": envelope
                            }
                        })),
                    ),
                    None,
                )
                .await;
                match (field, outcome) {
                    ("record", McpOutcome::Ok(value)) => {
                        assert_eq!(value["result"]["isError"], true);
                        assert_eq!(value["result"]["structuredContent"]["success"], false);
                        assert_eq!(
                            value["result"]["structuredContent"]["output"]["error_kind"],
                            "unknown_session_id"
                        );
                    }
                    ("record", McpOutcome::BadRequest(value)) => {
                        assert_eq!(value["error"]["code"], -32602);
                    }
                    (_, McpOutcome::BadRequest(value)) => {
                        assert_eq!(value["error"]["code"], -32602);
                    }
                    (_, other) => panic!("{field}={malformed}, compact={compact}: {other:?}"),
                }
            }
        }
        assert!(
            runtime
                .sessions
                .summary(&session.session_id, Some(20))
                .unwrap()
                .events
                .is_empty(),
            "rejected invocations must not reach the recorder ledger"
        );
        // A real server-generated recorder remains usable in either projection.
        let McpOutcome::Ok(value) = handle_mcp_request(
            &runtime,
            rpc(
                "tools/call",
                Some(json!(2)),
                mcp_2026_params(json!({"name": "read_tool_manifest", "arguments": {
                    "tool_name": "run_process", "_wc": {"record": session.session_id}
                }})),
            ),
            None,
        )
        .await
        else {
            panic!("valid recorder");
        };
        assert_eq!(value["result"]["structuredContent"]["success"], true);
    }
}

#[test]
fn mcp_compact_common_copy_respects_tool_and_argument_boundaries() {
    use crate::mcp::discovery::{bound_description, compact_tool, INPUT_DESCRIPTION_MAX_CHARS};
    let mut full = mcp_tools_list_payload_with_compact(false);
    let mut compact = mcp_tools_list_payload_with_compact(true);
    // Exercise the same copy projection for the now gateway-only specialist,
    // without asserting that it belongs in the Direct inventory.
    let specialist = serde_json::to_value(
        registered_tool_specs()
            .into_iter()
            .find(|spec| spec.name == "run_skill_resource")
            .unwrap(),
    )
    .unwrap();
    let mut compact_specialist = specialist.clone();
    compact_tool(&mut compact_specialist);
    full["tools"].as_array_mut().unwrap().push(specialist);
    compact["tools"]
        .as_array_mut()
        .unwrap()
        .push(compact_specialist);
    for (name, field, hints) in [
        (
            "run_process",
            "cwd",
            vec!["Project-relative", "root", "No named Session SSH"],
        ),
        (
            "run_skill_resource",
            "cwd",
            vec!["Project-relative", "Skill resolution"],
        ),
        (
            "run_shell",
            "assertion_name",
            vec!["reuse after a fix", "validation-like"],
        ),
    ] {
        let property = |payload: &Value| {
            payload["tools"]
                .as_array()
                .unwrap()
                .iter()
                .find(|tool| tool["name"] == name)
                .unwrap()["inputSchema"]["properties"][field]["description"]
                .as_str()
                .unwrap()
                .to_string()
        };
        let before = bound_description(&property(&full), INPUT_DESCRIPTION_MAX_CHARS);
        let after = property(&compact);
        assert!(after.len() < before.len(), "{name}.{field}");
        for hint in hints {
            assert!(after.contains(hint), "{name}.{field}: {after}");
        }
    }
    // These share names, but carry different selection, authority or retry
    // semantics. They must stay on the existing generic bounding path.
    for tool in full["tools"].as_array().unwrap() {
        let name = tool["name"].as_str().unwrap();
        let projected = compact["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|candidate| candidate["name"] == name)
            .unwrap();
        for field in [
            "project",
            "client_id",
            "idempotency_key",
            "purpose",
            "result_expectation",
        ] {
            if let Some(copy) = tool["inputSchema"]["properties"][field]["description"].as_str() {
                assert_eq!(
                    projected["inputSchema"]["properties"][field]["description"],
                    bound_description(copy, INPUT_DESCRIPTION_MAX_CHARS),
                    "{name}.{field}"
                );
            }
        }
        if name == "run_shell" {
            for field in ["cwd", "timeout_secs"] {
                let copy = tool["inputSchema"]["properties"][field]["description"]
                    .as_str()
                    .unwrap();
                assert_eq!(
                    projected["inputSchema"]["properties"][field]["description"],
                    bound_description(copy, INPUT_DESCRIPTION_MAX_CHARS),
                    "{name}.{field}"
                );
            }
        }
    }
    let mut fixture = json!({"name": "run_process", "inputSchema": {"properties": {
        "cwd": {"type": "string"},
        "nested": {"properties": {"cwd": {"description": "A different cwd contract."}}}
    }}});
    let original = fixture.clone();
    compact_tool(&mut fixture);
    assert_eq!(
        fixture, original,
        "do not add copy or rewrite nested business fields"
    );
}

#[test]
fn mcp_execution_descriptions_share_canonical_source_across_surfaces() {
    let surfaces = [
        mcp_tools_list_payload_with_compact(false),
        mcp_tools_list_payload_with_compact(true),
        crate::mcp::cli::tools_list(None, false),
    ];
    for name in [
        "run_process",
        "run_shell",
        "run_script",
        "run_job",
        "run_detached_process",
        "observe_jobs",
        "list_jobs",
        "wait_for_job_readiness",
    ] {
        let definition = webcodex_tool_contracts::lookup_tool_definition(name).unwrap();
        let canonical = definition.model_spec.unwrap().description;
        let mut descriptor = json!({
            "name": name,
            "description": canonical,
            "inputSchema": webcodex_tool_contracts::input_schema_for_tool(name),
        });
        crate::mcp::discovery::compact_tool(&mut descriptor);
        assert_eq!(descriptor["description"], canonical, "{name}");
        assert!(canonical.chars().count() <= crate::mcp::discovery::TOOL_DESCRIPTION_MAX_CHARS);
        for (surface_index, surface) in surfaces.iter().enumerate() {
            if let Some(tool) = surface["tools"]
                .as_array()
                .unwrap()
                .iter()
                .find(|tool| tool["name"] == name)
            {
                // MCP changes the canonical observer's wake_on and summary_only defaults.
                // Keep these adapter differences without copying its L0 contract.
                let expected = if surface_index == 2 && name == "run_shell" {
                    let description = tool["description"].as_str().unwrap();
                    for fact in [
                        "50s",
                        "observe_jobs",
                        "Never replay uncertain effects",
                        "Permissions and Host approval apply",
                        "kills the process tree",
                    ] {
                        assert!(description.contains(fact), "{description}");
                    }
                    assert!(!description.contains("Session"));
                    continue;
                } else if surface_index == 2 && name == "observe_jobs" {
                    // CLI's observer uses the canonical terminal-wait default,
                    // but its log contract is surface-specific: latest incremental
                    // tails, with explicit page=true for forward recovery.
                    assert_eq!(
                        tool["inputSchema"]["properties"]["wake_on"]["default"],
                        "terminal"
                    );
                    assert!(tool["inputSchema"]["properties"]
                        .get("summary_only")
                        .is_none());
                    let description = tool["description"].as_str().unwrap();
                    for fact in [
                        "owned Jobs",
                        "wait_secs",
                        "default terminal",
                        "change/meaningful_change need a token",
                        "Reuse opaque tokens unchanged",
                        "latest incremental logs",
                        "page=true recovers forward",
                        "Follow continuations on the same Job",
                        "never rerun commands to observe",
                        "Terminal is not success",
                        "permission to replay uncertain effects",
                    ] {
                        assert!(description.contains(fact), "{fact}: {description}");
                    }
                    assert!(!description.contains("Session"));
                    assert!(
                        description.chars().count()
                            <= crate::mcp::discovery::TOOL_DESCRIPTION_MAX_CHARS
                    );
                    continue;
                } else if name == "observe_jobs" {
                    assert_eq!(
                        tool["inputSchema"]["properties"]["wake_on"]["default"],
                        "meaningful_change"
                    );
                    assert_eq!(
                        tool["inputSchema"]["properties"]["summary_only"]["default"],
                        true
                    );
                    format!(
                        "{canonical} MCP defaults: wake_on=meaningful_change, summary_only=true."
                    )
                } else {
                    canonical.to_owned()
                };
                assert!(
                    expected.chars().count() <= crate::mcp::discovery::TOOL_DESCRIPTION_MAX_CHARS,
                    "{name}"
                );
                assert_eq!(tool["description"], expected, "{name}");
            }
        }
    }
    let process = webcodex_tool_contracts::lookup_tool_definition("run_process")
        .unwrap()
        .model_spec
        .unwrap()
        .description;
    assert!(process.contains(
        "stdin pipe via keyed write_job_input, no PTY/SSH/initial stdin/structured validation evidence"
    ));
    let detached = webcodex_tool_contracts::lookup_tool_definition("run_detached_process")
        .unwrap()
        .model_spec
        .unwrap()
        .description;
    for boundary in [
        "supervisor-owned",
        "before payload start",
        "identity and lifetime fence",
        "expired keys never authorize retry",
        "outcome_unknown never authorizes redispatch",
        "No shell, script or SSH fallback",
    ] {
        assert!(detached.contains(boundary), "{boundary}");
    }
    let asynchronous = webcodex_tool_contracts::lookup_tool_definition("run_job")
        .unwrap()
        .model_spec
        .unwrap()
        .description;
    for boundary in [
        "stable job_id, including while queued",
        "same execution when pending",
        "Runner replacement does not inherit",
        "Pending or outcome_unknown",
        "never redispatch",
    ] {
        assert!(asynchronous.contains(boundary), "{boundary}");
    }
}

#[test]
fn mcp_compact_descriptions_preserve_selection_and_schema_literals() {
    use crate::mcp::discovery::{
        bound_description, compact_tool, INPUT_DESCRIPTION_MAX_CHARS, TOOL_DESCRIPTION_MAX_CHARS,
    };
    let full = mcp_tools_list_payload_with_compact(false);
    let compact = mcp_tools_list_payload_with_compact(true);
    let tools = compact["tools"].as_array().unwrap();
    for (name, phrases) in [
        (
            "project_build",
            vec![
                "Build Rust/Go/Python/Node",
                "no installs",
                "profile/targets/artifact_policy=observe",
                "no creation/correctness/freshness proof",
                "scope.exclude_packages",
                "all_packages=true",
                "project_workspace_exclusions_v1",
                "dependency_resolution_policy=offline",
                "not OS sandbox",
                "Other scope/policy: read_tool_manifest",
                "Scripts may write/network",
                "Pending same Job: observe_jobs, never retry/redispatch",
            ],
        ),
        (
            "project_validate",
            vec![
                "Validate Rust/Go/Python/Node",
                "no installs",
                "scope.exclude_packages",
                "all_packages=true",
                "project_workspace_exclusions_v1",
                "Structured evidence proves counts",
                "Vitest/Jest need project_validation_node_json_v1",
                "Scripts may write/network",
                "Pending same Job; observe_jobs, never retry",
                "Other scope/filter/policy: read_tool_manifest",
            ],
        ),
        (
            "run_process",
            vec!["native executable", "literal argv", "observe_jobs"],
        ),
        (
            "run_shell",
            vec!["shell grammar", "related command chain", "observe_jobs"],
        ),
        (
            "observe_jobs",
            vec![
                "observation_token",
                "after_observation_token",
                "Never redispatch",
            ],
        ),
        (
            "wait_for_job_terminal",
            vec![
                "Optional durable terminal attention",
                "Not a blocking wait",
                "current turn",
            ],
        ),
        (
            "present_agent_continuation",
            vec![
                "create_agent_identity",
                "normal final assistant response",
                "card/tool result alone does not finalize the turn",
                "not wake readiness",
                "production_auto_resume_available",
            ],
        ),
        (
            "present_job_terminal_continuation",
            vec![
                "normal final assistant response",
                "card/tool result alone does not finalize the turn",
                "never starts or retries execution",
            ],
        ),
    ] {
        let descriptor = if name == "wait_for_job_terminal" {
            assert!(!tools.iter().any(|tool| tool["name"] == name));
            // Durable wait remains a gateway tool; its exact compact copy
            // still needs the current-turn guidance.
            let definition = webcodex_tool_contracts::lookup_tool_definition(name).unwrap();
            let mut descriptor = json!({
                "name": name,
                "description": definition.model_spec.unwrap().description,
                "inputSchema": webcodex_tool_contracts::input_schema_for_tool(name),
            });
            compact_tool(&mut descriptor);
            descriptor
        } else {
            tools
                .iter()
                .find(|tool| tool["name"] == name)
                .unwrap()
                .clone()
        };
        let description = descriptor["description"].as_str().unwrap();
        if name == "project_build" {
            assert_eq!(description, "Build Rust/Go/Python/Node; no installs. Rust profile/targets/artifact_policy=observe: no creation/correctness/freshness proof. Rust scope.exclude_packages needs all_packages=true + project_workspace_exclusions_v1. Rust dependency_resolution_policy=offline: Cargo only, not OS sandbox. Other scope/policy: read_tool_manifest. Scripts may write/network. Pending same Job: observe_jobs, never retry/redispatch.");
            assert!(!description.contains("artifact contract"));
        }
        for phrase in phrases {
            assert!(description.contains(phrase), "{name}: {description}");
        }
    }
    for tool in tools {
        if tool["name"] == "work_on_project" {
            let canonical = webcodex_tool_contracts::lookup_tool_definition("work_on_project")
                .unwrap()
                .model_spec
                .unwrap()
                .description;
            assert!(tool["description"].as_str().unwrap().starts_with(canonical));
            assert_eq!(
                tool["description"],
                crate::mcp::discovery::bootstrap_description(false)
            );
        } else {
            assert!(
                tool["description"].as_str().unwrap().chars().count() <= TOOL_DESCRIPTION_MAX_CHARS
            );
        }
    }
    assert!(description_chars(&compact) < description_chars(&full));
    let long = "Read foo.rs with v0.4.0. ".to_string() + &"Additional detail. ".repeat(100);
    assert_eq!(bound_description(&long, 28), "Read foo.rs with v0.4.0.");
    let unicode = bound_description(&"界".repeat(300), INPUT_DESCRIPTION_MAX_CHARS);
    assert_eq!(unicode.chars().count(), INPUT_DESCRIPTION_MAX_CHARS);
    assert!(unicode.ends_with('…'));
    let mut tool = json!({
        "name": "schema-fixture", "description": long,
        "inputSchema": {
            "type": "object", "additionalProperties": false,
            "required": ["description"],
            "properties": {
                "description": {"type": "string", "description": long, "minLength": 1, "maxLength": 400, "pattern": "^x"},
                "_wc": {
                    "type": "object",
                    "additionalProperties": false,
                    "description": long,
                    "properties": {
                        "context": {"type": "array", "description": long}
                    }
                }
            },
            "$defs": {"nested": {"description": long}},
            "anyOf": [{"description": long, "properties": {"x": {"enum": ["a", "b"]}}}],
            "oneOf": [{"description": long, "items": {"description": long, "maximum": 3}}],
            "if": {"description": long}, "then": {"description": long}, "else": {"description": long},
            "const": {"description": long}, "default": {"description": long},
            "enum": [{"description": long}], "examples": [{"description": long}]
        }
    });
    let original = tool.clone();
    compact_tool(&mut tool);
    assert!(tool["inputSchema"]["properties"]["_wc"]["description"]
        .as_str()
        .unwrap()
        .contains("Optional invocation sidecars"));
    assert!(
        tool["inputSchema"]["properties"]["_wc"]["properties"]["context"]
            .get("description")
            .is_none()
    );
    for keyword in ["const", "default", "enum", "examples"] {
        assert_eq!(
            tool["inputSchema"][keyword],
            original["inputSchema"][keyword]
        );
    }
    for pointer in [
        "/properties/description/description",
        "/$defs/nested/description",
        "/anyOf/0/description",
        "/oneOf/0/items/description",
        "/if/description",
        "/then/description",
        "/else/description",
    ] {
        assert!(
            tool["inputSchema"]
                .pointer(pointer)
                .unwrap()
                .as_str()
                .unwrap()
                .chars()
                .count()
                <= INPUT_DESCRIPTION_MAX_CHARS
        );
    }
    let once = tool.clone();
    compact_tool(&mut tool);
    assert_eq!(
        tool, once,
        "projection must be idempotent across adapter overlays"
    );
    let mut original_schema = original["inputSchema"].clone();
    strip_description_text(&mut original_schema);
    strip_description_text(&mut tool["inputSchema"]);
    assert_eq!(tool["inputSchema"], original_schema);
}

// Test-only deterministic attribution. Byte parts partition the actual descriptor:
// business includes the schema envelope; residual includes names/annotations.
const DISCOVERY_INVOCATION_ENVELOPE: &str = "_wc";

fn discovery_cost(tool: &Value) -> (usize, usize, usize, usize, usize) {
    let bytes = |value: &Value| serde_json::to_vec(value).unwrap().len();
    let mut business = tool["inputSchema"].clone();
    if let Some(properties) = business["properties"].as_object_mut() {
        properties.remove(DISCOVERY_INVOCATION_ENVELOPE);
    }
    let schema = bytes(&business);
    let envelope = bytes(&tool["inputSchema"]) - schema;
    let mut rest = tool.clone();
    rest.as_object_mut().unwrap().remove("description");
    let description = bytes(tool) - bytes(&rest);
    let before = bytes(&rest);
    rest.as_object_mut().unwrap().remove("_meta");
    let app = before - bytes(&rest);
    (bytes(tool), description, schema, envelope, app)
}

fn discovery_is_app_only(tool: &Value) -> bool {
    tool.pointer("/_meta/ui/visibility")
        .and_then(Value::as_array)
        .is_some_and(|visibility| visibility.iter().any(|value| value == "app"))
}

pub(super) fn model_visible_discovery_projection(result: &Value) -> Value {
    let tools = result["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|tool| !discovery_is_app_only(tool))
        .cloned()
        .map(|mut tool| {
            // App/Host presentation metadata is transport-visible but is not part
            // of the model-selection contract measured by this projection.
            if let Some(object) = tool.as_object_mut() {
                object.remove("_meta");
                object.remove("title");
            }
            tool
        })
        .collect::<Vec<_>>();
    json!({"tools": tools})
}

fn report_discovery_costs(tools: &[Value]) {
    let mut ranked: Vec<_> = tools
        .iter()
        .map(|tool| (tool, discovery_cost(tool)))
        .collect();
    ranked.sort_by(|(a, ac), (b, bc)| {
        bc.0.cmp(&ac.0)
            .then_with(|| a["name"].as_str().cmp(&b["name"].as_str()))
    });
    for (tool, (total, description, business, envelope, app)) in ranked.iter().take(10) {
        assert!(*total >= description + business + envelope + app);
        eprintln!("MCP_TOP name={} total={total} description={description} business={business} envelope={envelope} app={app}", tool["name"]);
    }
    for name in [
        "list_jobs",
        "stop_job",
        "run_detached_process",
        "wait_for_job_terminal",
        "transfer_project_artifact",
        "import_host_files",
        "read_session_discussion_summary",
        "read_session_handoff",
        "rotate_agent_continuation_endpoint",
        "wait_for_agent_events",
    ] {
        let definition = webcodex_tool_contracts::lookup_tool_definition(name).unwrap();
        if let Some((_, cost)) = ranked.iter().find(|(tool, _)| tool["name"] == name) {
            eprintln!(
                "MCP_CANDIDATE {name} rank={:?} bytes={}",
                definition.adaptive_runtime_direct_rank(),
                cost.0
            );
        }
    }
}

#[test]
fn mcp_compact_work_result_files_preserves_content_constraints() {
    let spec = crate::tool_runtime::work_result_app_tool_specs()
        .into_iter()
        .find(|spec| spec.name == "get_work_result_state")
        .unwrap();
    let full = json!({
        "name": spec.name,
        "description": spec.description,
        "inputSchema": spec.input_schema,
        "annotations": spec.annotations,
    });
    let mut compact = full.clone();
    crate::mcp::discovery::compact_tool(&mut compact);
    let files = &compact["inputSchema"]["properties"]["files"];
    assert_eq!(description_chars(files), 0);
    let mut schemas = [full["inputSchema"].clone(), compact["inputSchema"].clone()];
    for schema in &mut schemas {
        strip_description_text(schema);
    }
    assert_eq!(schemas[0], schemas[1]);
    let description = compact["description"].as_str().unwrap();
    for phrase in [
        "reauthorizes",
        "advertised immutable paths",
        "32 KiB/page",
        "256 KiB/file",
    ] {
        assert!(description.contains(phrase), "{description}");
    }
}

#[tokio::test]
async fn mcp_tools_list_stateless_serialized_size_budget() {
    let mut scoped = crate::auth::shared_key_context("surface-size-test");
    scoped.scopes.extend([
        crate::auth::SCOPE_PLUGIN_INSPECT.to_string(),
        crate::auth::SCOPE_PLUGIN_INVOKE.to_string(),
        crate::auth::SCOPE_PLUGIN_MANAGE.to_string(),
    ]);
    let mut admin = scoped.clone();
    admin.scopes.push(crate::auth::SCOPE_ADMIN.to_string());
    // Keep two different budgets separate:
    // - model_max_bytes measures compact model-selection descriptors only. It
    //   excludes App-only ui.visibility=["app"] tools and Host-only _meta/title.
    // - raw transport overhead measures the additional MCP tools/list JSON that
    //   a Host must receive. It is not a token/context budget.
    //
    // Do not hard-code exact tool counts here. The canonical ToolDefinition
    // registry plus auth/App admission owns inventory membership; compact and
    // full renderings must preserve the exact same admitted inventory. Byte
    // ceilings remain intentional product budgets and still catch material
    // discovery-surface growth.
    //
    // The model-visible `project_format` gateway is an intentional first-party
    // inventory addition. Measuring its exact compact serialized descriptor cost
    // (plus array delimiter) and bounding the marginal allowance to <= 2000 bytes
    // admits the new gateway while preserving baseline product ceilings for all
    // other tools, ensuring any description/schema growth beyond 2k or unrelated
    // tool surface expansion still fails.
    fn project_format_marginal_allowance(model_tools: &[Value]) -> usize {
        let Some(tool) = model_tools
            .iter()
            .find(|tool| tool["name"] == "project_format")
        else {
            return 0;
        };
        let descriptor_bytes = serde_json::to_vec(tool).unwrap().len();
        let delimiter_bytes = if model_tools.len() > 1 { 1 } else { 0 };
        let marginal_cost = descriptor_bytes + delimiter_bytes;
        assert!(
            marginal_cost <= 2000,
            "project_format marginal cost {marginal_cost} bytes exceeds 2000 byte allowance ceiling"
        );
        marginal_cost
    }

    // Individual Host review requires these nine formerly lazy manifest
    // contracts in tools/list. Charge only their measured descriptor cost;
    // retain every existing product ceiling for the rest of the inventory.
    // Explicit names and finite per-tool/aggregate caps prevent this allowance
    // from silently admitting other Direct operations or unlimited schema growth.
    fn host_review_marginal_allowance(model_tools: &[Value]) -> usize {
        const NAMES: &[&str] = &[
            "create_agent_identity",
            "rotate_agent_continuation_endpoint",
            "list_agent_identities",
            "prepare_goal_workflow",
            "get_goal",
            "checkpoint_goal",
            "update_goal",
            "bootstrap_agent_conversation",
            "consume_agent_wake",
        ];
        let total = model_tools
            .iter()
            .filter_map(|tool| {
                let name = tool["name"].as_str()?;
                if !NAMES.contains(&name) {
                    return None;
                }
                assert!(webcodex_tool_contracts::lookup_tool_definition(name)
                    .unwrap()
                    .requires_individual_host_review());
                let cost =
                    serde_json::to_vec(tool).unwrap().len() + usize::from(model_tools.len() > 1);
                assert!(
                    cost <= 8 * 1024,
                    "{name} Host-review descriptor cost {cost} exceeds 8 KiB"
                );
                eprintln!("MCP_HOST_REVIEW_DESCRIPTOR {name} bytes={cost}");
                Some(cost)
            })
            .sum::<usize>();
        assert!(
            total <= 32 * 1024,
            "nine Host-review descriptors cost {total} exceeds 32 KiB"
        );
        total
    }

    // Only the new Rust project_build offline input receives a marginal budget;
    // canonical/full ToolSpecs and unrelated model-facing tools keep their
    // previous ceilings. Count its compact schema key, value and delimiter.
    fn project_build_offline_marginal_allowance(model_tools: &[Value]) -> usize {
        let Some(tool) = model_tools
            .iter()
            .find(|tool| tool["name"] == "project_build")
        else {
            return 0;
        };
        assert!(
            tool["description"]
                .as_str()
                .is_some_and(|description| description
                    .contains("Rust dependency_resolution_policy=offline: Cargo only")),
            "compact project_build discovery must advertise offline dependency resolution"
        );
        let Some(policy) = tool.pointer("/inputSchema/properties/dependency_resolution_policy")
        else {
            return 0;
        };
        let marginal_cost = "\"dependency_resolution_policy\":".len()
            + serde_json::to_vec(policy).unwrap().len()
            + 1;
        assert!(
            marginal_cost <= 256,
            "project_build offline field cost {marginal_cost} bytes exceeds 256 byte allowance ceiling"
        );
        marginal_cost
    }

    // Charge only the three new Rust build inputs and this tool's added
    // guidance. Keep every pre-existing surface ceiling unchanged; the explicit
    // per-tool caps prevent this from becoming an unbounded general allowance.
    fn project_build_rust_options_marginal_allowance(model_tools: &[Value]) -> usize {
        let Some(tool) = model_tools
            .iter()
            .find(|tool| tool["name"] == "project_build")
        else {
            return 0;
        };
        let properties = tool["inputSchema"]["properties"].as_object().unwrap();
        let mut schema_cost = 0;
        for field in ["profile", "targets", "artifact_policy"] {
            let value = properties
                .get(field)
                .expect("Rust build input must remain discoverable");
            schema_cost += serde_json::to_vec(field).unwrap().len()
                + 1
                + serde_json::to_vec(value).unwrap().len()
                + 1;
        }
        assert!(
            schema_cost <= 1280,
            "Rust build options schema cost {schema_cost} exceeds 1280 bytes"
        );
        let description = tool["description"].as_str().unwrap();
        for field in ["profile", "targets", "artifact_policy=observe"] {
            assert!(description.contains(field));
        }
        let guidance_cost = description.len().saturating_sub(415);
        assert!(
            guidance_cost <= 256,
            "Rust build options guidance cost {guidance_cost} exceeds 256 bytes"
        );
        schema_cost + guidance_cost
    }

    // Exclusion support adds one bounded scope field and its all-packages schema
    // branch to each Rust-capable project tool. Measure that per-tool marginal
    // descriptor cost while retaining the existing global model ceilings.
    fn project_exclusions_schema_marginal_allowance(model_tools: &[Value]) -> usize {
        fn has_exclusion_requirement(value: &Value) -> bool {
            value["required"].as_array().is_some_and(|required| {
                required
                    .iter()
                    .any(|name| name.as_str() == Some("exclude_packages"))
            })
        }
        fn restore_pre_exclusion_schema(value: &mut Value) {
            match value {
                Value::Object(object) => {
                    object.remove("exclude_packages");
                    if let Some(required) = object.get_mut("required").and_then(Value::as_array_mut)
                    {
                        required.retain(|name| name.as_str() != Some("exclude_packages"));
                    }
                    for child in object.values_mut() {
                        restore_pre_exclusion_schema(child);
                    }
                }
                Value::Array(items) => {
                    items.retain(|child| !has_exclusion_requirement(child));
                    for child in items {
                        restore_pre_exclusion_schema(child);
                    }
                }
                _ => {}
            }
        }
        let old_descriptions = [
            ("project_build", "Build Rust/Go/Python/Node via Runner argv; no installs. Rust/Go: packages/all_packages, locked. Rust dependency_resolution_policy=offline adds Cargo --offline (not OS sandbox); others reject. Python: pyproject.toml, -m build --no-isolation; no scope. Node: declared script; no scope/policy; hooks may write/network. Artifacts don't prove correctness. Pending: same durable Job; observe_jobs, never retry/redispatch."),
            ("project_validate", "Validate Rust/Go/Python/Node; lint requires scripts.lint (no fallback); no installs. Only structured evidence proves counts. Vitest/Jest require project_validation_node_json_v1. Scripts may write/use network. Pending: same Job; observe_jobs, never retry. Scope/filter/policy: read_tool_manifest."),
        ];
        ["project_build", "project_validate"].into_iter().map(|name| {
            let Some(tool) = model_tools.iter().find(|tool| tool["name"] == name) else { return 0 };
            let mut baseline = tool["inputSchema"].clone();
            restore_pre_exclusion_schema(&mut baseline);
            let full_bytes = serde_json::to_vec(&tool["inputSchema"]).unwrap().len();
            let baseline_bytes = serde_json::to_vec(&baseline).unwrap().len();
            let schema_delta = full_bytes.saturating_sub(baseline_bytes);
            let old = old_descriptions.iter().find(|(tool_name, _)| *tool_name == name).unwrap().1;
            let current = tool["description"].as_str().unwrap();
            let guidance_delta = serde_json::to_vec(current).unwrap().len().saturating_sub(serde_json::to_vec(old).unwrap().len());
            let cost = schema_delta + guidance_delta;
            assert!(cost <= 1024, "{name} exclusion schema/guidance marginal cost {cost} exceeds 1024 byte per-tool ceiling");
            cost
        }).sum()
    }

    // The explicit Node lint action adds a closed schema variant and provenance.
    // Reserve a narrow 512-byte increment; retain the existing base ceilings.
    const NODE_LINT_SCHEMA_ALLOWANCE_BYTES: usize = 512;
    for (label, auth, model_max_bytes) in [
        ("anonymous", None, 75_000),
        ("scoped", Some(&scoped), 78_000),
        ("admin", Some(&admin), 90_000),
    ] {
        for app_enabled in [false, true] {
            let mut sizes = Vec::new();
            let mut counts = Vec::new();
            let mut model_counts = Vec::new();
            for compact in [true, false] {
                let McpOutcome::Ok(value) = crate::mcp::tools::handle_list(
                    Some(json!(1)),
                    auth,
                    true,
                    compact,
                    app_enabled,
                )
                .await
                else {
                    panic!("tools/list");
                };
                let result = &value["result"];
                let count = result["tools"].as_array().unwrap().len();
                let bytes = serde_json::to_vec(result).unwrap().len();
                let tools = result["tools"].as_array().unwrap();
                let model_projection = model_visible_discovery_projection(result);
                let model_tools = model_projection["tools"].as_array().unwrap();
                let model_count = model_tools.len();
                let model_bytes = serde_json::to_vec(&model_projection).unwrap().len();
                if compact {
                    let envelope: usize = tools.iter().map(|tool| discovery_cost(tool).3).sum();
                    eprintln!("MCP_ENVELOPE {label} app={app_enabled} bytes={envelope}");
                    if label == "admin" && app_enabled {
                        report_discovery_costs(tools);
                    }
                }
                let top_chars: usize = tools
                    .iter()
                    .map(|tool| tool["description"].as_str().unwrap().chars().count())
                    .sum();
                let input_chars: usize = tools
                    .iter()
                    .map(|tool| description_chars(&tool["inputSchema"]))
                    .sum();
                eprintln!("MCP_TRANSPORT_SIZE {label} app={app_enabled} compact={compact} count={count} bytes={bytes} top_description_chars={top_chars} input_description_chars={input_chars}");
                eprintln!("MCP_MODEL_SIZE {label} app={app_enabled} compact={compact} count={model_count} bytes={model_bytes}");
                let experimental_code_mode_byte_budget =
                    webcodex_tool_contracts::tool_definitions()
                        .filter(|definition| definition.name.ends_with("_code_mode"))
                        .count()
                        * 4096;
                let project_format_marginal_byte_budget = if compact {
                    project_format_marginal_allowance(model_tools)
                } else {
                    0
                };
                let project_build_offline_marginal_byte_budget = if compact {
                    project_build_offline_marginal_allowance(model_tools)
                } else {
                    0
                };
                let project_exclusions_schema_marginal_byte_budget = if compact {
                    project_exclusions_schema_marginal_allowance(model_tools)
                } else {
                    0
                };
                let model_byte_budget = model_max_bytes
                    + NODE_LINT_SCHEMA_ALLOWANCE_BYTES
                    + if app_enabled { 4_000 } else { 0 }
                    + experimental_code_mode_byte_budget
                    + project_format_marginal_byte_budget
                    + if compact {
                        project_build_rust_options_marginal_allowance(model_tools)
                    } else {
                        0
                    }
                    + project_build_offline_marginal_byte_budget
                    + project_exclusions_schema_marginal_byte_budget
                    + if compact {
                        host_review_marginal_allowance(model_tools)
                    } else {
                        0
                    };
                // Raw transport includes private App bridge descriptors and Host
                // presentation metadata. Keep a coarse overhead ceiling so transport
                // cannot grow silently, but do not force model guidance to pay for it.
                let transport_overhead_budget = if app_enabled { 35_000 } else { 8_000 };
                if compact {
                    assert!(
                        model_bytes <= model_byte_budget,
                        "{label} app={app_enabled}: model-visible compact {model_bytes} bytes exceeds {model_byte_budget}"
                    );
                    let transport_overhead = bytes.saturating_sub(model_bytes);
                    assert!(
                        transport_overhead <= transport_overhead_budget,
                        "{label} app={app_enabled}: raw MCP transport overhead {transport_overhead} bytes exceeds {transport_overhead_budget}"
                    );
                }
                sizes.push(bytes);
                counts.push(count);
                model_counts.push(model_count);
            }
            assert_eq!(
                counts[0], counts[1],
                "{label} app={app_enabled}: compact/full transport inventory diverged"
            );
            assert_eq!(
                model_counts[0], model_counts[1],
                "{label} app={app_enabled}: compact/full model inventory diverged"
            );
            let ratio = sizes[0] as f64 / sizes[1] as f64;
            eprintln!("MCP_TRANSPORT_RATIO {label} app={app_enabled} {ratio:.4}");
            assert!(
                ratio <= 0.18,
                "{label} app={app_enabled}: compact/full={ratio:.4}"
            );
        }
    }
}

// The compact switch is the tested product behavior: `tools/call` must be
// unaffected while the Runtime's snapshot reads compact=true.
#[tokio::test]
async fn mcp_tools_call_still_returns_structured_content_under_compact_flag() {
    let runtime = test_runtime_with_mcp_settings(true, true);
    let outcome = handle_mcp_request(
        &runtime,
        rpc(
            "tools/call",
            Some(json!(3)),
            adaptive_runtime_gateway_params("list_projects", json!({})),
        ),
        None,
    )
    .await;
    let McpOutcome::Ok(value) = outcome else {
        panic!("expected Ok, got {outcome:?}");
    };
    assert!(value["result"]["content"].is_array());
    assert!(value["result"]["structuredContent"].is_object());
    assert!(value["result"]["structuredContent"]["success"].is_boolean());
}

#[tokio::test]
async fn mcp_text_json_compat_uses_runtime_snapshot() {
    let runtime_off = test_runtime_with_mcp_snapshot(true, true, false);
    let runtime_on = test_runtime_with_mcp_snapshot(true, true, true);
    let request = || {
        rpc(
            "tools/call",
            Some(json!(3003)),
            adaptive_runtime_gateway_params("list_projects", json!({})),
        )
    };

    let McpOutcome::Ok(off) = handle_mcp_request(&runtime_off, request(), None).await else {
        panic!("text-JSON compat OFF call failed");
    };
    let McpOutcome::Ok(on) = handle_mcp_request(&runtime_on, request(), None).await else {
        panic!("text-JSON compat ON call failed");
    };

    assert_eq!(
        off["result"]["content"][0]["text"],
        "WebCodex tool completed successfully."
    );
    assert_eq!(
        on["result"]["content"][0]["text"],
        serde_json::to_string(&on["result"]["structuredContent"]).unwrap()
    );
    assert_eq!(
        off["result"]["structuredContent"], on["result"]["structuredContent"],
        "the snapshot changes only the compatibility text projection"
    );
}

#[tokio::test]
async fn list_jobs_direct_descriptor_preserves_read_only_contract_and_recovery_guidance() {
    let canonical = registered_tool_specs()
        .into_iter()
        .find(|spec| spec.name == "list_jobs")
        .unwrap();
    for stateless in [false, true] {
        for compact in [false, true] {
            let McpOutcome::Ok(value) =
                crate::mcp::tools::handle_list(Some(json!(1)), None, stateless, compact, false)
                    .await
            else {
                panic!("tools/list");
            };
            let descriptor = value["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .find(|tool| tool["name"] == "list_jobs")
                .expect("list_jobs must have a dedicated descriptor");
            assert_eq!(descriptor["annotations"], canonical.annotations);
            assert_eq!(descriptor["annotations"]["readOnlyHint"], true);
            assert_eq!(descriptor["annotations"]["destructiveHint"], false);
            assert_eq!(descriptor["annotations"]["idempotentHint"], true);
            assert_eq!(descriptor["annotations"]["openWorldHint"], false);
            let mut input = descriptor["inputSchema"].clone();
            input["properties"]
                .as_object_mut()
                .unwrap()
                .remove(DISCOVERY_INVOCATION_ENVELOPE);
            let mut expected = canonical.input_schema.clone();
            strip_description_text(&mut input);
            strip_description_text(&mut expected);
            assert_eq!(input, expected);
            let description = descriptor["description"].as_str().unwrap();
            for phrase in [
                "not the normal continuation step",
                "observe_jobs",
                "stdout/stderr",
                "AND",
                "do not list first or poll inventory",
            ] {
                assert!(description.contains(phrase), "{description}");
            }
        }
    }
}

#[tokio::test]
async fn project_build_is_exposed_directly_on_adaptive_mcp_surface() {
    let runtime = test_runtime();
    let outcome = handle_mcp_request(
        &runtime,
        rpc("tools/list", Some(Value::from(30)), json!({})),
        None,
    )
    .await;
    let McpOutcome::Ok(value) = outcome else {
        panic!("expected Adaptive tools/list success, got {outcome:?}");
    };
    let tools = value["result"]["tools"].as_array().unwrap();
    assert!(tools.iter().any(|tool| tool["name"] == "project_build"));
    assert_eq!(
        crate::model_surface::adaptive_runtime_tool_invocation_route("project_build"),
        ("direct", None)
    );
}

#[tokio::test]
async fn session_tools_stay_registered_and_follow_adaptive_routes() {
    let runtime = test_runtime();
    let specs = registered_tool_specs();
    let registry_names: Vec<&str> = specs.iter().map(|spec| spec.name.as_str()).collect();
    for name in [
        "read_session_summary",
        "update_session_context",
        "read_validation_summary",
        "read_session_handoff",
    ] {
        assert!(
            registry_names.contains(&name),
            "missing registered Session tool {name}"
        );
    }
    for removed in [
        "bind_current_session",
        "current_session",
        "unbind_current_session",
        "start_session",
    ] {
        assert!(
            !registry_names.contains(&removed),
            "retired/model-hidden Session tool leaked into model registry: {removed}"
        );
    }

    let outcome = handle_mcp_request(
        &runtime,
        rpc("tools/list", Some(Value::from(31)), json!({})),
        None,
    )
    .await;
    let McpOutcome::Ok(value) = outcome else {
        panic!("expected Adaptive tools/list success, got {outcome:?}");
    };
    let tools = value["result"]["tools"].as_array().unwrap();
    let names = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert!(names.contains(&"read_session_discussion_summary"));
    for long_tail in [
        "read_session_handoff",
        "read_session_summary",
        "update_session_context",
        "read_validation_summary",
    ] {
        assert!(
            !names.contains(&long_tail),
            "long-tail Session tool leaked into Adaptive direct inventory: {long_tail}"
        );
        assert_eq!(
            crate::model_surface::adaptive_runtime_tool_invocation_route(long_tail),
            ("gateway", Some("call_runtime_tool")),
            "{long_tail}"
        );
    }

    let registered = |name: &str| {
        specs
            .iter()
            .find(|tool| tool.name == name)
            .unwrap_or_else(|| panic!("missing registered tool {name}"))
    };
    assert!(registered("read_session_summary")
        .description
        .to_lowercase()
        .contains("session ledger"));
    assert!(registered("update_session_context")
        .description
        .contains("authorized project"));
    assert!(registered("update_session_context")
        .description
        .contains("background writer"));
    assert!(registered("update_session_context")
        .description
        .contains("success does not mean"));
    assert!(registered("read_validation_summary")
        .description
        .to_lowercase()
        .contains("does not run cargo"));

    let handoff = registered("read_session_handoff");
    assert!(handoff.description.contains("exact session_id"));

    let validation_summary = registered("read_validation_summary");
    assert_eq!(
        validation_summary.input_schema["required"],
        json!(["project", "session_id"])
    );
    assert_eq!(
        validation_summary.input_schema["additionalProperties"],
        false
    );

    for name in ["read_files", "run_shell"] {
        let tool = tools
            .iter()
            .find(|tool| tool["name"] == name)
            .unwrap_or_else(|| panic!("missing Adaptive direct tool {name}"));
        assert!(
            tool["inputSchema"]["properties"]
                .get("session_id")
                .is_some(),
            "MCP tools/list schema missing session_id for {name}"
        );
        assert!(
            !tool["inputSchema"]["required"]
                .as_array()
                .unwrap()
                .iter()
                .any(|field| field == "session_id"),
            "MCP tools/list must not require session_id for {name}"
        );
    }
    assert!(!names.contains(&"write_project_file"));
    assert_eq!(
        crate::model_surface::adaptive_runtime_tool_invocation_route("write_project_file"),
        ("gateway", Some("call_runtime_tool"))
    );
}

#[tokio::test]
async fn mcp_tools_call_list_projects_returns_content_blocks() {
    let runtime = test_runtime();
    let outcome = handle_mcp_request(
        &runtime,
        rpc(
            "tools/call",
            Some(Value::from(4)),
            adaptive_runtime_gateway_params("list_projects", json!({})),
        ),
        None,
    )
    .await;
    let value = match outcome {
        McpOutcome::Ok(v) => v,
        other => panic!("expected Ok, got {:?}", other),
    };
    assert_eq!(value["id"], 4);
    assert!(value["result"]["content"].is_array());
    assert_eq!(value["result"]["content"][0]["type"], "text");
    assert!(value["result"]["content"][0]["text"].is_string());
    assert!(value["result"]["structuredContent"].is_object());
    // No server-side project config is normal; without registered agents,
    // list_projects succeeds with an empty project array.
    assert_eq!(value["result"]["isError"], false);
}

#[tokio::test]
async fn mcp_current_window_activity_requires_adapter_window_identity() {
    let runtime = test_runtime();
    let auth = crate::auth::shared_key_context("window-diagnostic-mcp");
    let McpOutcome::Ok(value) = handle_mcp_request(
        &runtime,
        rpc(
            "tools/call",
            Some(json!(41)),
            mcp_2026_params(adaptive_runtime_gateway_params(
                "read_current_window_activity",
                json!({"limit": 20}),
            )),
        ),
        Some(&auth),
    )
    .await
    else {
        panic!("read_current_window_activity must be callable")
    };
    assert_eq!(
        value["result"]["structuredContent"]["output"]["reason_code"],
        "window_identity_unavailable"
    );
    assert_eq!(value["result"]["isError"], false);
}

#[tokio::test]
async fn mcp_tools_call_rejects_legacy_reserved_session_id_before_dispatch() {
    let runtime = test_runtime();
    let session = runtime.sessions.start_session(
        Some("demo".to_string()),
        Some("legacy recorder".to_string()),
    );
    let outcome = handle_mcp_request(
        &runtime,
        rpc(
            "tools/call",
            Some(Value::from(32)),
            mcp_2026_params(adaptive_runtime_gateway_params(
                "list_projects",
                json!({"_session_id": &session.session_id}),
            )),
        ),
        None,
    )
    .await;
    let value = match outcome {
        McpOutcome::BadRequest(value) => value,
        other => panic!("expected invalid-params BadRequest, got {other:?}"),
    };
    let message = value["error"]["message"].as_str().unwrap();
    assert!(!message.contains(&session.session_id));
    assert!(message.contains("unknown field"));
    assert_eq!(
        runtime
            .sessions
            .summary(&session.session_id, Some(10))
            .unwrap()
            .counts
            .tool_calls,
        0
    );
}

#[tokio::test]
async fn mcp_read_files_ignores_inapplicable_context_ack_without_consuming_it() {
    use crate::runner_protocol::{
        RunnerCapabilities, RunnerProjectSummary, RunnerRegisterRequest, RunnerResultRequest,
    };
    use webcodex_workspace::file_read_range::{self, EffectiveRange};

    let runtime = test_runtime();
    let client_id = "mcp-read-files-wrapper-metadata";
    let runner_instance_id = "inst-mcp-read-files-wrapper-metadata";
    let project_name = "repo";
    runtime
        .runner_registry
        .register(crate::test_support::current_runner_registration(
            RunnerRegisterRequest {
                computer_session_availability: None,
                computer_control_epoch: None,
                process_started_at: None,
                build: None,
                job_concurrency_limit: None,
                job_inventory: None,
                coding_agent_providers: None,
                coding_agent_inventory: None,
                client_id: client_id.to_string(),
                runner_instance_id: runner_instance_id.to_string(),
                runner_protocol_generation: crate::runner_protocol::RUNNER_PROTOCOL_GENERATION_V2,
                display_name: None,
                owner: None,
                hostname: None,
                host_context: None,
                capabilities: RunnerCapabilities {
                    file_read: true,
                    ..Default::default()
                },
                policy: None,
            },
        ))
        .await
        .unwrap();
    crate::test_support::apply_project_inventory_snapshot(
        &runtime.runner_registry,
        client_id,
        runner_instance_id,
        vec![RunnerProjectSummary {
            deferred_root_path: None,
            registration_incarnation: None,
            id: project_name.to_string(),
            name: Some(project_name.to_string()),
            path: "/remote/repo".to_string(),
            allow_patch: true,
            kind: Some("repo".to_string()),
            registration_source: None,
            description: None,
            hooks: Vec::new(),
            disabled: false,
            revision: None,
            root_fingerprint: None,
            lineage: None,
            git_branch: None,
            git_head: None,
            git_dirty: None,
            updated_at: 1,
            shell_profile: None,
        }],
    )
    .await;
    let project = crate::tool_runtime::runner_project_runtime_id(client_id, project_name);
    let mut auth = crate::auth::AuthContext::new(crate::auth::AuthKind::Bootstrap);
    auth.is_bootstrap = true;
    let call = tokio::spawn({
        let runtime = runtime.clone();
        let project = project.clone();
        let auth = auth.clone();
        async move {
            handle_mcp_request(
                &runtime,
                rpc(
                    "tools/call",
                    Some(json!(320)),
                    mcp_2026_params(json!({
                        "name": "read_files",
                        "arguments": {
                            "project": project,
                            "items": [{"path": "src/lib.rs"}],
                        }
                    })),
                ),
                Some(&auth),
            )
            .await
        }
    });

    let request = wait_for_mcp_agent_request(
        &runtime.runner_registry,
        client_id,
        runner_instance_id,
        "read_files without retired context metadata",
    )
    .await;
    assert_eq!(request.kind, "file_read");
    assert_eq!(request.path.as_deref(), Some("src/lib.rs"));
    let start = request.start_line.unwrap();
    let end = request.end_line.unwrap();
    let range = EffectiveRange::new(Some(start), Some(end - start + 1));
    let read = file_read_range::read_range_from(&b"small\n"[..], range).unwrap();
    let stdout = json!({
        "format": "webcodex.file_read_range.v1",
        "content": read.content,
        "sha256": read.sha256,
        "total_lines": read.total_lines,
        "start_line": read.start_line,
        "limit": read.limit,
    })
    .to_string();
    runtime
        .runner_registry
        .complete(RunnerResultRequest {
            client_id: client_id.to_string(),
            runner_instance_id: runner_instance_id.to_string(),
            request_id: request.request_id,
            exit_code: Some(0),
            stdout: Some(stdout),
            stderr: Some(String::new()),
            stdout_truncated: false,
            stderr_truncated: false,
            duration_ms: Some(1),
            error: None,
        })
        .await
        .unwrap();

    let outcome = call.await.unwrap();
    let McpOutcome::Ok(value) = outcome else {
        panic!("expected read_files success, got {outcome:?}");
    };
    assert_eq!(value["result"]["isError"], false);
    let output = &value["result"]["structuredContent"]["output"];
    assert_eq!(output["items"][0]["output"]["text"], "small");
    assert!(output.get("ignored_invocation_metadata").is_none());
    for field in [
        "session_context_revision",
        "session_continuity",
        "session_recovery",
    ] {
        assert!(output.get(field).is_none(), "unexpected {field}: {output}");
    }
}

#[tokio::test]
async fn stateless_mcp_ack_wrapper_is_removed_before_concrete_dispatch_and_is_request_scoped() {
    let runtime = test_runtime();
    let session = runtime
        .sessions
        .start_session(None, Some("stateless ack wrapper".to_string()));
    let guidance = runtime
        .sessions
        .post_message_with_ack(
            crate::tool_runtime::sessions::PostSessionMessageInput {
                session_id: session.session_id.clone(),
                kind: crate::tool_runtime::sessions::SessionMessageKind::Guidance,
                message: "Remember this guidance for the current context.".to_string(),
                tags: Vec::new(),
                reply_to: None,
                priority: crate::tool_runtime::sessions::SessionMessagePriority::High,
            },
            true,
        )
        .unwrap();

    let call = |ack: Option<&str>, id: i64| {
        let mut envelope = json!({"record": &session.session_id});
        if let Some(message_id) = ack {
            envelope["ack"] = json!([message_id, message_id]);
        }
        let mut params = adaptive_runtime_gateway_params("list_projects", json!({}));
        params["arguments"]["_wc"] = envelope;
        rpc("tools/call", Some(Value::from(id)), mcp_2026_params(params))
    };

    let acknowledged =
        handle_mcp_request(&runtime, call(Some(&guidance.message_id), 321), None).await;
    let acknowledged = match acknowledged {
        McpOutcome::Ok(value) => value,
        other => panic!("expected ACK call success, got {other:?}"),
    };
    assert_eq!(acknowledged["result"]["structuredContent"]["success"], true);
    assert_eq!(
        acknowledged["result"]["structuredContent"]["output"]["session_attention"]["ack"]
            ["accepted_count"],
        1
    );
    assert!(
        acknowledged["result"]["structuredContent"]["output"]["session_attention"]["messages"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    let forgotten = handle_mcp_request(&runtime, call(None, 322), None).await;
    let forgotten = match forgotten {
        McpOutcome::Ok(value) => value,
        other => panic!("expected forgotten-ACK call success, got {other:?}"),
    };
    assert_eq!(forgotten["result"]["structuredContent"]["success"], true);
    assert_eq!(
        forgotten["result"]["structuredContent"]["output"]["session_attention"]["messages"][0]
            ["message_id"],
        guidance.message_id
    );
    let summary = runtime
        .sessions
        .summary(&session.session_id, Some(20))
        .unwrap();
    let started = summary
        .events
        .iter()
        .find(|event| event.kind == "tool_call_started")
        .unwrap();
    let input = serde_json::to_string(&started.input_summary).unwrap();
    assert!(!input.contains("ack_session_message_ids"));
    assert!(!input.contains("__webcodex_stateless_ack_session_message_ids"));
}

#[tokio::test]
async fn mcp_tools_call_rejects_legacy_session_alias_even_with_canonical_recorder() {
    let runtime = test_runtime();
    let canonical = runtime
        .sessions
        .start_session(None, Some("canonical recorder".to_string()));

    let outcome = handle_mcp_request(
        &runtime,
        rpc(
            "tools/call",
            Some(Value::from(320)),
            mcp_2026_params({
                let mut params = adaptive_runtime_gateway_params(
                    "list_projects",
                    json!({"_session_id": &canonical.session_id}),
                );
                params["arguments"]["_wc"] = json!({"record": &canonical.session_id});
                params
            }),
        ),
        None,
    )
    .await;
    let value = match outcome {
        McpOutcome::BadRequest(value) => value,
        other => panic!("expected invalid-params BadRequest, got {other:?}"),
    };
    assert!(value["error"]["message"]
        .as_str()
        .is_some_and(
            |message| message.contains("unknown field") && !message.contains(&canonical.session_id)
        ));
    // Explicit recorder provenance still records the rejected canonical tool
    // attempt; the retired business alias is rejected before any main effect.
    assert_eq!(
        runtime
            .sessions
            .summary(&canonical.session_id, Some(10))
            .unwrap()
            .counts
            .tool_calls,
        1
    );
}

#[tokio::test]
async fn mcp_tools_call_records_event_with_recording_session_id() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = test_runtime().with_project_reference_database(std::sync::Arc::new(
        crate::Database::open(&tmp.path().join("recorder-refs.db")).unwrap(),
    ));
    let authority = crate::tool_runtime::workflow_session_authority_fingerprint(None)
        .expect("local test principal should have stable authority");
    let session = runtime
        .sessions
        .start_session_with_options(
            crate::tool_runtime::SessionCreateOptions::new(
                None,
                Some("short recorder".to_string()),
                crate::tool_runtime::SessionMode::Normal,
                crate::tool_runtime::SessionGuards::default(),
            )
            .with_owner_authority_fingerprint(Some(authority)),
        )
        .unwrap();
    let session_ref = runtime
        .session_reference_for_id(&session.session_id, None)
        .expect("test runtime should issue Session refs");
    let outcome = handle_mcp_request(
        &runtime,
        rpc(
            "tools/call",
            Some(Value::from(33)),
            mcp_2026_params({
                let mut params = adaptive_runtime_gateway_params("list_projects", json!({}));
                params["arguments"]["_wc"] = json!({"record": session_ref});
                params
            }),
        ),
        None,
    )
    .await;
    match outcome {
        McpOutcome::Ok(value) => {
            assert_eq!(value["result"]["structuredContent"]["success"], true);
        }
        other => panic!("expected Ok, got {:?}", other),
    }
    let summary = runtime
        .sessions
        .summary(&session.session_id, Some(10))
        .unwrap();
    assert_eq!(summary.counts.tool_calls, 1);
    assert_eq!(summary.counts.succeeded, 1);
    let finished = summary
        .events
        .iter()
        .find(|event| event.kind == "tool_call_finished")
        .unwrap();
    assert_eq!(finished.transport, "mcp");
    assert_eq!(finished.status.as_deref(), Some("succeeded"));
    assert_eq!(finished.risk_class, "read_only");
}

#[tokio::test]
async fn mcp_tools_list_hides_testing_metadata_while_raw_call_records_it() {
    let runtime = test_runtime();
    let listed = handle_mcp_request(
        &runtime,
        rpc("tools/list", Some(Value::from(330)), json!({})),
        None,
    )
    .await;
    let listed = match listed {
        McpOutcome::Ok(value) => value,
        other => panic!("expected tools/list Ok, got {other:?}"),
    };
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(
        tools.iter().all(|tool| tool["name"] != "job_status"),
        "retired job_status must stay absent from MCP tools/list"
    );
    let observe_jobs = tools
        .iter()
        .find(|tool| tool["name"] == "observe_jobs")
        .expect("observe_jobs must remain Adaptive-direct");
    let properties = observe_jobs["inputSchema"]["properties"]
        .as_object()
        .unwrap();
    for field in [
        "expected_failure",
        "expected_failure_kind",
        "assertion_name",
    ] {
        assert!(
            !properties.contains_key(field),
            "MCP tools/list must not publish recorder metadata field {field}"
        );
    }

    let session = runtime
        .sessions
        .start_session(None, Some("hidden metadata compatibility".to_string()));
    let outcome = handle_mcp_request(
        &runtime,
        rpc(
            "tools/call",
            Some(Value::from(331)),
            mcp_2026_params(json!({
                "name": "call_runtime_tool",
                "arguments": {
                    "tool": "stop_job",
                    "arguments": {
                        "project": "agent:nope:nope",
                        "job_id": "missing-job",
                        "confirm": false,
                        "expected_failure": true,
                        "expected_failure_kind": "confirmation_required",
                        "assertion_name": "mcp hidden metadata compatibility"
                    },
                    "_wc": {"record": &session.session_id}
                }
            })),
        ),
        None,
    )
    .await;
    let value = match outcome {
        McpOutcome::Ok(value) => value,
        other => panic!("expected tools/call result, got {other:?}"),
    };
    assert_eq!(value["result"]["isError"], true);

    let summary = runtime
        .sessions
        .summary(&session.session_id, Some(10))
        .unwrap();
    let finished = summary
        .events
        .iter()
        .find(|event| event.kind == "tool_call_finished")
        .expect("raw MCP call must be recorded");
    assert_eq!(finished.tool_name, "stop_job");
    assert_eq!(finished.expected_failure, Some(true));
    assert_eq!(
        finished.expected_failure_kind.as_deref(),
        Some("confirmation_required")
    );
    assert_eq!(
        finished.assertion_name.as_deref(),
        Some("mcp hidden metadata compatibility")
    );
    assert_eq!(
        finished.actual_failure_kind.as_deref(),
        Some("confirmation_required")
    );
    assert_eq!(
        finished.failure_expectation_result.as_deref(),
        Some("matched_expected_failure")
    );
}

#[tokio::test]
async fn mcp_show_changes_distinguishes_recording_session_id_from_query_session_id() {
    use crate::runner_protocol::{
        RunnerCapabilities, RunnerProjectSummary, RunnerRegisterRequest, RunnerResultRequest,
    };

    let runtime = test_runtime();
    runtime
        .runner_registry
        .register(crate::test_support::current_runner_registration(
            RunnerRegisterRequest {
                computer_session_availability: None,
                computer_control_epoch: None,
                process_started_at: None,
                build: None,
                job_concurrency_limit: None,
                job_inventory: None,
                coding_agent_providers: None,
                coding_agent_inventory: None,
                client_id: "mcp-client".to_string(),
                runner_instance_id: "inst".to_string(),
                runner_protocol_generation: crate::runner_protocol::RUNNER_PROTOCOL_GENERATION_V2,
                display_name: None,
                owner: None,
                hostname: None,
                host_context: None,
                capabilities: RunnerCapabilities {
                    shell: true,
                    git: true,
                    internal_posix_script: true,
                    ..Default::default()
                },
                policy: None,
            },
        ))
        .await
        .unwrap();
    crate::test_support::apply_project_inventory_snapshot(
        &runtime.runner_registry,
        "mcp-client",
        "inst",
        vec![RunnerProjectSummary {
            deferred_root_path: None,
            registration_incarnation: None,
            id: "demo".to_string(),
            name: Some("demo".to_string()),
            path: "/tmp/mcp-demo".to_string(),
            allow_patch: true,
            kind: None,
            registration_source: None,
            description: None,
            hooks: Vec::new(),
            disabled: false,
            revision: None,
            root_fingerprint: None,
            lineage: None,
            git_branch: None,
            git_head: None,
            git_dirty: None,
            updated_at: chrono::Utc::now().timestamp(),
            shell_profile: None,
        }],
    )
    .await;
    let project = "agent:mcp-client:demo";
    let tracking_session = runtime
        .sessions
        .start_session(Some(project.to_string()), Some("track call".to_string()));
    let query_session = runtime
        .sessions
        .start_session(Some(project.to_string()), Some("query session".to_string()));
    let write_args = json!({"project": project, "path": "src/query.rs"});
    let start = runtime.sessions.record_tool_call_started(
        Some(&query_session.session_id),
        crate::tool_runtime::sessions::SessionTransport::Mcp,
        "write_project_file",
        &write_args,
        crate::tool_runtime::sessions::session_tool_contract("write_project_file"),
    );
    runtime
        .sessions
        .record_tool_call_finished(start, true, &json!({}), None, None);
    let auth = AuthContext {
        role: Some("admin".to_string()),
        scopes: vec!["admin".to_string()],
        is_bootstrap: true,
        ..AuthContext::new(crate::auth::AuthKind::Bootstrap)
    };

    let outcome = handle_mcp_request(
        &runtime,
        rpc(
            "tools/call",
            Some(Value::from(34)),
            mcp_2026_params(json!({
                "name": "call_runtime_tool",
                "arguments": {
                    "tool": "read_workspace_changes",
                    "arguments": {
                        "project": project,
                        "session_id": &query_session.session_id,
                        "include_diff": false
                    },
                    "_wc": {"record": &tracking_session.session_id}
                }
            })),
        ),
        Some(&auth),
    );
    let complete = async {
        let req = wait_for_mcp_agent_request(
            &runtime.runner_registry,
            "mcp-client",
            "inst",
            "read_workspace_changes",
        )
        .await;
        let stdout = crate::tool_runtime::framed_clean_show_changes_test_stdout("test head", false);
        runtime
            .runner_registry
            .complete(RunnerResultRequest {
                client_id: "mcp-client".to_string(),
                runner_instance_id: "inst".to_string(),
                request_id: req.request_id,
                exit_code: Some(0),
                stdout: Some(stdout),
                stderr: Some(String::new()),
                stdout_truncated: false,
                stderr_truncated: false,
                duration_ms: Some(1),
                error: None,
            })
            .await
            .unwrap();
    };
    let (outcome, _) = tokio::join!(outcome, complete);
    let value = match outcome {
        McpOutcome::Ok(value) => value,
        other => panic!("expected Ok, got {:?}", other),
    };
    let output = &value["result"]["structuredContent"]["output"];
    assert_eq!(output["session"]["found"], true);
    assert_eq!(output["session"]["session_id"], query_session.session_id);
    assert_eq!(output["session"]["changed_paths"], json!(["src/query.rs"]));

    let tracking_summary = runtime
        .sessions
        .summary(&tracking_session.session_id, Some(10))
        .unwrap();
    assert!(tracking_summary
        .events
        .iter()
        .any(|event| event.tool_name == "read_workspace_changes"));
}

#[tokio::test]
async fn managed_worktree_project_grant_admission_preserves_exact_and_root_authority() {
    const GRANT: &str = "wc_pgrant_r4aaaaaaaaaaaaaa";
    const CLIENT: &str = "r4-grant-runner";
    const INSTANCE: &str = "inst-r4-grant";
    const PROJECT: &str = "source-a";
    let fixture = tempfile::tempdir().unwrap();
    let source = fixture.path().join("source-a");
    let granted_root = fixture.path().join("granted");
    let inside = granted_root.join("source-b");
    let outside = fixture.path().join("outside");
    for path in [&source, &inside, &outside] {
        std::fs::create_dir_all(path).unwrap();
    }
    let source = source.canonicalize().unwrap();
    let granted_root = granted_root.canonicalize().unwrap();
    let inside = inside.canonicalize().unwrap();
    let outside = outside.canonicalize().unwrap();
    let fingerprint = format!("wc_projroot_{}", "1".repeat(64));
    let runtime = test_runtime();
    let runner_auth = crate::auth::AuthContext {
        username: Some("local-owner".into()),
        role: Some("agent".into()),
        token_kind: Some("agent".into()),
        allowed_client_id: Some(CLIENT.into()),
        project_grant_id: Some(GRANT.into()),
        ..crate::auth::AuthContext::new(crate::auth::AuthKind::AgentToken)
    };
    let access = crate::runner_http::runner_access_from_auth(Some(&runner_auth)).unwrap();
    let mut caps = RunnerCapabilities::default();
    caps.set(
        crate::runner_protocol::RunnerCapabilityId::ManagedWorktree,
        true,
    );
    runtime
        .runner_registry
        .register_with_auth(
            crate::test_support::current_runner_registration(RunnerRegisterRequest {
                computer_session_availability: None,
                computer_control_epoch: None,
                process_started_at: None,
                build: None,
                job_concurrency_limit: None,
                job_inventory: None,
                coding_agent_providers: None,
                coding_agent_inventory: None,
                client_id: CLIENT.into(),
                runner_instance_id: INSTANCE.into(),
                runner_protocol_generation: crate::runner_protocol::RUNNER_PROTOCOL_GENERATION_V2,
                display_name: Some(CLIENT.into()),
                owner: Some("local-owner".into()),
                hostname: None,
                host_context: None,
                capabilities: caps,
                policy: None,
            }),
            Some(&access),
        )
        .await
        .unwrap();
    crate::test_support::apply_project_inventory_snapshot(
        &runtime.runner_registry,
        CLIENT,
        INSTANCE,
        vec![RunnerProjectSummary {
            deferred_root_path: None,
            registration_incarnation: None,
            id: PROJECT.into(),
            name: Some(PROJECT.into()),
            path: source.to_string_lossy().into_owned(),
            allow_patch: true,
            kind: Some("repo".into()),
            registration_source: None,
            description: None,
            hooks: Vec::new(),
            disabled: false,
            revision: None,
            root_fingerprint: Some(fingerprint.clone()),
            lineage: None,
            git_branch: None,
            git_head: None,
            git_dirty: None,
            updated_at: 1,
            shell_profile: None,
        }],
    )
    .await;
    let auth = crate::auth::AuthContext {
        role: Some("project".into()),
        scopes: crate::auth::PROJECT_SHARE_OAUTH_SCOPES
            .iter()
            .map(|scope| (*scope).into())
            .collect(),
        token_kind: Some(crate::auth::PROJECT_SHARE_OAUTH_TOKEN_KIND.into()),
        allowed_client_id: Some("project-share-oauth-client".into()),
        project_grant_id: Some(GRANT.into()),
        project_root_scopes: vec![granted_root.clone()],
        ..crate::auth::AuthContext::new(crate::auth::AuthKind::OAuth2Token)
    };

    for (path, expected_roots) in [(&source, false), (&inside, true)] {
        let call = runtime.prepare_managed_worktree(
            CLIENT.into(),
            path.to_string_lossy().into_owned(),
            None,
            "r4-operation".into(),
            None,
            Some(PROJECT.into()),
            Some(fingerprint.clone()),
            Some(&auth),
        );
        tokio::pin!(call);
        let request = tokio::select! {
            result = &mut call => panic!("authorized path must dispatch to Runner: {result:?}"),
            request = wait_for_mcp_agent_request(&runtime.runner_registry, CLIENT, INSTANCE, "managed worktree") => request,
        };
        assert_eq!(request.kind, "prepare_managed_worktree");
        let payload: Value = serde_json::from_str(request.stdin.as_deref().unwrap()).unwrap();
        assert_eq!(payload["path"], path.to_string_lossy().as_ref());
        assert_eq!(payload["expected_source_project_id"], PROJECT);
        assert_eq!(payload["expected_source_root_fingerprint"], fingerprint);
        if expected_roots {
            assert_eq!(
                payload["project_root_scopes"],
                json!([granted_root.to_string_lossy()])
            );
        } else {
            assert!(payload.get("project_root_scopes").is_none(), "{payload}");
        }
        runtime
            .runner_registry
            .complete(RunnerResultRequest {
                client_id: CLIENT.into(),
                runner_instance_id: INSTANCE.into(),
                request_id: request.request_id,
                exit_code: Some(0),
                stdout: Some(
                    json!({
                        "outcome": "managed_worktree_created",
                        "registered": true,
                        "agent_project_id": "managed-1",
                        "path": "/tmp/worktree",
                        "name": "managed-1",
                        "allow_patch": true,
                        "disabled": false,
                        "kind": "repo",
                        "registration_source": "managed_worktree",
                        "description": "",
                    })
                    .to_string(),
                ),
                stderr: Some(String::new()),
                stdout_truncated: false,
                stderr_truncated: false,
                duration_ms: Some(1),
                error: None,
            })
            .await
            .unwrap();
        let result = tokio::time::timeout(std::time::Duration::from_secs(10), &mut call)
            .await
            .unwrap();
        assert!(result.success, "{result:?}");
    }
    let denied = runtime
        .prepare_managed_worktree(
            CLIENT.into(),
            outside.to_string_lossy().into_owned(),
            None,
            "r4-denied".into(),
            None,
            None,
            None,
            Some(&auth),
        )
        .await;
    assert!(!denied.success);
    assert_eq!(denied.output["error_kind"], "project_registry_scope_denied");
    assert!(runtime
        .runner_registry
        .poll(RunnerPollRequest {
            client_id: CLIENT.into(),
            runner_instance_id: INSTANCE.into(),
        })
        .await
        .unwrap()
        .is_none());

    // The Runner republishes root_fingerprint=None while its project directory
    // is temporarily unresolvable. An exact-path authorized source then has
    // neither grant roots nor a usable identity anchor, so the request must
    // fail closed on the existing Reobserve contract instead of going out
    // unanchored.
    crate::test_support::apply_project_inventory_snapshot(
        &runtime.runner_registry,
        CLIENT,
        INSTANCE,
        vec![RunnerProjectSummary {
            deferred_root_path: None,
            registration_incarnation: None,
            id: PROJECT.into(),
            name: Some(PROJECT.into()),
            path: source.to_string_lossy().into_owned(),
            allow_patch: true,
            kind: Some("repo".into()),
            registration_source: None,
            description: None,
            hooks: Vec::new(),
            disabled: false,
            revision: None,
            root_fingerprint: None,
            lineage: None,
            git_branch: None,
            git_head: None,
            git_dirty: None,
            updated_at: 1,
            shell_profile: None,
        }],
    )
    .await;
    let unanchored = runtime
        .prepare_managed_worktree(
            CLIENT.into(),
            source.to_string_lossy().into_owned(),
            None,
            "r5-unanchored".into(),
            None,
            None,
            None,
            Some(&auth),
        )
        .await;
    assert!(!unanchored.success, "{unanchored:?}");
    assert_eq!(
        unanchored.output["error_kind"],
        "managed_worktree_source_identity_unavailable"
    );
    assert_eq!(unanchored.output["state_changed"], false);
    assert!(runtime
        .runner_registry
        .poll(RunnerPollRequest {
            client_id: CLIENT.into(),
            runner_instance_id: INSTANCE.into(),
        })
        .await
        .unwrap()
        .is_none());

    // An ordinary non-project-scoped credential (the Runner's own AgentToken:
    // a transport credential, not a model subject) never hits the exact-path
    // fence and carries no grant roots. Its fresh managed-worktree request
    // without expected identity keeps the pre-existing dispatch behavior —
    // the Runner resolves the source identity itself.
    let ordinary = runtime.prepare_managed_worktree(
        CLIENT.into(),
        source.to_string_lossy().into_owned(),
        None,
        "r6-ordinary".into(),
        None,
        None,
        None,
        Some(&runner_auth),
    );
    tokio::pin!(ordinary);
    let request = tokio::select! {
        result = &mut ordinary => {
            panic!("ordinary credential must keep dispatching without identity: {result:?}")
        }
        request = wait_for_mcp_agent_request(&runtime.runner_registry, CLIENT, INSTANCE, "managed worktree") => request,
    };
    let payload: Value = serde_json::from_str(request.stdin.as_deref().unwrap()).unwrap();
    assert!(
        payload.get("expected_source_project_id").is_none(),
        "{payload}"
    );
    assert!(
        payload.get("expected_source_root_fingerprint").is_none(),
        "{payload}"
    );
    assert!(payload.get("project_root_scopes").is_none(), "{payload}");
    runtime
        .runner_registry
        .complete(RunnerResultRequest {
            client_id: CLIENT.into(),
            runner_instance_id: INSTANCE.into(),
            request_id: request.request_id,
            exit_code: Some(0),
            stdout: Some(
                json!({
                    "outcome": "managed_worktree_created",
                    "registered": true,
                    "agent_project_id": "managed-1",
                    "path": "/tmp/worktree",
                    "name": "managed-1",
                    "allow_patch": true,
                    "disabled": false,
                    "kind": "repo",
                    "registration_source": "managed_worktree",
                    "description": "",
                })
                .to_string(),
            ),
            stderr: Some(String::new()),
            stdout_truncated: false,
            stderr_truncated: false,
            duration_ms: Some(1),
            error: None,
        })
        .await
        .unwrap();
    let result = tokio::time::timeout(std::time::Duration::from_secs(10), &mut ordinary)
        .await
        .unwrap();
    assert!(result.success, "{result:?}");

    // A caller-supplied complete identity keeps precedence over the missing
    // inventory fingerprint: the request goes out anchored by that identity
    // (the Runner revalidates it) and without grant roots.
    let anchored = runtime.prepare_managed_worktree(
        CLIENT.into(),
        source.to_string_lossy().into_owned(),
        None,
        "r5-caller-anchored".into(),
        None,
        Some(PROJECT.into()),
        Some(fingerprint.clone()),
        Some(&auth),
    );
    tokio::pin!(anchored);
    let request = tokio::select! {
        result = &mut anchored => {
            panic!("caller-anchored identity must still dispatch to Runner: {result:?}")
        }
        request = wait_for_mcp_agent_request(&runtime.runner_registry, CLIENT, INSTANCE, "managed worktree") => request,
    };
    let payload: Value = serde_json::from_str(request.stdin.as_deref().unwrap()).unwrap();
    assert_eq!(payload["expected_source_project_id"], PROJECT);
    assert_eq!(payload["expected_source_root_fingerprint"], fingerprint);
    assert!(payload.get("project_root_scopes").is_none(), "{payload}");
    runtime
        .runner_registry
        .complete(RunnerResultRequest {
            client_id: CLIENT.into(),
            runner_instance_id: INSTANCE.into(),
            request_id: request.request_id,
            exit_code: Some(0),
            stdout: Some(
                json!({
                    "outcome": "managed_worktree_created",
                    "registered": true,
                    "agent_project_id": "managed-1",
                    "path": "/tmp/worktree",
                    "name": "managed-1",
                    "allow_patch": true,
                    "disabled": false,
                    "kind": "repo",
                    "registration_source": "managed_worktree",
                    "description": "",
                })
                .to_string(),
            ),
            stderr: Some(String::new()),
            stdout_truncated: false,
            stderr_truncated: false,
            duration_ms: Some(1),
            error: None,
        })
        .await
        .unwrap();
    let result = tokio::time::timeout(std::time::Duration::from_secs(10), &mut anchored)
        .await
        .unwrap();
    assert!(result.success, "{result:?}");
}

#[tokio::test]
async fn project_share_root_scope_admits_new_directories_without_weakening_other_credentials() {
    const GRANT_A: &str = "wc_pgrant_rootsaaaaaaaaaaaa";
    const CLIENT_A: &str = "project-roots-runner";
    const INSTANCE_A: &str = "inst-project-roots";

    let base =
        std::env::temp_dir().join(format!("wc-share-roots-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(base.join("fresh-dir")).expect("fixture directories");
    let sibling = format!("{}-extra", base.display());
    std::fs::create_dir_all(&sibling).expect("sibling fixture");
    let root_canonical = base.canonicalize().expect("canonical fixture root");

    let runtime = test_runtime();
    let runner_auth = crate::auth::AuthContext {
        username: Some("local-owner".to_string()),
        role: Some("agent".to_string()),
        token_kind: Some("agent".to_string()),
        allowed_client_id: Some(CLIENT_A.to_string()),
        project_grant_id: Some(GRANT_A.to_string()),
        ..crate::auth::AuthContext::new(crate::auth::AuthKind::AgentToken)
    };
    let access = crate::runner_http::runner_access_from_auth(Some(&runner_auth)).unwrap();
    runtime
        .runner_registry
        .register_with_auth(
            crate::test_support::current_runner_registration(RunnerRegisterRequest {
                computer_session_availability: None,
                computer_control_epoch: None,
                process_started_at: None,
                build: None,
                job_concurrency_limit: None,
                job_inventory: None,
                coding_agent_providers: None,
                coding_agent_inventory: None,
                client_id: CLIENT_A.to_string(),
                runner_instance_id: INSTANCE_A.to_string(),
                runner_protocol_generation: crate::runner_protocol::RUNNER_PROTOCOL_GENERATION_V2,
                display_name: Some(CLIENT_A.to_string()),
                owner: Some("local-owner".to_string()),
                hostname: None,
                host_context: None,
                capabilities: RunnerCapabilities::default(),
                policy: None,
            }),
            Some(&access),
        )
        .await
        .unwrap();

    let share_oauth = crate::auth::AuthContext {
        role: Some("project".to_string()),
        scopes: crate::auth::PROJECT_SHARE_OAUTH_SCOPES
            .iter()
            .map(|scope| (*scope).to_string())
            .collect(),
        token_kind: Some(crate::auth::PROJECT_SHARE_OAUTH_TOKEN_KIND.to_string()),
        allowed_client_id: Some("project-share-oauth-client".to_string()),
        project_grant_id: Some(GRANT_A.to_string()),
        project_root_scopes: vec![root_canonical.clone()],
        ..crate::auth::AuthContext::new(crate::auth::AuthKind::OAuth2Token)
    };
    assert!(share_oauth.is_oauth_project_subject());

    // Inside the granted root, an unregistered directory opens the on-demand
    // path instead of denying: the fence returns None and the caller proceeds
    // to the ordinary idempotent project-op.
    let admitted = runtime
        .project_scoped_visible_project_for_exact_path(
            CLIENT_A,
            &base.join("fresh-dir").to_string_lossy(),
            Some(&share_oauth),
        )
        .await
        .expect("in-root path must not be scope-denied");
    assert!(admitted.is_none(), "no registration exists yet");

    // Outside the granted root the fence stays closed.
    let outside = runtime
        .project_scoped_visible_project_for_exact_path(CLIENT_A, &sibling, Some(&share_oauth))
        .await;
    assert!(outside.is_err(), "prefix sibling must stay denied");
    let parent = runtime
        .project_scoped_visible_project_for_exact_path(
            CLIENT_A,
            root_canonical.parent().unwrap().to_str().unwrap(),
            Some(&share_oauth),
        )
        .await;
    assert!(parent.is_err(), "root parent must stay denied");

    // A project credential (non-OAuth share subject) never inherits the grant:
    // its root scope list is empty by construction, so the same path denies.
    let project_credential = crate::auth::shared_key::project_credential_context(GRANT_A);
    let denied = runtime
        .project_scoped_visible_project_for_exact_path(
            CLIENT_A,
            &base.join("fresh-dir").to_string_lossy(),
            Some(&project_credential),
        )
        .await;
    assert!(
        denied.is_err(),
        "project credential must not inherit the parent-root grant"
    );

    std::fs::remove_dir_all(&base).ok();
    std::fs::remove_dir_all(&sibling).ok();
}

#[tokio::test]
async fn project_grant_authority_is_identical_for_project_credential_and_share_oauth_across_direct_and_gateway(
) {
    const GRANT_A: &str = "wc_pgrant_aaaaaaaaaaaaaaaa";
    const GRANT_B: &str = "wc_pgrant_bbbbbbbbbbbbbbbb";
    const CLIENT_A: &str = "project-grant-a-runner";
    const CLIENT_B: &str = "project-grant-b-runner";
    const INSTANCE_A: &str = "inst-project-grant-a";
    const INSTANCE_B: &str = "inst-project-grant-b";
    const PROJECT_A: &str = "project-a";
    const PROJECT_B: &str = "project-b";

    let runtime = test_runtime();
    let runner_auth = |grant: &str, client_id: &str| crate::auth::AuthContext {
        kind: crate::auth::AuthKind::AgentToken,
        username: Some("local-owner".to_string()),
        role: Some("agent".to_string()),
        token_kind: Some("agent".to_string()),
        allowed_client_id: Some(client_id.to_string()),
        project_grant_id: Some(grant.to_string()),
        ..crate::auth::AuthContext::new(crate::auth::AuthKind::AgentToken)
    };
    let registration = |client_id: &str, instance_id: &str| {
        crate::test_support::current_runner_registration(RunnerRegisterRequest {
            computer_session_availability: None,
            computer_control_epoch: None,
            process_started_at: None,
            build: None,
            job_concurrency_limit: None,
            job_inventory: None,
            coding_agent_providers: None,
            coding_agent_inventory: None,
            client_id: client_id.to_string(),
            runner_instance_id: instance_id.to_string(),
            runner_protocol_generation: crate::runner_protocol::RUNNER_PROTOCOL_GENERATION_V2,
            display_name: Some(client_id.to_string()),
            owner: Some("local-owner".to_string()),
            hostname: None,
            host_context: None,
            capabilities: RunnerCapabilities::default(),
            policy: None,
        })
    };
    let project = |id: &str, path: &str| RunnerProjectSummary {
        deferred_root_path: None,
        registration_incarnation: None,
        id: id.to_string(),
        name: Some(id.to_string()),
        path: path.to_string(),
        allow_patch: true,
        kind: Some("repo".to_string()),
        registration_source: None,
        description: None,
        hooks: Vec::new(),
        disabled: false,
        revision: None,
        root_fingerprint: None,
        lineage: None,
        git_branch: None,
        git_head: None,
        git_dirty: None,
        updated_at: 1,
        shell_profile: None,
    };

    let runner_a = runner_auth(GRANT_A, CLIENT_A);
    let runner_b = runner_auth(GRANT_B, CLIENT_B);
    let access_a = crate::runner_http::runner_access_from_auth(Some(&runner_a)).unwrap();
    let access_b = crate::runner_http::runner_access_from_auth(Some(&runner_b)).unwrap();
    runtime
        .runner_registry
        .register_with_auth(registration(CLIENT_A, INSTANCE_A), Some(&access_a))
        .await
        .unwrap();
    runtime
        .runner_registry
        .register_with_auth(registration(CLIENT_B, INSTANCE_B), Some(&access_b))
        .await
        .unwrap();
    crate::test_support::apply_project_inventory_snapshot(
        &runtime.runner_registry,
        CLIENT_A,
        INSTANCE_A,
        vec![project(PROJECT_A, "/tmp/project-grant-a")],
    )
    .await;
    crate::test_support::apply_project_inventory_snapshot(
        &runtime.runner_registry,
        CLIENT_B,
        INSTANCE_B,
        vec![project(PROJECT_B, "/tmp/project-grant-b")],
    )
    .await;

    let project_credential = crate::auth::shared_key::project_credential_context(GRANT_A);
    let project_share_oauth = crate::auth::AuthContext {
        kind: crate::auth::AuthKind::OAuth2Token,
        api_key_id: Some("oauth-project-share".to_string()),
        role: Some("project".to_string()),
        scopes: crate::auth::PROJECT_SHARE_OAUTH_SCOPES
            .iter()
            .map(|scope| (*scope).to_string())
            .collect(),
        token_kind: Some(crate::auth::PROJECT_SHARE_OAUTH_TOKEN_KIND.to_string()),
        allowed_client_id: Some("project-share-oauth-client".to_string()),
        project_grant_id: Some(GRANT_A.to_string()),
        ..crate::auth::AuthContext::new(crate::auth::AuthKind::OAuth2Token)
    };
    assert!(project_share_oauth.is_oauth_project_subject());

    for (label, auth) in [
        ("project credential", &project_credential),
        ("project-share oauth", &project_share_oauth),
    ] {
        let runners = runtime
            .dispatch_with_auth(
                crate::tool_runtime::ToolCall::from_tool_name(
                    "list_runners",
                    json!({"summary_only": true}),
                )
                .unwrap(),
                Some(auth),
            )
            .await;
        assert!(runners.success, "{label}: {:?}", runners.error);
        let runner_ids = runners.output["runners"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|runner| runner["client_id"].as_str())
            .collect::<Vec<_>>();
        assert_eq!(runner_ids, vec![CLIENT_A], "{label}");

        let projects = runtime
            .dispatch_with_auth(
                crate::tool_runtime::ToolCall::from_tool_name(
                    "list_projects",
                    json!({"summary_only": true}),
                )
                .unwrap(),
                Some(auth),
            )
            .await;
        assert!(projects.success, "{label}: {:?}", projects.error);
        let project_ids = projects.output["projects"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|project| project["id"].as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            project_ids,
            vec![format!("agent:{CLIENT_A}:{PROJECT_A}")],
            "{label}"
        );

        for guessed in [
            format!("agent:{CLIENT_B}:{PROJECT_B}"),
            PROJECT_B.to_string(),
            "definitely-missing-project".to_string(),
        ] {
            let denied = runtime
                .dispatch_with_auth(
                    crate::tool_runtime::ToolCall::ReadFiles {
                        project: guessed.clone(),
                        items: vec![crate::tool_runtime::ReadFilesItem {
                            path: "README.md".to_string(),
                            start_line: None,
                            limit: None,
                            expected_read_revision: None,
                        }],
                        session_id: None,
                        with_line_numbers: None,
                        max_result_bytes: None,
                    },
                    Some(auth),
                )
                .await;
            assert!(
                !denied.success,
                "{label}: guessed {guessed} unexpectedly routed"
            );
            assert_eq!(denied.output["error_kind"], "unknown_project", "{label}");
            let error = denied.error.unwrap_or_default();
            assert!(!error.contains("owned by"), "{label}: {error}");
            assert!(!error.contains("belongs to"), "{label}: {error}");
            assert!(!error.contains("/tmp/project-grant-b"), "{label}: {error}");
        }

        let exact_path = runtime
            .resolve_or_register_project(
                CLIENT_A.to_string(),
                "/tmp/project-grant-a".to_string(),
                Some(auth),
            )
            .await;
        assert!(exact_path.success, "{label}: {:?}", exact_path.error);
        assert_eq!(
            exact_path.output["outcome"], "reused_existing_registration",
            "{label}"
        );
        assert_eq!(exact_path.output["registered"], false, "{label}");

        for (operation, result) in [
            (
                "resolve sibling path",
                runtime
                    .resolve_or_register_project(
                        CLIENT_A.to_string(),
                        "/tmp/project-grant-sibling".to_string(),
                        Some(auth),
                    )
                    .await,
            ),
            (
                "prepare worktree from sibling path",
                runtime
                    .prepare_managed_worktree(
                        CLIENT_A.to_string(),
                        "/tmp/project-grant-sibling".to_string(),
                        None,
                        "grant-scope-test-op".to_string(),
                        None,
                        None,
                        None,
                        Some(auth),
                    )
                    .await,
            ),
            (
                "work_on_project sibling path",
                runtime
                    .dispatch_with_auth(
                        crate::tool_runtime::ToolCall::from_tool_name(
                            "work_on_project",
                            json!({
                                "client_id": CLIENT_A,
                                "path": "/tmp/project-grant-sibling",
                                "mode": "checkout",
                                "instruction": "must not expand the ProjectGrant registry"
                            }),
                        )
                        .unwrap(),
                        Some(auth),
                    )
                    .await,
            ),
        ] {
            assert!(
                !result.success,
                "{label}: {operation} unexpectedly succeeded"
            );
            assert_eq!(
                result.output["error_kind"], "project_registry_scope_denied",
                "{label}: {operation}: {:?}",
                result.error
            );
        }

        for (operation, call) in [
            (
                "register_project",
                crate::tool_runtime::ToolCall::from_tool_name(
                    "register_project",
                    json!({
                        "client_id": CLIENT_A,
                        "id": "sibling",
                        "name": "sibling",
                        "path": "/tmp/project-grant-sibling"
                    }),
                )
                .unwrap(),
            ),
            (
                "create_project",
                crate::tool_runtime::ToolCall::from_tool_name(
                    "create_project",
                    json!({
                        "client_id": CLIENT_A,
                        "id": "new-project",
                        "name": "new-project",
                        "path": "/tmp/project-grant-new"
                    }),
                )
                .unwrap(),
            ),
            (
                "unregister_project",
                crate::tool_runtime::ToolCall::from_tool_name(
                    "unregister_project",
                    json!({
                        "project": format!("agent:{CLIENT_A}:{PROJECT_A}"),
                        "expected_revision": "revision-does-not-matter"
                    }),
                )
                .unwrap(),
            ),
        ] {
            let denied = runtime.dispatch_with_auth(call, Some(auth)).await;
            assert!(
                !denied.success,
                "{label}: {operation} unexpectedly succeeded"
            );
            assert_eq!(
                denied.output["error_kind"], "project_registry_scope_denied",
                "{label}: {operation}: {:?}",
                denied.error
            );
        }

        let gateway_list = handle_mcp_request(
            &runtime,
            rpc(
                "tools/call",
                Some(Value::from(4100)),
                mcp_2026_params(json!({
                    "name": crate::mcp::tools::ADAPTIVE_RUNTIME_GATEWAY_TOOL_NAME,
                    "arguments": {
                        "tool": "list_projects",
                        "arguments": {"summary_only": true}
                    }
                })),
            ),
            Some(auth),
        )
        .await;
        let McpOutcome::Ok(gateway_list) = gateway_list else {
            panic!("{label}: expected gateway list_projects result");
        };
        assert_eq!(gateway_list["result"]["isError"], false, "{label}");
        let gateway_ids = gateway_list["result"]["structuredContent"]["output"]["projects"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|project| project["id"].as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            gateway_ids,
            vec![format!("agent:{CLIENT_A}:{PROJECT_A}")],
            "{label}: gateway widened ProjectGrant visibility"
        );

        let gateway_denied = handle_mcp_request(
            &runtime,
            rpc(
                "tools/call",
                Some(Value::from(4101)),
                mcp_2026_params(json!({
                    "name": crate::mcp::tools::ADAPTIVE_RUNTIME_GATEWAY_TOOL_NAME,
                    "arguments": {
                        "tool": "read_files",
                        "arguments": {
                            "project": format!("agent:{CLIENT_B}:{PROJECT_B}"),
                            "items": [{"path": "README.md"}]
                        }
                    }
                })),
            ),
            Some(auth),
        )
        .await;
        let McpOutcome::Ok(gateway_denied) = gateway_denied else {
            panic!("{label}: expected canonical gateway tool result");
        };
        assert_eq!(gateway_denied["result"]["isError"], true, "{label}");
        assert_eq!(
            gateway_denied["result"]["structuredContent"]["output"]["error_kind"],
            "unknown_project",
            "{label}"
        );
        let rendered = serde_json::to_string(&gateway_denied).unwrap();
        assert!(!rendered.contains("owned by"), "{label}: {rendered}");
        assert!(!rendered.contains("belongs to"), "{label}: {rendered}");
        assert!(
            !rendered.contains("/tmp/project-grant-b"),
            "{label}: {rendered}"
        );
    }
}

#[tokio::test]
async fn mcp_tools_call_unknown_tool_is_bad_request() {
    let runtime = test_runtime();
    let outcome = handle_mcp_request(
        &runtime,
        rpc(
            "tools/call",
            Some(Value::from(5)),
            json!({"name": "no_such_tool", "arguments": {}}),
        ),
        None,
    )
    .await;
    match outcome {
        McpOutcome::BadRequest(value) => {
            assert_eq!(value["error"]["code"], -32602);
            assert!(value["error"]["message"]
                .as_str()
                .unwrap()
                .contains("no_such_tool"));
        }
        other => panic!("expected BadRequest, got {:?}", other),
    }
}

#[tokio::test]
async fn mcp_2026_control_sidecars_require_reviewed_operations_and_keep_closed_schema() {
    let temp = tempfile::tempdir().unwrap();
    let db =
        std::sync::Arc::new(crate::db::Database::open(&temp.path().join("sidecars.db")).unwrap());
    let runtime = test_runtime().with_communication_database(db);
    let goal = runtime.create_goal_with_plan(
        None,
        crate::db::NewGoal {
            title: "MCP sidecar".into(),
            objective: "Prove wrapper stripping".into(),
            controller_agent_id: None,
            completion_conditions: vec!["contract verified".into()],
            steps: vec![crate::db::NewGoalStep {
                id: "inspect".into(),
                title: "inspect".into(),
            }],
            idempotency_key: "create".into(),
        },
    );
    assert!(goal.success);
    let goal_id = &goal.output["goal"]["summary"]["goal_id"];
    let control = json!({"before": {"goal_progress": {
        "goal_id": goal_id, "expected_revision": 1, "completed_step_ids": ["inspect"],
        "summary": "already inspected", "idempotency_key": "checkpoint"
    }}});
    let mut arguments = json!({
        "tool": "list_projects",
        "arguments": {},
        "_wc": {"control": control.clone()}
    });
    let outcome = handle_mcp_request(
        &runtime,
        rpc(
            "tools/call",
            Some(json!(601)),
            mcp_2026_params(json!({"name": "call_runtime_tool", "arguments": arguments})),
        ),
        None,
    )
    .await;
    let McpOutcome::BadRequest(value) = outcome else {
        panic!("review-required Goal mutation must use its own callable")
    };
    assert!(value["error"]["message"]
        .as_str()
        .unwrap()
        .starts_with("direct_host_review_required: 'checkpoint_goal'"));
    assert_eq!(
        runtime
            .get_goal(None, goal_id.as_str().unwrap().to_string())
            .output["goal"]["summary"]["revision"],
        1
    );

    arguments = json!({
        "tool": "list_projects",
        "arguments": {"_wc": {"control": control.clone()}}
    });
    let rejected_inner = handle_mcp_request(
        &runtime,
        rpc(
            "tools/call",
            Some(json!(602)),
            mcp_2026_params(json!({"name": "call_runtime_tool", "arguments": arguments})),
        ),
        None,
    )
    .await;
    let McpOutcome::BadRequest(value) = rejected_inner else {
        panic!("inner _wc must reject ambiguity")
    };
    assert!(value["error"]["message"]
        .as_str()
        .unwrap()
        .contains("canonical business arguments only"));

    let rejected = handle_mcp_request(
        &runtime,
        rpc(
            "tools/call",
            Some(json!(603)),
            mcp_2026_params(json!({"name": "call_runtime_tool", "arguments": {
                "tool": "list_projects",
                "arguments": {},
                "_wc": {"control": {"before": {"unknown_private_value": {}}}}
            }})),
        ),
        None,
    )
    .await;
    let McpOutcome::BadRequest(value) = rejected else {
        panic!("closed envelope must reject")
    };
    assert!(!value.to_string().contains("unknown_private_value"));

    let mut payload = json!({"tools": [
        {"name": "get_goal", "inputSchema": webcodex_tool_contracts::input_schema_for_tool("get_goal"), "outputSchema": crate::tool_runtime::registry::output_schema_for_tool("get_goal")},
        {"name": "sync_goal_plan", "inputSchema": webcodex_tool_contracts::input_schema_for_tool("sync_goal_plan")}
    ]});
    add_stateless_workflow_recorder_metadata(&mut payload);
    assert_eq!(
        payload["tools"][0]["inputSchema"]["properties"]["_wc"]["properties"]["control"]
            ["properties"]["before"]["maxProperties"],
        1
    );
    assert!(payload["tools"][1]["inputSchema"]["properties"]
        .get("_wc")
        .is_none());
    assert!(
        webcodex_tool_contracts::input_schema_for_tool("get_goal")["properties"]
            .get("_wc")
            .is_none()
    );
}

#[tokio::test]
async fn compact_bootstrap_reuses_canonical_description_with_request_local_context_schema() {
    let runtime = test_runtime_with_mcp_settings(true, false);
    let canonical = webcodex_tool_contracts::lookup_tool_definition("work_on_project")
        .unwrap()
        .model_spec
        .unwrap()
        .description;
    let schema = webcodex_tool_contracts::input_schema_for_tool("work_on_project");
    for modern in [false, true] {
        let params = if modern {
            mcp_2026_params(json!({}))
        } else {
            json!({})
        };
        let McpOutcome::Ok(body) =
            handle_mcp_request(&runtime, rpc("tools/list", Some(json!(8000)), params), None).await
        else {
            panic!("tools/list");
        };
        let tool = body["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == "work_on_project")
            .unwrap();
        assert!(tool.pointer("/inputSchema/properties/_wc").is_some());
        if !modern {
            super::cli::business_schema_without_sidecars(&tool["inputSchema"]);
        }
        let description = tool["description"].as_str().unwrap();
        assert!(description.starts_with(canonical));
        assert_eq!(
            description,
            crate::mcp::discovery::bootstrap_description(modern)
        );
        assert_eq!(description.contains("_wc.context"), modern);
        assert_eq!(description.contains("read_files"), !modern);
        let arguments =
            json!({"name":"read_tool_manifest","arguments":{"tool_name":"work_on_project"}});
        let params = if modern {
            mcp_2026_params(arguments)
        } else {
            arguments
        };
        let McpOutcome::Ok(manifest) =
            handle_mcp_request(&runtime, rpc("tools/call", Some(json!(8001)), params), None).await
        else {
            panic!("exact bootstrap Manifest");
        };
        assert_eq!(
            manifest["result"]["structuredContent"]["output"]["description"],
            description
        );
        assert_eq!(
            tool["inputSchema"]["properties"]["include_extension_catalog"]["default"],
            schema["properties"]["include_extension_catalog"]["default"]
        );
    }
}

#[tokio::test]
async fn mcp_compact_general_workflow_preserves_recovery_and_business_schemas() {
    use crate::mcp::discovery::TOOL_DESCRIPTION_MAX_CHARS;
    let full_runtime = test_runtime_with_mcp_settings(false, false);
    let compact_runtime = test_runtime_with_mcp_settings(true, false);
    for modern in [false, true] {
        let params = if modern {
            mcp_2026_params(json!({}))
        } else {
            json!({})
        };
        let mut lists = Vec::new();
        for runtime in [&full_runtime, &compact_runtime] {
            let McpOutcome::Ok(body) = handle_mcp_request(
                runtime,
                rpc("tools/list", Some(json!(8002)), params.clone()),
                None,
            )
            .await
            else {
                panic!("tools/list modern={modern}");
            };
            lists.push(body["result"]["tools"].as_array().unwrap().clone());
        }
        for name in [
            "work_on_project",
            "edit_project_files",
            "run_process",
            "run_shell",
            "run_script",
        ] {
            let full = lists[0].iter().find(|tool| tool["name"] == name).unwrap();
            let compact = lists[1].iter().find(|tool| tool["name"] == name).unwrap();
            let description = compact["description"].as_str().unwrap();
            if name == "work_on_project" {
                assert_eq!(
                    description,
                    crate::mcp::discovery::bootstrap_description(modern)
                );
            } else {
                assert!(description.chars().count() <= TOOL_DESCRIPTION_MAX_CHARS);
            }
            assert_eq!(compact["annotations"], full["annotations"], "{name}");
            let mut schemas = [full["inputSchema"].clone(), compact["inputSchema"].clone()];
            for schema in &mut schemas {
                // Existing protocol-wrapper compaction is independent of business
                // fields, revision fences, language choices and resource limits.
                schema["properties"].as_object_mut().unwrap().remove("_wc");
                strip_description_text(schema);
            }
            assert_eq!(schemas[0], schemas[1], "{name} modern={modern}");
            if name.starts_with("run_") {
                for phrase in [
                    "literal argv",
                    "shell grammar",
                    "returned Job",
                    "continuation",
                    "Never redispatch",
                    "observe_jobs for Job recovery",
                    "outcome_unknown",
                    "replacement cannot inherit",
                ] {
                    assert!(description.contains(phrase), "{name}: missing {phrase}");
                }
                assert_eq!(description, full["description"].as_str().unwrap());
            }
            if name == "edit_project_files" {
                for phrase in [
                    "one change per file",
                    "expected_read_revision",
                    "can omit revision",
                    "write/delete/rename",
                    "positional/bulk",
                    "reject stale",
                    "preflight",
                    "Runner rechecks source",
                    "Ambiguity fails closed",
                    "read_files recovery",
                    "Unknown effects: inspect before writing",
                ] {
                    assert!(
                        description.contains(phrase),
                        "missing {phrase}: {description}"
                    );
                }
            }
        }
    }
}

#[tokio::test]
async fn mcp_published_validation_success_sparse_schema_contract() {
    let runtime = test_runtime_with_mcp_settings(false, true);
    let McpOutcome::Ok(value) = handle_mcp_request(
        &runtime,
        rpc("tools/list", Some(json!(8001)), mcp_2026_params(json!({}))),
        None,
    )
    .await
    else {
        panic!("tools/list failed");
    };
    let tools = value["result"]["tools"].as_array().unwrap();
    let published = &tools
        .iter()
        .find(|tool| tool["name"] == "project_validate")
        .expect("project_validate must be the published validation descriptor")["outputSchema"];
    for output in [
        json!({
            "adapter":"cargo_check",
            "validation_target_id":"target:0123456789abcdef01234567",
            "source_state":{"freshness":"unproven","observed_mutation_fence":"uncrossed"}
        }),
        json!({
            "adapter":"cargo_test",
            "validation_target_id":"target:0123456789abcdef01234567",
            "tests_run_count":28,
            "stdout_lines":2,
            "stdout_tail":"running 28 tests\ntest result: ok. 28 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n",
            "source_state":{"freshness":"unproven","observed_mutation_fence":"uncrossed"}
        }),
    ] {
        let mut wire = json!({"success":true,"error":null,"output":output});
        crate::tool_runtime::startup_brief::validate_schema_instance_for_test(&wire, published)
            .unwrap();
        wire["output"]["tests_failed"] = json!(0);
        assert!(
            crate::tool_runtime::startup_brief::validate_schema_instance_for_test(&wire, published)
                .is_err(),
            "project_validate"
        );
    }
}

#[tokio::test]
async fn mcp_skill_safe_continuation_executes_projected_gateway_and_preserves_legacy_admission() {
    use webcodex_workspace::file_read_range::{self, EffectiveRange};

    // Drive the real MCP/kernel path; only the Runner's bounded file I/O is a fixture.
    async fn call_with_skill_runner(runtime: &ToolRuntime, params: Value) -> Value {
        let call = tokio::spawn({
            let runtime = runtime.clone();
            async move {
                let mut auth = crate::auth::AuthContext::new(crate::auth::AuthKind::Bootstrap);
                auth.is_bootstrap = true;
                handle_mcp_request(
                    &runtime,
                    rpc("tools/call", Some(json!(9120)), params),
                    Some(&auth),
                )
                .await
            }
        });
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        while !call.is_finished() {
            assert!(
                tokio::time::Instant::now() < deadline,
                "MCP Skill fixture timed out"
            );
            let request = runtime
                .runner_registry
                .poll(RunnerPollRequest {
                    client_id: "mcp-skill-pages".to_string(),
                    runner_instance_id: "inst".to_string(),
                })
                .await
                .unwrap();
            let Some(request) = request else {
                tokio::time::sleep(std::time::Duration::from_millis(2)).await;
                continue;
            };
            let stdout = match request.kind.as_str() {
                "file_skill_list_packages" => json!({
                    "format": "webcodex.skill_package_list.v1", "entries": [{"name": "paged", "kind": "dir"}], "truncated": false,
                }),
                "file_skill_read_file" => {
                    let path = std::path::Path::new(request.cwd.as_deref().unwrap())
                        .join(request.path.as_deref().unwrap());
                    let start = request.start_line.unwrap();
                    let limit = request.end_line.unwrap() - start + 1;
                    let read = file_read_range::read_range_with_budget(
                        &path,
                        EffectiveRange::new(Some(start), Some(limit)),
                        request.max_bytes.unwrap(),
                    )
                    .unwrap();
                    json!({
                        "format": "webcodex.skill_file_read.v1", "content": read.content, "sha256": read.sha256,
                        "file_bytes": std::fs::metadata(&path).unwrap().len(), "total_lines": read.total_lines,
                        "start_line": read.start_line, "limit": read.limit, "returned_lines": read.returned_lines,
                        "end_line": read.end_line, "has_more": read.has_more, "next_start_line": read.next_start_line,
                    })
                }
                other => panic!("unexpected MCP Skill Runner operation: {other}"),
            };
            runtime
                .runner_registry
                .complete(RunnerResultRequest {
                    client_id: "mcp-skill-pages".to_string(),
                    runner_instance_id: "inst".to_string(),
                    request_id: request.request_id,
                    exit_code: Some(0),
                    stdout: Some(stdout.to_string()),
                    stderr: Some(String::new()),
                    stdout_truncated: false,
                    stderr_truncated: false,
                    duration_ms: Some(1),
                    error: None,
                })
                .await
                .unwrap();
        }
        let outcome = call.await.unwrap();
        let McpOutcome::Ok(value) = outcome else {
            panic!("MCP Skill call failed: {outcome:?}");
        };
        assert_eq!(value["result"]["isError"], false, "{value}");
        value["result"]["structuredContent"]["output"].clone()
    }

    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join(".agents/skills/paged");
    std::fs::create_dir_all(&directory).unwrap();
    let definition = format!(
        "---\nname: paged\ndescription: Paged MCP guidance\n---\n{}",
        (0..405)
            .map(|n| format!("guidance-{n}\n"))
            .collect::<String>()
    );
    std::fs::write(directory.join("SKILL.md"), &definition).unwrap();
    let runtime = test_runtime_with_mcp_settings(false, false);
    runtime
        .runner_registry
        .register(crate::test_support::runner_registration(
            "mcp-skill-pages",
            "inst",
            RunnerCapabilities {
                file_read: true,
                ..Default::default()
            },
        ))
        .await
        .unwrap();
    crate::test_support::apply_project_inventory_snapshot(
        &runtime.runner_registry,
        "mcp-skill-pages",
        "inst",
        vec![serde_json::from_value::<RunnerProjectSummary>(
            json!({"id": "demo", "path": root.path(), "updated_at": 1}),
        )
        .unwrap()],
    )
    .await;
    let project = crate::tool_runtime::runner_project_runtime_id("mcp-skill-pages", "demo");
    for modern in [false, true] {
        let params = if modern {
            mcp_2026_params(json!({}))
        } else {
            json!({})
        };
        let outcome =
            handle_mcp_request(&runtime, rpc("tools/list", Some(json!(9119)), params), None).await;
        let McpOutcome::Ok(value) = outcome else {
            panic!("Skill discovery failed: {outcome:?}");
        };
        let schema = &value["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == "load_skill")
            .unwrap()["outputSchema"];
        let serialized = schema.to_string();
        assert_eq!(serialized.contains("\"suggested_call\""), modern);
        if modern {
            assert!(serialized.contains("\"const\":\"call_runtime_tool\""));
            assert!(serialized.contains("\"const\":\"read_skill_file\""));
        }
    }
    let load = json!({"name": "load_skill", "arguments": {"project": project, "name": "paged"}});
    let first = call_with_skill_runner(&runtime, mcp_2026_params(load.clone())).await;
    let suggested = &first["suggested_call"];
    assert_eq!(suggested["tool"], "call_runtime_tool");
    assert_eq!(suggested["follow_up_kind"], "mechanically_followable");
    assert_eq!(suggested["arguments"]["tool"], "read_skill_file");
    let inner = &suggested["arguments"]["arguments"];
    assert_eq!(
        inner,
        &json!({
            "project": project, "skill_id": first["skill_id"], "path": "SKILL.md", "start_line": 401, "limit": 400,
            "expected_definition_revision": first["definition_revision"], "expected_resource_sha256": first["sha256"],
        })
    );
    let last = call_with_skill_runner(
        &runtime,
        mcp_2026_params(json!({"name": suggested["tool"], "arguments": suggested["arguments"]})),
    )
    .await;
    assert_eq!(last["has_more"], false);
    assert!(last.get("suggested_call").is_none());
    assert_eq!(last["sha256"], first["sha256"]);
    assert_eq!(
        format!(
            "{}\n{}",
            first["text"].as_str().unwrap(),
            last["text"].as_str().unwrap()
        ),
        definition.trim_end_matches('\n')
    );

    let legacy = call_with_skill_runner(&runtime, load).await;
    assert_eq!(legacy["has_more"], true);
    assert!(legacy.get("suggested_call").is_none());
    let denied = handle_mcp_request(
        &runtime,
        rpc(
            "tools/call",
            Some(json!(9121)),
            json!({
                "name": suggested["tool"], "arguments": suggested["arguments"],
            }),
        ),
        None,
    )
    .await;
    let McpOutcome::Ok(denied) = denied else {
        panic!("expected structured legacy gateway denial: {denied:?}");
    };
    assert_eq!(denied["result"]["isError"], true);
    let rejection = &denied["result"]["structuredContent"];
    assert_eq!(rejection["success"], false);
    assert_eq!(rejection["output"]["error_kind"], "unknown_tool");
    assert_eq!(rejection["output"]["execution_state"], "not_started");
    assert_eq!(rejection["output"]["state_changed"], false);
    assert!(rejection["output"].get("text").is_none());
}
