use serde_json::{json, Value};

use super::common::{
    array_schema, authority_profile_schema, nullable_schema, open_object_schema, schema_type,
    wrapped_output_schema,
};

fn mcp_workflow_tools_schema() -> Value {
    json!({
        "type":"object", "additionalProperties":false,
        "properties":{
            "goals":{"type":"boolean"},
            "agent_continuation":{"type":"boolean"},
            "job_continuation":{"type":"boolean"}
        },
        "required":["goals", "agent_continuation", "job_continuation"]
    })
}

pub(super) fn output_schema_for_tool(name: &str) -> Option<Value> {
    match name {
        "read_current_window_activity" => Some(wrapped_output_schema(vec![
            ("status", json!({"type":"string","enum":["available","unavailable"]})),
            ("reason_code", schema_type("string", "Bounded reason when current Window, authenticated principal, runtime:read, or activity storage is unavailable.")),
            ("events", json!({"type":"array","maxItems":50,"description":"Newest first, sanitized current-Window events after principal and current Project visibility filtering. No arguments, outputs, raw payloads, native paths, credentials, or principal identifiers.","items":{"type":"object","additionalProperties":false,"properties":{
                "request_observed_at_ms":{"type":"integer"},
                "response_handed_at_ms":{"type":"integer","description":"WebCodex response constructed and handed to HTTP framework / handler returned. No client, Host, ChatGPT, or model-continuation receipt is implied."},
                "started_at_ms":{"type":"integer"},"ended_at_ms":{"type":"integer"},"duration_ms":{"type":"integer"},
                "service_ms":{"type":"integer"},
                "next_call_gap_ms":{"type":["integer","null"],"description":"Observed only from a later canonical meaningful call in this principal and Window; null means no serial gap was observed, never elapsed time."},
                "cycle_ms":{"type":"integer"},"window_transition_kind":{"type":"string"},"response_streaming":{"type":"boolean"},
                "method":{"type":"string"},"tool_name":{"type":"string"},"activity_presentation":{"type":"string"},"activity_kind":{"type":"string"},
                "project":{"type":"string"},"status":{"type":"string"},"http_status":{"type":"integer"},"meaningful":{"type":"boolean"},
                "server_trace_id":{"type":"string"},"workflow_sessions":{"type":"array","items":{"type":"object","additionalProperties":false,"properties":{"workflow_session_id":{"type":"string"},"project":{"type":"string"},"relation":{"type":"string"}},"required":["workflow_session_id","relation"]}},
                "code_mode_composition":open_object_schema("Validated bounded nested WebCodex Code Mode composition when available.")
            },"required":["started_at_ms","ended_at_ms","duration_ms","method","status","meaningful","workflow_sessions"]}})),
            ("summary", current_window_activity_summary_schema()),
            ("active_requests", json!({"type":"array","maxItems":8,"items":{"type":"object","additionalProperties":false,"properties":{"server_trace_id":{"type":"string"},"tool_name":{"type":["string","null"]},"started_at_ms":{"type":"integer"}},"required":["server_trace_id","tool_name","started_at_ms"]}})),
            ("truncated", schema_type("boolean", "Visible events from the bounded recent scan were omitted by the presentation or serialized byte bound; this is not a lifetime-history completeness claim.")),
        ])),
        "get_runtime_status" => Some(wrapped_output_schema(vec![
            ("mcp_host", json!({
                "type": "object", "additionalProperties": false,
                "description": "Current request's effective Host profile and its provenance, alongside the immutable deployment default. This is guidance/wait strategy, never execution authority.",
                "properties": {
                    "profile": {"type": "string", "enum": ["direct", "host_code_mode"], "description": "Profile effective for this request."},
                    "deployment_profile": {"type": "string", "enum": ["direct", "host_code_mode"]},
                    "profile_source": {"type": "string", "enum": ["deployment", "request_header"]}
                },
                "required": ["profile", "deployment_profile", "profile_source"]
            })),
            ("compatibility", open_object_schema("Sparse fleet protocol, build/source alignment and mixed-build evidence; no per-Runner rows.")),
            ("connection", open_object_schema("Sparse process, transport and Project registry states without timestamps.")),

            ("service", schema_type("string", "Runtime service name.")),
            (
                "mcp_compact_schemas",
                schema_type(
                    "boolean",
                    "Whether MCP tools/list omits outputSchema while retaining tool names, descriptions, inputSchema, and annotations. This is MCP discovery schema compaction, not get_runtime_status compact=true response shaping.",
                ),
            ),
            (
                "effective_config",
                json!({
                    "type": "object",
                    "description": "Safe allowlisted effective configuration of the running Server. This is distinct from get_runtime_status compact=true response shaping and from health or transport state.",
                    "additionalProperties": false,
                    "properties": {
                        "auth": {
                            "type": "object",
                            "additionalProperties": false,
                            "properties": {
                                "shared_key_configured": {"type": "boolean", "description": "Deployment shared-key configuration before the remote-boundary policy is applied."},
                                "shared_key_remote_enabled": {"type": "boolean", "description": "Explicit deployment opt-in for shared-key use at a remote boundary."},
                                "shared_key_enabled": {"type": "boolean", "description": "Whether direct shared-key quick-start authentication is effective for the running Server."},
                                "loopback_file_import_enabled": {"type": ["boolean", "null"], "description": "Startup value of the managed loopback file import switch. Null means unavailable. Request authentication, loopback binding and Host file references are checked independently."},
                                "anonymous_enabled": {"type": "boolean", "description": "Whether explicit open-anonymous access is effective for the running Server."},
                                "oauth2_enabled": {"type": "boolean", "description": "Whether OAuth2 support was enabled in the running Server configuration."},
                                "oauth2_shared_key_bridge_enabled": {"type": "boolean", "description": "Whether the OAuth2 shared-key bridge is enabled in the running OAuth2 configuration; false whenever OAuth2 itself is disabled. This public OAuth flow is distinct from direct Bearer shared-key authentication."}
                            },
                            "required": ["shared_key_configured", "shared_key_enabled", "shared_key_remote_enabled", "anonymous_enabled", "oauth2_enabled", "oauth2_shared_key_bridge_enabled", "loopback_file_import_enabled"]
                        },
                        "mcp_host": {
                            "type": "object",
                            "additionalProperties": false,
                            "description": "Effective Server-side MCP Host timing policy. This adapts MCP waiting only; it is not a command runtime timeout or Runner configuration.",
                            "properties": {
                                "profile": {"type": "string", "enum": ["direct", "host_code_mode"]},
                                "host_budget_secs": {"type": "integer", "minimum": 1},
                                "max_sync_wait_secs": {"type": "integer", "minimum": 1},
                                "continuation_wait_secs": {"type": "integer", "minimum": 1}
                            },
                            "required": ["profile", "host_budget_secs", "max_sync_wait_secs", "continuation_wait_secs"]
                        },
                        "mcp_tool_exposure": {
                            "type": "object", "additionalProperties": false,
                            "description": "Startup MCP workflow-tool defaults and exact OAuth-client override count. No client identifiers or credentials.",
                            "properties": {
                                "adaptive": mcp_workflow_tools_schema(),
                                "cli": mcp_workflow_tools_schema(),
                                "oauth_client_overrides": {"type":"integer", "minimum":0, "maximum":64}
                            },
                            "required":["adaptive", "cli", "oauth_client_overrides"]
                        },
                        "tool_request_trace_mode": {
                            "type": "string",
                            "enum": ["off", "metadata", "full"],
                            "description": "Effective bounded tool-request trace mode; no trace paths, request bodies, headers, or environment values are exposed."
                        }
                    },
                    "required": ["auth", "mcp_host", "mcp_tool_exposure", "tool_request_trace_mode"]
                }),
            ),
            ("version", schema_type("string", "Runtime version.")),
            (
                "focus",
                open_object_schema("Exact focused Runner status when client_id is supplied."),
            ),
            (
                "server",
                open_object_schema("Server build/version identity in focused mode."),
            ),
            (
                "fleet_summary",
                open_object_schema("Secondary aggregate fleet mismatch counts in focused mode; never overrides focus truth."),
            ),
            (
                "build",
                open_object_schema("Build revision metadata for the running binary."),
            ),
            ("server_time", schema_type("integer", "Server timestamp.")),
            ("pid", schema_type("integer", "Server process id.")),
            (
                "auth_enabled",
                schema_type("boolean", "Whether bearer auth is enabled."),
            ),
            (
                "configured_public_url",
                nullable_schema("string", "Configured public URL, when set."),
            ),
            (
                "projects",
                open_object_schema("Project counts from the Runner registry; sparse returns count, online_count and status. Full includes effective and runner_registered."),
            ),
            (
                "runners",
                open_object_schema("Sparse fleet returns aggregate counts only. Full includes a single clients collection using runner_instance_id and runner_protocol_generation; summary contains only aggregate counts. Omitted in focused compact/summary mode. Per-client host_context is bounded Runner-configured advisory data, not observed truth or authority. job_concurrency contains the static Runner limit plus caller-visible running and queued counts. Canonical top-level counts are count, online_count, and stale_count in full, compact, and summary_only output."),
            ),
            (
                "jobs",
                open_object_schema("Bounded runtime job counts, including active_count, running_count, queued_count, recovering_count, reconciled_count, and lost_after_reconcile_count."),
            ),
            ("tools", open_object_schema("Runtime tool counts and names.")),
            (
                "authority",
                authority_profile_schema("Canonical authority profile. trusted_agent is the self-hosted single-operator default and does not bypass hard safety checks (scopes, project boundary, read-only sessions, path policy)."),
            ),
            (
                "quic",
                open_object_schema("QUIC transport status, when enabled."),
            ),
        ])),
        "read_tool_trace" => Some(wrapped_output_schema(vec![
            ("trace_mode", schema_type("string", "Observed captured mode: metadata, full, or unknown.")),
            ("capture_mode", schema_type("string", "Current capture switch; separate from retained data.")),
            ("capture_health", open_object_schema("Process-since-start queue/budget/write failure counters; not per-trace completeness or prior-process history.")),
            ("handler_finished_observed", schema_type("boolean", "The HTTP adapter scope finished after synchronous finalizers. Does not prove client receipt or streamed-body EOF.")),
            ("known_dropped_events", schema_type("integer", "Lower bound from retained per-trace loss markers. Zero is not proof of complete capture.")),
            ("response_handoff_observed", schema_type("boolean", "A handler-return event exists in the retained index; absence is inconclusive and presence does not prove remote delivery.")),
            ("status", schema_type("string", "available or unavailable; missing capture does not prove absent execution.")),
            ("coverage", schema_type("string", "Coverage boundary; observed events are not a completeness guarantee.")),
            ("events", array_schema(open_object_schema("One retained lifecycle or bounded diagnostic event."), "Byte- and count-bounded event page.")),
            ("calls", array_schema(open_object_schema("One observed ActionAudit call, with exact trace and optional Window identity."), "Time/filter-bounded call page.")),
            ("windows", array_schema(open_object_schema("Window candidate aggregated only from the returned call page."), "Observed candidate Windows; no guessed links.")),
            ("query", open_object_schema("Effective fixed query interval and filters; reuse on the next page.")),
            ("entry_count", schema_type("integer", "Retained trace event count.")),
            ("max_page_bytes", schema_type("integer", "Diagnostic event page byte bound.")),
            ("possible_reasons", array_schema(schema_type("string", "Possible, not established, absence reason."), "Unknown missing-capture causes.")),
            ("delivery_boundary", schema_type("string", "Server handoff is not downstream receipt or model reading.")),
            ("window_summary_scope", schema_type("string", "Window counts describe only returned calls.")),
            ("payload_count", schema_type("integer", "Total indexed payloads in this trace.")),
            ("returned_count", schema_type("integer", "Entries returned in the selected call/event listing mode.")),
            ("offset", schema_type("integer", "Listing offset.")),
            ("next_offset", nullable_schema("integer", "Next listing offset or null.")),
            ("payloads", array_schema(open_object_schema("Safe payload metadata: payload_index, phase, payload_bytes, compressed_bytes, payload_sha256, and payload_available. Native paths are never returned."), "Bounded payload metadata.")),
            ("payload_index", schema_type("integer", "Selected payload index in payload-read mode.")),
            ("phase", schema_type("string", "Selected payload lifecycle phase.")),
            ("payload_bytes", schema_type("integer", "Uncompressed payload size.")),
            ("payload_sha256", schema_type("string", "SHA-256 of the selected uncompressed payload.")),
            ("payload_available", schema_type("boolean", "Whether the selected payload is within the model read ceiling.")),
            ("max_payload_bytes", schema_type("integer", "Maximum uncompressed payload bytes readable through this tool.")),
            ("reason", schema_type("string", "Bounded reason when a payload is not model-readable.")),
            ("payload", json!({"description": "Selected raw JSON trace payload of any JSON type. May contain sensitive tool data; operator-only."})),
        ])),
        "resolve_workspace" => Some(wrapped_output_schema(vec![
            ("resolution", json!({"type":"string","enum":["resolved","ambiguous","not_found","incomplete"]})),
            ("source", schema_type("string", "Registered Project inventory, not filesystem discovery.")),
            ("client_id", schema_type("string", "Exact selected Runner.")),
            ("connected", schema_type("boolean", "Last observed Runner connection state.")),
            ("matched_count", schema_type("integer", "Observed matching registrations before limit; not a complete count while resolution=incomplete.")),
            ("truncated", schema_type("boolean", "More candidates require a narrower query.")),
            ("workspace", open_object_schema("Unique exact registration; Git fields remain unverified inventory.")),
            ("candidates", array_schema(open_object_schema("Authorized candidate."), "Observed candidates when ambiguous, incomplete or not found; never auto-selected.")),
        ])),
        "unregister_projects" => Some(wrapped_output_schema(vec![
            ("dry_run", schema_type("boolean", "True for observational preflight; never a future lease.")),
            ("changed", schema_type("boolean", "At least one registration is known changed.")),
            ("outcome_unknown", schema_type("boolean", "An item requires reconciliation; later items were not attempted.")),
            ("items", array_schema(open_object_schema("Input-indexed Project result with success/output/error; partial outcomes are not atomic."), "Per-item results.")),
        ])),
        "list_projects" => Some(wrapped_output_schema(vec![
            ("hint", schema_type("string", "Guidance when no caller-visible Projects match the filters; does not disclose hidden resources.")),
            (
                "projects",
                {
                    let mut schema = array_schema(open_object_schema("Project identity/path/state summary; exact id and optional principal-scoped project_ref remain reusable. Full mode also includes revision, policy, shell and smoke capabilities."), "Bounded page of caller-visible Runtime projects.");
                    schema["maxItems"] = json!(100);
                    schema
                },
            ),
            ("count", schema_type("integer", "Projects returned on this page.")),
            ("offset", schema_type("integer", "Effective live offset after authorization, filtering and stable Runtime ID ordering.")),
            ("limit", schema_type("integer", "Effective page size; default 30, maximum 100 for canonical tools.")),
            ("next_offset", nullable_schema("integer", "Next live offset or null when no later page remains. Changes to registry or visibility may repeat/omit rows; restart at zero and deduplicate IDs.")),
            (
                "matched_count",
                schema_type("integer", "Caller-visible Project count matching filters before limit."),
            ),
            (
                "truncated",
                schema_type("boolean", "Whether later matching Projects remain after this page."),
            ),
            (
                "recommended_for_smoke",
                array_schema(
                    schema_type("string", "Runtime project id recommended for smoke tests."),
                    "Runtime project ids whose capabilities.recommended_for_smoke is true.",
                ),
            ),
        ])),
        "list_runners" => Some(wrapped_output_schema(vec![
            ("hint", schema_type("string", "Guidance when no caller-visible Runners match the filters; does not disclose hidden resources.")),
            ("matched_count", schema_type("integer", "Visible matching Runners before paging.")),
            ("truncated", schema_type("boolean", "The page omits some currently matching Runners, including earlier pages.")),
            ("offset", schema_type("integer", "Requested zero-based offset in stable client_id order.")),
            ("limit", schema_type("integer", "Effective page size, default 30 and at most 100.")),
            ("has_more", schema_type("boolean", "More matching Runners follow this page in the current authorized inventory.")),
            ("next_offset", json!({"type":["integer","null"],"minimum":0,"description":"Continue with the same filters and this offset; null at the end. Inventory or authorization changes may repeat/skip entries; restart at zero to reconcile."})),
            (
                "runners",
                json!({"type":"array","maxItems":100,"items":open_object_schema("Compact Runner identity/status and Project/Job counts by default. Explicit detail adds build, capabilities, path-free project_inventory synchronization status and advisory host_context. Explicit projects contains at most 100 enabled entries with projects_offset, projects_returned_count, projects_truncated and nullable projects_next_offset; continue list_runners with exact client_id and projects_offset. projects_count is the full enabled count. Never authority."),"description":"Canonical Runner collection in client_id order; runner_instance_id and runner_protocol_generation remain exact."}),
            ),
            (
                "summary",
                open_object_schema("Aggregate count, online, offline, and stale counts; Runner entries appear only in runners."),
            ),
            ("count", schema_type("integer", "Runner/client count.")),
        ])),
        "list_tools" => Some(wrapped_output_schema(vec![
            (
                "tools",
                array_schema(
                    open_object_schema("Tool metadata or compact summary."),
                    "Runtime tool specs, or compact summaries when summary_only is true.",
                ),
            ),
            (
                "names",
                array_schema(schema_type("string", "Tool name."), "Returned tool names."),
            ),
            ("count", schema_type("integer", "Tool count.")),
            (
                "returned_count",
                schema_type("integer", "Returned tool count after filters and limits."),
            ),
            (
                "total_count",
                schema_type("integer", "Total number of visible runtime tools."),
            ),
            (
                "filtered_count",
                schema_type("integer", "Number of tools matching category/features before limit."),
            ),
            (
                "truncated",
                schema_type("boolean", "Whether limit truncated the matching tools."),
            ),
            (
                "truncation_reason",
                nullable_schema("string", "Reason for truncation, such as limit, or null."),
            ),
            (
                "limit_applied",
                schema_type("boolean", "Whether a caller-supplied limit was applied."),
            ),
            (
                "requested_limit",
                nullable_schema("integer", "Caller-supplied limit before effective cap, or null."),
            ),
            (
                "category",
                nullable_schema("string", "Requested category filter, or null."),
            ),
            (
                "features",
                nullable_schema("string", "Requested loose feature filter, or null."),
            ),
            (
                "limit",
                nullable_schema("integer", "Effective focused discovery limit, or null."),
            ),
            (
                "categories",
                open_object_schema("Map of discovery category name to visible tool names."),
            ),
            (
                "recommended_flows",
                array_schema(
                    schema_type("string", "Short recommended tool flow summary."),
                    "Short GPT-facing recommended flow summaries.",
                ),
            ),
            ("hint", schema_type("string", "Focused discovery guidance.")),
            (
                "recommended_next",
                schema_type("string", "Recommended next discovery action."),
            ),
        ])),
        "read_tool_manifest" => {
            let fields = vec![
            ("query", nullable_schema("string", "Literal discovery filter; never invocation authority.")),
            (
                "name",
                schema_type(
                    "string",
                    "Exact requested tool identity in the sparse model-facing exact projection.",
                ),
            ),
            (
                "description",
                schema_type(
                    "string",
                    "Canonical ToolSpec description for exact lookup, or a bounded canonical-derived selection summary in filtered tool entries.",
                ),
            ),
            (
                "route",
                tool_manifest_invocation_route_schema(),
            ),
            (
                "routing_note",
                schema_type(
                    "string",
                    "Model-facing routing guidance. read_tool_manifest discovery never dynamically registers a new Host tool.",
                ),
            ),
            (
                "input_schema",
                open_object_schema(
                    "Exact tool input schema in the sparse model-facing exact projection; output schema remains omitted.",
                ),
            ),
            (
                "effect",
                schema_type(
                    "string",
                    "Canonical business effect: observe, mutate, or execute.",
                ),
            ),
            (
                "risk",
                schema_type(
                    "string",
                    "Canonical risk class when relevant to exact lookup or filtered selection.",
                ),
            ),
            (
                "approval",
                schema_type(
                    "string",
                    "Canonical interactive approval policy in exact lookup.",
                ),
            ),
            (
                "idempotency",
                schema_type(
                    "string",
                    "Canonical retry/idempotency contract in exact lookup.",
                ),
            ),
            (
                "authority",
                open_object_schema(
                    "Canonical required-scope policy in exact lookup. Route discovery never grants these scopes.",
                ),
            ),
            (
                "annotations",
                open_object_schema("Canonical ToolSpec annotations in exact lookup."),
            ),
            (
                "execution",
                execution_selection_schema(),
            ),
            (
                "host_orchestration",
                host_orchestration_schema(),
            ),
            (
                "schema_version",
                schema_type("integer", "Manifest schema version."),
            ),
            (
                "tool_count",
                schema_type("integer", "Total number of tools in the runtime."),
            ),
            (
                "count",
                schema_type("integer", "Returned compact tool count after filtering."),
            ),
            (
                "returned_count",
                schema_type("integer", "Returned compact tool count after filtering and limit."),
            ),
            (
                "total_count",
                schema_type("integer", "Total number of runtime tools before filtering."),
            ),
            (
                "filtered_count",
                schema_type(
                    "integer",
                    "Number of tools after applying the optional category filter.",
                ),
            ),
            (
                "tool_name",
                nullable_schema("string", "Compatibility/full canonical exact requested tool name. The default sparse model projection uses name instead."),
            ),
            (
                "contract",
                json!({
                    "anyOf": [
                        {
                            "type": "object",
                            "description": "Exact one-tool contract containing name, description, canonical effect/risk/approval/idempotency semantics, optional execution selection semantics, input_schema, annotations, and current MCP model-surface invocation routing. output_schema is intentionally omitted.",
                            "additionalProperties": false,
                            "properties": {
                                "name": {"type": "string"},
                                "description": {"type": "string"},
                                "effect": {
                                    "type": "string",
                                    "enum": ["observe", "mutate", "execute"],
                                    "description": "Canonical business effect."
                                },
                                "risk": {
                                    "type": "string",
                                    "enum": ["read_only", "project_write", "skill_manage", "memory_manage", "communication_manage", "session_collaborate", "workflow_manage", "checkpoint_manage", "run_control", "computer_control", "job_run", "account_manage"],
                                    "description": "Canonical risk class; read_only is the retained external label for read/observation risk."
                                },
                                "approval": {
                                    "type": "string",
                                    "enum": ["none", "standard", "inherit_from_start"],
                                    "description": "Canonical interactive approval policy, independent from effect and authority."
                                },
                                "idempotency": {
                                    "type": "string",
                                    "enum": ["pure_read", "desired_state", "keyed", "fenced_replay", "non_idempotent"],
                                    "description": "Canonical retry/idempotency contract."
                                },
                                "execution": execution_selection_schema(),
                                "input_schema": {"type": "object", "additionalProperties": true},
                                "annotations": {"type": "object", "additionalProperties": true},
                                "availability": {
                                    "type": "string",
                                    "enum": ["direct", "gateway", "unavailable"],
                                    "description": "Invocation route on canonical Adaptive Runtime only; authorization, feature gates, and project authority are checked separately."
                                },
                                "gateway_tool": {
                                    "anyOf": [
                                        {"type": "string", "const": "call_runtime_tool"},
                                        {"type": "null"}
                                    ],
                                    "description": "call_runtime_tool only when availability=gateway; otherwise null."
                                }
                            },
                            "required": ["name", "description", "effect", "risk", "approval", "idempotency", "input_schema", "annotations", "availability", "gateway_tool"]
                        },
                        {"type": "null"}
                    ]
                }),
            ),
            (
                "category",
                nullable_schema(
                    "string",
                    "Requested category filter, or null when no filter was applied.",
                ),
            ),
            (
                "intent",
                nullable_schema(
                    "string",
                    "Resolved task-intent view such as coding, audit, exploration, release, or discovery; null when no intent was requested. Intent views only filter and rank discovery output; they do not change tool behavior, policy, permissions, execution, or finish verdict semantics.",
                ),
            ),
            (
                "available_intents",
                array_schema(
                    schema_type("string", "Supported read_tool_manifest intent name."),
                    "Stable list of supported read_tool_manifest intent names used for discovery filtering only.",
                ),
            ),
            (
                "filtered",
                schema_type(
                    "boolean",
                    "True when intent, category filtering, or limit was applied.",
                ),
            ),
            (
                "categories_requested",
                nullable_string_array_schema(
                    "Normalized requested category filters, or null when unfiltered.",
                ),
            ),
            (
                "limit",
                nullable_schema("integer", "Effective manifest limit, or null."),
            ),
            (
                "truncated",
                schema_type("boolean", "Whether the limit truncated matching tools."),
            ),
            (
                "truncation_reason",
                nullable_schema("string", "Reason for truncation, such as limit, or null."),
            ),
            (
                "limit_applied",
                schema_type("boolean", "Whether a caller-supplied limit was applied."),
            ),
            (
                "requested_limit",
                nullable_schema("integer", "Caller-supplied limit after runtime clamping, or null."),
            ),
            (
                "categories",
                open_object_schema(
                    "Global category inventory in unfiltered discovery. Compatibility/full canonical results may also carry it for filtered/exact calls, but the default sparse model projection omits unrelated inventory.",
                ),
            ),
            (
                "tools",
                array_schema(
                    open_object_schema(
                        "Default filtered model projection: name, bounded canonical-derived description, route, requires_project, effect, optional execution selection metadata, and risk only when non-observe. Compatibility/full canonical results may retain richer metadata."
                    ),
                    "Filtered selection entries without input/output schemas; unfiltered sparse discovery uses the categories inventory instead of duplicating all tool names here.",
                ),
            ),
            (
                "risk_summary",
                open_object_schema(
                    "Counts of tools grouped by risk class (read_only, project_write, job_run, etc.).",
                ),
            ),
            (
                "recommended_flows",
                array_schema(
                    open_object_schema("Recommended tool flow with name, purpose, and tools; filtered partial projections also identify partial=true and omitted_tools for canonical members not selected into that projection."),
                    "Short list of recommended tool flows for common tasks.",
                ),
            ),
        ];
            #[cfg(feature = "experimental-code-mode")]
            let fields = {
                let mut fields = fields;
                fields.push((
                    "code_mode_callable_contract",
                    open_object_schema(
                        "Bounded presentation-only callable contract attached only to exact Code Mode entry-tool discovery. It is derived from canonical ToolSpecs plus the existing Code Mode admission policy and grants no authority.",
                    ),
                ));
                fields
            };
            Some(wrapped_output_schema(fields))
        }
        _ => None,
    }
}

