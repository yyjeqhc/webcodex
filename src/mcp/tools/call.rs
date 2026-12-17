//! Ordered MCP call pipeline: resolve the adapter envelope, route specialized
//! gateways or admit a runtime call, execute once, then project its response.
use super::*;

mod response;
mod specialized;
mod surface;
use response::RuntimeResponse;
use surface::RuntimeSurface;

struct CallContext<'a> {
    runtime: &'a ToolRuntime,
    surface: crate::mcp::request_policy::McpSurface,
    exposure: crate::mcp::tool_exposure::ToolExposure,
    default_project: Option<&'a str>,
    text_json_compat: bool,
    id: Option<Value>,
    auth: Option<&'a AuthContext>,
    stateless_2026: bool,
    app_enabled: bool,
    server_mcp_apps_enabled: bool,
    host_file_import_trust: HostFileImportTrust,
    window: Option<&'a crate::client_window::ClientWindow>,
}

struct CallDiagnostics<'a> {
    lifecycle: Option<&'a mut ToolRequestLifecycle>,
    model_ergonomics_out: Option<&'a mut Option<ModelErgonomicsRecord>>,
    correlation_out: Option<&'a mut crate::tool_runtime::ToolCallCorrelation>,
}

struct ParsedCall {
    params: McpToolCallParams,
    invocation: McpInvocationEnvelope,
    raw_mcp_arguments: Value,
    via_adaptive_runtime_gateway: bool,
    app_call_id: Option<String>,
    result_presentation: McpToolResultPresentation,
}

/// Frame an already-denied tools/call scope check without dispatching or granting authority.
fn tool_scope_denied(
    context: &CallContext<'_>,
    lifecycle: Option<&ToolRequestLifecycle>,
    required_scope: Option<&'static str>,
    description: impl Into<String>,
) -> McpOutcome {
    let description = description.into();
    let fixed_credential = context.auth.is_some_and(|auth| !auth.is_oauth_token());
    if let Some(lifecycle) = lifecycle {
        lifecycle.dispatch_failed("forbidden");
        lifecycle.dispatch_finished(
            fixed_credential,
            Some(false),
            if fixed_credential {
                "tool_error"
            } else {
                "forbidden"
            },
        );
    }
    if !fixed_credential {
        return scope_forbidden(context.auth, required_scope, description);
    }
    let recovery = match context.auth.map(|auth| auth.kind) {
        Some(crate::auth::AuthKind::ApiToken) =>
            "Use a token issued with the required scope; this fixed token cannot add scopes through OAuth.",
        Some(crate::auth::AuthKind::SharedKey) =>
            "Check the shared-key connection identity and its fixed permission profile; use an authorized credential.",
        Some(crate::auth::AuthKind::ProjectCredential) =>
            "Check the project credential grant with its issuer; use an authorized credential.",
        _ => "Check the current connection identity and permissions; use an authorized credential.",
    };
    let mut output = json!({
        "error_kind": "insufficient_scope",
        "execution_started": false,
        "recovery": recovery,
    });
    let missing_scope = if let Some(scope) = required_scope {
        output["missing_scope"] = json!(scope);
        format!("missing_scope={scope}; ")
    } else {
        String::new()
    };
    let result = ToolResult::err_with_output(
        format!(
            "insufficient_scope: {missing_scope}execution_started=false. {description}. {recovery}"
        ),
        output,
    );
    // Keep isError=true even for OpenAI structured-failure compatibility.
    // Hosts that hide structuredContent on errors still receive every failure fact in text.
    let result = mcp_runtime_tool_result_fallback(
        result,
        context.text_json_compat,
        McpToolResultPresentation::Standard,
    );
    McpOutcome::Ok(rpc_result(
        context.id.clone(),
        if context.stateless_2026 {
            mcp_stateless_result(result, false)
        } else {
            result
        },
    ))
}