fn current_window_activity_summary_schema() -> Value {
    json!({
        "type": "object",
        "description": "Descriptive factual metrics over the bounded visible event scan. Gap fields are WebCodex-observed serial request timing only; they do not identify Host cells, model turns, thinking time, frontend delay, network delay, or user delay.",
        "additionalProperties": false,
        "properties": {
            "events_scanned": {"type":"integer"},
            "meaningful_call_count": {"type":"integer"},
            "observe_jobs_count": {"type":"integer"},
            "observe_jobs_ratio_denominator": {"type":"integer"},
            "observe_jobs_ratio": {"type":["number","null"]},
            "handler_returned_count": {"type":"integer"},
            "missing_handoff_count": {"type":"integer"},
            "overlapping_call_count": {"type":"integer","description":"Count of persisted window_transition_kind=overlap facts; never inferred from a short gap."},
            "serial_call_count": {"type":"integer"},
            "observed_next_call_gap_count": {"type":"integer"},
            "gaps_lt_1s": {"type":"integer","description":"Cumulative count of observed serial next-call gaps below 1 second."},
            "gaps_lt_2s": {"type":"integer","description":"Cumulative count of observed serial next-call gaps below 2 seconds; includes gaps_lt_1s."},
            "gaps_lt_5s": {"type":"integer","description":"Cumulative count of observed serial next-call gaps below 5 seconds; includes the lower less-than thresholds."},
            "gaps_ge_5s": {"type":"integer","description":"Cumulative count of observed serial next-call gaps at least 5 seconds."},
            "gaps_ge_10s": {"type":"integer","description":"Cumulative count of observed serial next-call gaps at least 10 seconds; a subset of gaps_ge_5s."},
            "gaps_ge_30s": {"type":"integer","description":"Cumulative count of observed serial next-call gaps at least 30 seconds."},
            "gaps_ge_120s": {"type":"integer","description":"Cumulative count of observed serial next-call gaps at least 120 seconds."},
            "total_service_ms": {"type":"integer"},
            "total_positive_observed_next_call_gap_ms": {"type":"integer"},
            "max_service_ms": {"type":["integer","null"]},
            "max_observed_next_call_gap_ms": {"type":["integer","null"]},
            "returned_nested_code_mode_child_count": {"type":"integer"}
        },
        "required": [
            "events_scanned",
            "meaningful_call_count",
            "observe_jobs_count",
            "observe_jobs_ratio_denominator",
            "observe_jobs_ratio",
            "handler_returned_count",
            "missing_handoff_count",
            "overlapping_call_count",
            "serial_call_count",
            "observed_next_call_gap_count",
            "gaps_lt_1s",
            "gaps_lt_2s",
            "gaps_lt_5s",
            "gaps_ge_5s",
            "gaps_ge_10s",
            "gaps_ge_30s",
            "gaps_ge_120s",
            "total_service_ms",
            "total_positive_observed_next_call_gap_ms",
            "max_service_ms",
            "max_observed_next_call_gap_ms",
            "returned_nested_code_mode_child_count"
        ]
    })
}