pub(in crate::mcp) async fn handle_call(
    runtime: &ToolRuntime,
    request_params: Value,
    id: Option<Value>,
    auth: Option<&AuthContext>,
    stateless_2026: bool,
    app_enabled: bool,
    server_mcp_apps_enabled: bool,
    host_file_import_trust: HostFileImportTrust,
    window: Option<&crate::client_window::ClientWindow>,
    lifecycle: Option<&mut ToolRequestLifecycle>,
    model_ergonomics_out: Option<&mut Option<ModelErgonomicsRecord>>,
    correlation_out: Option<&mut crate::tool_runtime::ToolCallCorrelation>,
    surface: crate::mcp::request_policy::McpSurface,
    default_project: Option<&str>,
    text_json_compat: bool,
) -> McpOutcome {
    if let Some(name) = request_params.get("name").and_then(Value::as_str) {
        if super::super::workbench::is_adapter_tool(name) {
            if !stateless_2026 || !server_mcp_apps_enabled {
                return McpOutcome::BadRequest(rpc_error(
                    id,
                    -32602,
                    "Workbench App operation is unavailable",
                ));
            }
            let result = super::super::workbench::call(
                runtime,
                name,
                request_params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({})),
                auth,
                window,
            )
            .await;
            let success = result.success;
            if let Some(lc) = lifecycle.as_deref() {
                lc.dispatch_finished(
                    success,
                    Some(success),
                    if success { "success" } else { "tool_error" },
                );
            }
            let mut framed =
                mcp_runtime_tool_result_fallback(result, true, McpToolResultPresentation::Standard);
            attach_app_tool_content_fallback(&mut framed);
            return McpOutcome::Ok(rpc_result(id, mcp_stateless_result(framed, false)));
        }
    }
    let context = CallContext {
        runtime,
        surface,
        exposure: runtime
            .runtime_info
            .mcp_tool_exposure
            .resolve(surface, auth),
        default_project,
        text_json_compat,
        id,
        auth,
        stateless_2026,
        app_enabled,
        server_mcp_apps_enabled,
        host_file_import_trust,
        window,
    };
    let mut diagnostics = CallDiagnostics {
        lifecycle,
        model_ergonomics_out,
        correlation_out,
    };
    let call = match ParsedCall::prepare(&context, &mut diagnostics, request_params).await {
        Ok(call) => call,
        Err(outcome) => return outcome,
    };
    match call.params.name.as_str() {
        crate::mcp_gateway::MCP_TOOL_NAME => {
            return specialized::local_mcp(&context, &mut diagnostics, call).await
        }
        crate::plugin_gateway::PLUGIN_TOOL_NAME => {
            return specialized::plugin(&context, &mut diagnostics, call).await
        }
        crate::ssh_resource_gateway::SSH_RESOURCE_TOOL_NAME
            if call.via_adaptive_runtime_gateway =>
        {
            return specialized::ssh_resource(&context, &mut diagnostics, call).await
        }
        _ => {}
    }
    let prepared = match PreparedRuntimeCall::prepare(&context, &mut diagnostics, call) {
        Ok(prepared) => prepared,
        Err(outcome) => return outcome,
    };
    prepared.run(&context, &mut diagnostics).await
}

// Some ChatGPT sessions retain diagnostic names after discovery changes.
// Only direct Adaptive calls and their exact manifest lookups use this map.
fn cached_diagnostic_name(name: &str) -> Option<&'static str> {
    match name {
        "runtime_status" => Some("get_runtime_status"),
        "tool_manifest" => Some("read_tool_manifest"),
        _ => None,
    }
}

impl ParsedCall {
    async fn prepare(
        context: &CallContext<'_>,
        diagnostics: &mut CallDiagnostics<'_>,
        request_params: Value,
    ) -> Result<Self, McpOutcome> {
        let stateless_2026 = context.stateless_2026;
        let app_enabled = context.app_enabled;
        let id = context.id.clone();
        let lifecycle = &mut diagnostics.lifecycle;
        let cli = context.surface == crate::mcp::request_policy::McpSurface::Cli;
        let result_presentation = if cli {
            McpToolResultPresentation::Standard
        } else {
            McpToolResultPresentation::from_request_params(&request_params)
        };
        if let (Some(lc), Some(name), Some(arguments)) = (
            lifecycle.as_deref(),
            request_params.get("name").and_then(Value::as_str),
            request_params.get("arguments"),
        ) {
            lc.capture_request_diagnostic(name, arguments);
        }
        let mut params: McpToolCallParams = match serde_json::from_value(request_params) {
            Ok(params) => params,
            Err(e) => {
                return Err(McpOutcome::BadRequest(rpc_error(
                    id,
                    -32602,
                    format!("Invalid params: {}", e),
                )));
            }
        };
        // OpenAI's search contract is a host-only adapter. It composes the ordinary
        // authorized resource service and never becomes a generic runtime gateway.
        if params.name == "search_mentions" {
            return Err(search_mentions(context, params.arguments).await);
        }
        let app_call_id = if stateless_2026 && is_diagnostic_app_tool_name(&params.name) {
            match strip_agent_continuation_app_call_id(&mut params.arguments) {
                Ok(app_call_id) => app_call_id,
                Err(message) => {
                    if let Some(lc) = lifecycle.as_deref() {
                        lc.dispatch_failed("invalid_arguments");
                        lc.dispatch_finished(false, Some(false), "invalid_arguments");
                    }
                    return Err(McpOutcome::BadRequest(rpc_error(id, -32602, message)));
                }
            }
        } else {
            None
        };
        if let Some(lc) = lifecycle.as_deref_mut() {
            lc.set_app_call_id(app_call_id.clone());
        }
        // Preserve the model-supplied direct MCP arguments for full tracing before
        // adapter-owned invocation metadata is removed. Specialized gateways keep
        // their existing bounded audit projections below.
        let raw_mcp_arguments = params.arguments.clone();
        if context.surface == crate::mcp::request_policy::McpSurface::Adaptive {
            if let Some(name) = cached_diagnostic_name(&params.name) {
                params.name = name.into();
            }
            if params.name == "read_tool_manifest" {
                if let Some(Value::String(target)) = params.arguments.get_mut("tool_name") {
                    if let Some(name) = cached_diagnostic_name(target) {
                        *target = name.into();
                    }
                }
            }
        }
        let via_adaptive_runtime_gateway = params.name == ADAPTIVE_RUNTIME_GATEWAY_TOOL_NAME;
        if cli && params.arguments.get("_wc").is_some() {
            return Err(McpOutcome::BadRequest(rpc_error(
                id,
                -32602,
                "Invocation sidecars are unavailable on the execution-only CLI surface",
            )));
        }
        if cli {
            if let Some(key) =
                crate::mcp::cli::unavailable_argument(&params.name, &params.arguments)
            {
                return Err(McpOutcome::BadRequest(rpc_error(
                    id,
                    -32602,
                    format!("{key} is unavailable on the execution-only CLI surface"),
                )));
            }
        }
        let invocation = match parse_mcp_invocation_envelope(
            &params.name,
            &mut params.arguments,
            stateless_2026 && !cli,
        ) {
            Ok(invocation) => invocation,
            Err(message) => {
                if let Some(lc) = lifecycle.as_deref() {
                    lc.dispatch_failed("invalid_arguments");
                    lc.dispatch_finished(false, Some(false), "invalid_arguments");
                }
                return Err(McpOutcome::BadRequest(rpc_error(id, -32602, message)));
            }
        };
        if invocation
            .metadata
            .control
            .as_ref()
            .is_some_and(|sidecars| {
                sidecars
                    .canonical_tools()
                    .any(|name| !context.exposure.allows(name))
            })
        {
            return Err(McpOutcome::BadRequest(rpc_error(
                id,
                -32602,
                "Control operation is unavailable on the configured MCP tool surface",
            )));
        }
        if via_adaptive_runtime_gateway {
            let (target, arguments) =
                match unwrap_adaptive_runtime_gateway_arguments(params.arguments) {
                    Ok(target) => target,
                    Err(message) => {
                        return Err(McpOutcome::BadRequest(rpc_error(id, -32602, message)));
                    }
                };
            if !context.exposure.allows(&target) || (cli && !crate::mcp::cli::admits(&target)) {
                return Err(McpOutcome::BadRequest(rpc_error(
                    id,
                    -32602,
                    "Tool is unavailable on the configured MCP tool surface; refresh tools/list",
                )));
            }
            match mcp_adaptive_runtime_gateway_target_route(&target, stateless_2026) {
                crate::model_surface::AdaptiveRuntimeGatewayTargetRoute::Gateway
                | crate::model_surface::AdaptiveRuntimeGatewayTargetRoute::Direct => {
                    if app_enabled && presentation::tool_requires_direct_app_presentation(&target) {
                        if let Some(lc) = lifecycle.as_deref() {
                            lc.dispatch_failed("direct_presentation_required");
                            lc.dispatch_finished(
                                false,
                                Some(false),
                                "direct_presentation_required",
                            );
                        }
                        return Err(McpOutcome::BadRequest(rpc_error(
                        id,
                        -32602,
                        format!(
                            "call_runtime_tool cannot invoke MCP App presentation tool '{target}' when MCP Apps are enabled; call '{target}' directly so the Host receives the required App resource metadata"
                        ),
                    )));
                    }
                    if let Err(message) =
                        validate_mcp_invocation_envelope_for_target(&invocation, &target)
                    {
                        if let Some(lc) = lifecycle.as_deref() {
                            lc.dispatch_failed("invalid_arguments");
                            lc.dispatch_finished(false, Some(false), "invalid_arguments");
                        }
                        return Err(McpOutcome::BadRequest(rpc_error(id, -32602, message)));
                    }
                    params.name = target;
                    params.arguments = arguments;
                }
                crate::model_surface::AdaptiveRuntimeGatewayTargetRoute::DirectOnly => {
                    if let Some(lc) = lifecycle.as_deref() {
                        lc.dispatch_failed("direct_host_review_required");
                        lc.dispatch_finished(false, Some(false), "direct_host_review_required");
                    }
                    return Err(McpOutcome::BadRequest(rpc_error(
                        id,
                        -32602,
                        format!(
                            "direct_host_review_required: '{target}' requires its own Host-reviewed callable descriptor; call_runtime_tool cannot invoke it. Refresh tools/list if the descriptor is unavailable. A Host refusal must not be retried through another route."
                        ),
                    )));
                }
                crate::model_surface::AdaptiveRuntimeGatewayTargetRoute::Unknown => {
                    if let Some(lc) = lifecycle.as_deref() {
                        lc.dispatch_failed("unknown_tool");
                        lc.dispatch_finished(false, Some(false), "unknown_tool");
                    }
                    let rendered = mcp_runtime_tool_result_fallback(
                        adaptive_runtime_gateway_unknown_target(&target),
                        context.text_json_compat,
                        result_presentation,
                    );
                    return Err(McpOutcome::Ok(rpc_result(
                        id,
                        if stateless_2026 {
                            mcp_stateless_result(rendered, false)
                        } else {
                            rendered
                        },
                    )));
                }
                crate::model_surface::AdaptiveRuntimeGatewayTargetRoute::Recursive => {
                    return Err(McpOutcome::BadRequest(rpc_error(
                    id,
                    -32602,
                    "call_runtime_tool cannot target itself through the adaptive runtime gateway",
                )));
                }
            }
        }
        if cli && (!crate::mcp::cli::admits(&params.name) || params.arguments.get("_wc").is_some())
        {
            return Err(McpOutcome::BadRequest(rpc_error(
                id,
                -32602,
                "Tool or invocation sidecar is unavailable on the execution-only CLI surface",
            )));
        }
        if cli {
            if let Some(key) = via_adaptive_runtime_gateway
                .then(|| crate::mcp::cli::unavailable_argument(&params.name, &params.arguments))
                .flatten()
            {
                return Err(McpOutcome::BadRequest(rpc_error(
                    id,
                    -32602,
                    format!("{key} is unavailable on the execution-only CLI surface"),
                )));
            }
            if params.name == "run_shell" {
                if let Some(args) = params.arguments.as_object_mut() {
                    if args.get("timeout_secs").is_none_or(Value::is_null) {
                        args.insert(
                            "timeout_secs".into(),
                            json!(crate::mcp::cli::DEFAULT_COMMAND_TIMEOUT_SECS),
                        );
                    }
                }
            }
            if matches!(params.name.as_str(), "read_files" | "search_project_texts") {
                if let Some(args) = params.arguments.as_object_mut() {
                    if args.get("max_result_bytes").is_none_or(Value::is_null) {
                        args.insert("max_result_bytes".into(), json!(45000));
                    }
                }
            }
            // Calling the destructive stop tool is explicit cancellation intent.
            // Client review and canonical Project/Job ownership checks still apply.
            if params.name == "stop_job" {
                if let Some(args) = params.arguments.as_object_mut() {
                    args.entry("confirm").or_insert(json!(true));
                }
            }
            crate::mcp::cli::apply_default_project(
                &params.name,
                &mut params.arguments,
                context.default_project,
            );
        }
        if let Some(lc) = lifecycle.as_deref_mut() {
            lc.set_tool_name(Some(params.name.clone()));
        }
        if let Some(lc) = lifecycle.as_deref() {
            lc.capture_payload_lazy("raw_arguments", || {
                if params.name == crate::plugin_gateway::PLUGIN_TOOL_NAME {
                    crate::plugin_gateway::audit_arguments(&params.arguments)
                } else if params.name == crate::ssh_resource_gateway::SSH_RESOURCE_TOOL_NAME {
                    crate::ssh_resource_gateway::audit_arguments(&params.arguments)
                } else if via_adaptive_runtime_gateway {
                    json!({"tool": params.name, "arguments_present": true})
                } else {
                    raw_mcp_arguments.clone()
                }
            });
        }
        // Emit dispatch_started only after params parse succeeds and before
        // ToolRuntime work begins.
        if let Some(lc) = lifecycle.as_deref() {
            lc.dispatch_started();
        }
        Ok(Self {
            params,
            invocation,
            raw_mcp_arguments,
            via_adaptive_runtime_gateway,
            app_call_id,
            result_presentation,
        })
    }
}