fn tool_manifest_invocation_route_schema() -> Value {
    json!({
        "type": "object",
        "description": "Parser-ready Adaptive Runtime invocation routing. Discovery never registers a Host tool and never grants authority.",
        "additionalProperties": false,
        "properties": {
            "primary": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "mode": {
                        "type": "string",
                        "enum": ["direct", "gateway", "unavailable"]
                    },
                    "tool": {
                        "anyOf": [
                            {"type": "string"},
                            {"type": "null"}
                        ]
                    },
                    "target": {
                        "type": "string",
                        "description": "Canonical runtime target when primary execution uses the gateway or the tool is unavailable."
                    }
                },
                "required": ["mode", "tool"]
            },
            "fallback": {
                "anyOf": [
                    {
                        "type": "object",
                        "additionalProperties": false,
                        "properties": {
                            "mode": {"type": "string", "const": "gateway"},
                            "tool": {"type": "string", "const": "call_runtime_tool"},
                            "target": {"type": "string"},
                            "when": {
                                "type": "string",
                                "const": "direct_callable_unavailable"
                            },
                            "blocked_when_mcp_apps_enabled": {"type": "boolean"}
                        },
                        "required": [
                            "mode",
                            "tool",
                            "target",
                            "when",
                            "blocked_when_mcp_apps_enabled"
                        ]
                    },
                    {"type": "null"}
                ],
                "description": "Gateway fallback for an ordinary direct tool when the Host direct callable is absent; null when no fallback applies."
            },
            "tool_manifest_registers_host_tool": {
                "type": "boolean",
                "const": false
            },
            "discovery_effect": {
                "type": "string",
                "const": "none"
            }
        },
        "required": [
            "primary",
            "fallback",
            "tool_manifest_registers_host_tool",
            "discovery_effect"
        ]
    })
}