struct PreparedRuntimeCall {
    params: McpToolCallParams,
    metadata: ToolInvocationMetadata,
    session_id: Option<String>,
    response: RuntimeResponse,
}

impl PreparedRuntimeCall {
    fn prepare(
        context: &CallContext<'_>,
        diagnostics: &mut CallDiagnostics<'_>,
        call: ParsedCall,
    ) -> Result<Self, McpOutcome> {
        let ParsedCall {
            mut params,
            invocation,
            raw_mcp_arguments,
            via_adaptive_runtime_gateway,
            app_call_id,
            result_presentation,
        } = call;
        let surface = RuntimeSurface::admit(
            context,
            diagnostics,
            &mut params,
            via_adaptive_runtime_gateway,
            result_presentation,
        )?;
        let McpInvocationEnvelope {
            recording_session_selector,
            mut metadata,
        } = invocation;
        if params.name == "read_tool_manifest" {
            if context.surface == crate::mcp::request_policy::McpSurface::Cli {
                if params.arguments.is_null() {
                    params.arguments = json!({});
                }
                if let Some(arguments) = params.arguments.as_object_mut() {
                    if arguments
                        .get("include_recommended_flows")
                        .is_some_and(|v| !v.is_null() && v != &json!(false))
                    {
                        return Err(McpOutcome::BadRequest(rpc_error(
                            context.id.clone(),
                            -32602,
                            "Workflow recipes are unavailable on the execution-only CLI surface",
                        )));
                    }
                    // Workflow recipes belong to the caller, including exact manifests.
                    arguments.insert("include_recommended_flows".into(), json!(false));
                    if arguments.get("tool_name").is_none_or(Value::is_null)
                        && arguments.get("limit").is_none_or(Value::is_null)
                    {
                        arguments.insert(
                            "limit".into(),
                            json!(crate::mcp::cli::MANIFEST_DEFAULT_LIMIT),
                        );
                    }
                }
            }
            metadata.discovery_tools = Some(
                webcodex_tool_contracts::tool_definitions()
                    .filter(|definition| {
                        if context.surface == crate::mcp::request_policy::McpSurface::Cli
                            && ["tool_name", "query", "category", "intent"]
                                .iter()
                                .all(|key| params.arguments.get(*key).is_none_or(Value::is_null))
                            && !crate::mcp::cli::coding_catalog_entry(definition.name)
                        {
                            return false;
                        }
                        context.exposure.route(
                            context.surface,
                            definition.name,
                            context.stateless_2026,
                        ) != crate::model_surface::SuggestedToolCallRoute::Unavailable
                    })
                    .map(|definition| definition.name.to_owned())
                    .collect(),
            );
        }
        let runtime = context.runtime;
        let auth = context.auth;
        let stateless_2026 = context.stateless_2026;
        let id = context.id.clone();
        let lifecycle = &mut diagnostics.lifecycle;
        let model_ergonomics_out = &mut diagnostics.model_ergonomics_out;
        // From here on, the MCP boundary has established a model-visible runtime
        // tool identity. A few MCP-only validations still happen before the
        // shared ToolRuntime kernel; preserve those failed attempts in generic
        // telemetry without creating a second record for normal kernel calls.
        // Preserve omission versus explicit false before canonical bool parsing.
        if context.surface != crate::mcp::request_policy::McpSurface::Cli
            || params.name != "observe_jobs"
        {
            project_mcp_model_argument_defaults(&params.name, &mut params.arguments);
        }
        let invocation_facts = crate::tool_runtime::model_ergonomics_telemetry::invocation::InvocationFacts::from_arguments(&raw_mcp_arguments);
        let mut pre_kernel_model_ergonomics =
            ModelErgonomicsTimer::start_with_arguments(&params.name, &params.arguments);
        if stateless_2026 {
            if let Some(timer) = pre_kernel_model_ergonomics.as_mut() {
                timer.invocation = invocation_facts.clone();
            }
        }
        let artifact_presentation =
            resources::project_artifact_presentation_mode(&params.name, &params.arguments);
        let resource_tool_call = match resources::prepare_tool_call(
            &params.name,
            artifact_presentation,
            stateless_2026,
            auth,
        ) {
            Ok(context) => context,
            Err(error) => {
                if error.records_model_ergonomics_failure() {
                    if let (Some(slot), Some(timer)) = (
                        model_ergonomics_out.as_deref_mut(),
                        pre_kernel_model_ergonomics.take(),
                    ) {
                        *slot = Some(
                            timer
                                .finish()
                                .record_for_pre_result_failure("invalid_arguments"),
                        );
                    }
                }
                return Err(McpOutcome::BadRequest(rpc_error(
                    id,
                    -32602,
                    error.message(),
                )));
            }
        };
        let mut session_id = recording_session_selector;
        // App-only synchronization/presentation calls must never let the generic
        // Stateless recording wrapper manufacture Session authority or liveness.
        // Goal Plan sync accepts only goal_id; Work Result reads carry their exact
        // business Session separately. Discard a hand-crafted unadvertised
        // recorder provenance before the kernel sees any of these calls.
        if surface.discard_recorder {
            session_id = None;
        } else {
            session_id = match canonicalize_recording_session_id(runtime, session_id, auth) {
                Ok(session_id) => session_id,
                Err(message) => {
                    if let Some(lc) = lifecycle.as_deref() {
                        lc.dispatch_failed("invalid_arguments");
                        lc.dispatch_finished(false, Some(false), "invalid_arguments");
                    }
                    if let (Some(slot), Some(timer)) = (
                        model_ergonomics_out.as_deref_mut(),
                        pre_kernel_model_ergonomics.take(),
                    ) {
                        *slot = Some(
                            timer
                                .finish()
                                .record_for_pre_result_failure("invalid_arguments"),
                        );
                    }
                    return Err(McpOutcome::BadRequest(rpc_error(id, -32602, message)));
                }
            };
        }
        if metadata.session_message_resolution.is_some() && session_id.is_none() {
            let message =
                "field '_wc.resolve' requires '_wc.record' for the exact target Workflow Session"
                    .to_string();
            if let Some(lc) = lifecycle.as_deref() {
                lc.dispatch_failed("invalid_arguments");
                lc.dispatch_finished(false, Some(false), "invalid_arguments");
            }
            return Err(McpOutcome::BadRequest(rpc_error(id, -32602, message)));
        }

        let work_result_input = (context.app_enabled && params.name == "present_work_result")
            .then(|| work_result_input_selectors(&params.arguments))
            .flatten();
        Ok(Self {
            params,
            metadata,
            session_id,
            response: RuntimeResponse {
                surface,
                artifact_presentation,
                resource_tool_call,
                result_presentation,
                invocation_facts,
                app_call_id,
                work_result_input,
            },
        })
    }

    async fn run(
        self,
        context: &CallContext<'_>,
        diagnostics: &mut CallDiagnostics<'_>,
    ) -> McpOutcome {
        let Self {
            params,
            metadata,
            session_id,
            response,
        } = self;
        let compact_execution = metadata.compact_execution;
        if let Some(lc) = diagnostics.lifecycle.as_deref() {
            lc.capture_payload("effective_arguments", &params.arguments);
        }
        let outcome = context
            .runtime
            .call_tool_with_invocation_metadata_and_return_timing(
                KernelToolCallRequest {
                    tool_name: params.name.clone(),
                    arguments: params.arguments,
                },
                ToolCallContext {
                    transport: ToolTransport::Mcp,
                    session_id: session_id.as_deref(),
                    auth: context.auth,
                    window: context.window,
                    record_oauth_scope_denials: false,
                    host_file_import_trust: context.host_file_import_trust,
                },
                metadata,
                response.surface.capabilities,
                if context.surface == crate::mcp::request_policy::McpSurface::Cli {
                    crate::tool_runtime::return_timing::ToolReturnTimingPolicy::handoff_default_secs(50)
                } else {
                    crate::tool_runtime::return_timing::ToolReturnTimingPolicy::unconstrained()
                },
            )
            .await;
        response.finish(
            context,
            diagnostics,
            &params.name,
            compact_execution,
            outcome,
        )
    }
}