fn host_orchestration_schema() -> Value {
    json!({
        "type": "object",
        "description": "Static guidance-only Host-native orchestration hints derived from ToolDefinition. They grant no authority and do not change ToolCompositionPolicy, effects, permissions, retry, idempotency, or runtime scheduling.",
        "additionalProperties": false,
        "properties": {
            "guidance_only": {"type": "boolean", "const": true},
            "concurrency": {
                "type": "string",
                "enum": ["unspecified", "independent_parallel_read", "sequential"]
            },
            "native_batch_field": {
                "anyOf": [
                    {"type": "string", "maxLength": 64},
                    {"type": "null"}
                ]
            },
            "compound_preferred": {"type": "boolean"}
        },
        "required": [
            "guidance_only",
            "concurrency",
            "native_batch_field",
            "compound_preferred"
        ]
    })
}

fn execution_selection_schema() -> Value {
    json!({
        "type": "object",
        "description": "Optional canonical ordinary-execution selection semantics. This is model guidance only and does not grant authority or change runtime lifecycle behavior.",
        "additionalProperties": false,
        "properties": {
            "form": {"type": "string", "enum": ["native_argv", "typed_script", "shell_command", "structured_validation", "persistent_shell_command"]},
            "lifetime": {"type": "string", "enum": ["runner", "supervisor", "session_shell"]},
            "start": {"type": "string", "enum": ["sync_first", "async_immediate", "existing_session"]},
            "continuation": {"type": "string", "enum": ["observe_jobs", "session_shell", "none"]}
        },
        "required": ["form", "lifetime", "start", "continuation"]
    })
}

fn nullable_string_array_schema(description: &str) -> Value {
    json!({
        "anyOf": [
            {
                "type": "array",
                "items": {
                    "type": "string"
                }
            },
            {
                "type": "null"
            }
        ],
        "description": description,
    })
}