async fn search_mentions(context: &CallContext<'_>, arguments: Value) -> McpOutcome {
    let runtime = context.runtime;
    let auth = context.auth;
    let stateless_2026 = context.stateless_2026;
    let server_mcp_apps_enabled = context.server_mcp_apps_enabled;
    let id = context.id.clone();
    if !server_mcp_apps_enabled || !stateless_2026 {
        return McpOutcome::BadRequest(rpc_error(
            id,
            -32602,
            "Resource mentions are unavailable on this protocol surface",
        ));
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct MentionQuery {
        query: String,
    }
    let query = match serde_json::from_value::<MentionQuery>(arguments) {
        Ok(value) if value.query.chars().count() <= 200 && !value.query.contains('\0') => {
            value.query
        }
        _ => return McpOutcome::BadRequest(rpc_error(id, -32602, "Invalid mention query")),
    };
    let mut items = Vec::new();
    let mut incomplete = Vec::new();
    for (kind, tool, label) in [
        (
            webcodex_tool_contracts::tool_call::WebcodexResourceKind::Project,
            "list_projects",
            "project",
        ),
        (
            webcodex_tool_contracts::tool_call::WebcodexResourceKind::Goal,
            "list_goals",
            "goal",
        ),
    ] {
        if crate::tool_runtime::kernel::check_runtime_tool_scope(auth, tool).is_err() {
            continue;
        }
        let found = runtime
            .search_webcodex_resources(
                kind,
                Some(query.clone()),
                None,
                None,
                None,
                Some(10),
                None,
                auth,
            )
            .await;
        if found.success {
            if let Some(rows) = found.output["items"].as_array() {
                items.extend(rows.iter().cloned());
            }
            if found.output["list_truncated"] == true {
                incomplete.push(label);
            }
        } else {
            incomplete.push(label);
        }
    }
    let mut result = json!({"content":[],"structuredContent":{"items":items}});
    if !incomplete.is_empty() {
        result["_meta"] = json!({"webcodex/incompleteResourceKinds":incomplete});
        if result["structuredContent"]["items"]
            .as_array()
            .is_some_and(|items| items.is_empty())
        {
            result["isError"] = json!(true);
            result["content"] = json!([{"type":"text","text":"Resource search is incomplete; use search_webcodex_resources for domain details."}]);
        }
    }
    return McpOutcome::Ok(rpc_result(id, mcp_stateless_result(result, false)));
}
