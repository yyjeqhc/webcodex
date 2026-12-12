use super::{RecoveryKind, ToolResult, ToolRuntime};
use crate::auth::{AuthContext, AuthKind};
use crate::db::{
    AgentEndpointLifecycle, AgentProfilePatch, AgentWakeState, CommunicationPrincipal,
    CommunicationStoreError, ConversationAccess, NewAgentEndpoint, NewAgentIdentity,
    NewConversation, NewConversationMessage, COMMUNICATION_PRINCIPAL_DIGEST_PREFIX,
    MAX_COMMUNICATION_LIST_LIMIT,
};
use serde::Serialize;
use serde_json::{json, to_value};
use sha2::{Digest, Sha256};
use webcodex_tool_contracts::tool_call::{
    ConsumeAgentDeliveriesInput, CreateAgentIdentityInput, CreateConversationInput,
    DetachAgentEndpointInput, ListAgentIdentitiesInput, ListAgentInboxInput,
    ListConversationsInput, PostConversationMessageInput, ReadConversationInput,
    RotateAgentContinuationEndpointInput, UpdateAgentIdentityInput,
};

const DEFAULT_COMMUNICATION_LIST_LIMIT: usize = 50;

#[derive(Serialize)]
struct AgentIdentityReadinessProjection {
    #[serde(flatten)]
    agent: crate::db::DurableAgentIdentity,
    production_auto_resume_available: bool,
    agent_continuation_ref: Option<String>,
}

#[derive(Serialize)]
struct EndpointMutationProjection {
    #[serde(flatten)]
    mutation: crate::db::AgentEndpointMutation,
    agent_continuation_ref: Option<String>,
}

const AGENT_CONTINUATION_REF_PREFIX: &str = "~ac";

fn format_agent_continuation_ref(index: u64) -> String {
    format!("{AGENT_CONTINUATION_REF_PREFIX}{index}")
}

fn parse_agent_continuation_ref(raw: &str) -> Option<u64> {
    let digits = raw.strip_prefix(AGENT_CONTINUATION_REF_PREFIX)?;
    if digits.is_empty()
        || digits.len() > 19
        || !digits.bytes().all(|byte| byte.is_ascii_digit())
        || (digits.len() > 1 && digits.starts_with('0'))
    {
        return None;
    }
    let index = digits.parse::<u64>().ok()?;
    (index > 0).then_some(index)
}

fn selector_input_error(error_kind: &str, message: &str) -> ToolResult {
    ToolResult::err_with_output(
        message,
        json!({
            "error_kind": error_kind,
            "state_changed": false,
        }),
    )
    .with_recovery(RecoveryKind::FixInput)
}

#[derive(Serialize)]
struct AgentIdentityReadinessPage {
    total_count: i64,
    offset: usize,
    next_offset: Option<usize>,
    truncated: bool,
    agents: Vec<AgentIdentityReadinessProjection>,
}

fn communication_list_limit(limit: Option<usize>) -> usize {
    limit
        .unwrap_or(DEFAULT_COMMUNICATION_LIST_LIMIT)
        .min(MAX_COMMUNICATION_LIST_LIMIT)
}

pub(super) fn communication_principal(
    auth: Option<&AuthContext>,
) -> Result<CommunicationPrincipal, ToolResult> {
    let (kind, subject) = match auth {
        None => ("local-development", "local-development".to_string()),
        Some(auth) if auth.is_oauth_shared_key_subject() => (
            "shared-key",
            auth.shared_key_hash.clone().ok_or_else(|| {
                communication_principal_unavailable(
                    "OAuth shared-key communication identity is missing its stable subject hash",
                )
            })?,
        ),
        Some(auth) => match auth.kind {
            AuthKind::Bootstrap => (
                "bootstrap",
                auth.user_id
                    .clone()
                    .or_else(|| auth.username.clone())
                    .unwrap_or_else(|| "bootstrap".to_string()),
            ),
            AuthKind::SharedKey => (
                "shared-key",
                auth.shared_key_hash.clone().ok_or_else(|| {
                    communication_principal_unavailable(
                        "Shared-key communication identity is missing its stable subject hash",
                    )
                })?,
            ),
            AuthKind::OpenAnonymous => ("open", "open-anonymous".to_string()),
            AuthKind::ApiToken | AuthKind::AccountCredential | AuthKind::OAuth2Token => {
                if auth.is_oauth_project_subject() {
                    return Err(communication_principal_unavailable(
                        "Project-scoped OAuth credentials cannot become durable communication principals",
                    ));
                }
                let subject = auth
                    .user_id
                    .clone()
                    .or_else(|| auth.username.clone())
                    .ok_or_else(|| {
                        communication_principal_unavailable(
                            "Managed communication credentials require a stable user identity",
                        )
                    })?;
                ("managed-user", subject)
            }
            AuthKind::AgentToken | AuthKind::ProjectCredential => {
                return Err(communication_principal_unavailable(
                    "Runner transport and Project credentials cannot become durable communication principals",
                ));
            }
        },
    };

    let mut hasher = Sha256::new();
    hasher.update(b"webcodex.communication.principal.v1\0");
    hasher.update(kind.as_bytes());
    hasher.update(b"\0");
    hasher.update(subject.as_bytes());
    Ok(CommunicationPrincipal {
        kind: kind.to_string(),
        digest: format!(
            "{COMMUNICATION_PRINCIPAL_DIGEST_PREFIX}{:x}",
            hasher.finalize()
        ),
    })
}

fn communication_principal_unavailable(message: &str) -> ToolResult {
    ToolResult::err_with_output(
        message,
        json!({
            "error_kind": "communication_principal_unavailable",
            "state_changed": false,
        }),
    )
    .with_recovery(RecoveryKind::UserAction)
}

fn access_from_endpoint(
    agent_id: Option<String>,
    endpoint_id: Option<String>,
    expected_controller_generation: Option<i64>,
) -> Result<ConversationAccess, ToolResult> {
    match (
        agent_id,
        endpoint_id,
        expected_controller_generation,
    ) {
        (None, None, None) => Ok(ConversationAccess::Human),
        (Some(agent_id), Some(endpoint_id), Some(expected_controller_generation)) => {
            Ok(ConversationAccess::Agent {
            agent_id,
            endpoint_id,
                expected_controller_generation,
            })
        }
        _ => Err(ToolResult::err_with_output(
            "agent_id, endpoint_id, and expected_controller_generation must be provided together for an Agent conversation view",
            json!({
                "error_kind": "invalid_conversation_access",
                "state_changed": false,
            }),
        )
        .with_recovery(RecoveryKind::FixInput)),
    }
}

pub(super) fn communication_store_unavailable() -> ToolResult {
    ToolResult::err_with_output(
        "Durable Agent and Conversation storage is unavailable in this runtime",
        json!({
            "error_kind": "communication_store_unavailable",
            "state_changed": false,
        }),
    )
    .with_recovery(RecoveryKind::UserAction)
}

fn communication_recovery_kind(
    error_kind: &str,
    store_failure_recovery: RecoveryKind,
) -> RecoveryKind {
    match error_kind {
        "communication_store_unavailable" => store_failure_recovery,
        "agent_profile_changed" => RecoveryKind::Reobserve,
        // A protected carrier conflict is not a transient transport failure.
        // Never suggest blind redispatch or moving the existing Task fence.
        "goal_project_fence_window_mismatch" | "goal_project_fence_unavailable" => RecoveryKind::UserAction,
        "endpoint_expired"
        | "endpoint_detached"
        | "endpoint_not_active"
        | "endpoint_generation_stale"
        | "wake_endpoint_fence_mismatch"
        | "wake_claim_stale" => RecoveryKind::Reconcile,
        _ => RecoveryKind::FixInput,
    }
}

pub(super) fn communication_error(
    error: CommunicationStoreError,
    store_failure_recovery: RecoveryKind,
) -> ToolResult {
    let recovery = communication_recovery_kind(error.code(), store_failure_recovery);
    ToolResult::err_with_output(
        error.message(),
        json!({
            "error_kind": error.code(),
            "message": error.message(),
            "current_profile_revision": error.current_profile_revision(),
            "state_changed": false,
        }),
    )
    .with_recovery(recovery)
}

pub(super) fn serialized_success<T: Serialize>(value: T) -> ToolResult {
    match to_value(value) {
        Ok(value) => ToolResult::ok(value),
        Err(error) => ToolResult::err_with_output(
            format!("Failed to serialize durable communication result: {error}"),
            json!({
                "error_kind": "communication_result_serialization_failed",
                "state_changed": false,
            }),
        )
        .with_recovery(RecoveryKind::NoAction),
    }
}

pub(super) fn agent_continuation_projection(
    db: &crate::db::Database,
    principal: &CommunicationPrincipal,
    bootstrap: crate::db::AgentConversationBootstrapRecord,
    binding: crate::agent_wake::AgentHostBindingStatus,
    observation: Option<crate::agent_wake::McpAppHostBindingObservation>,
    recovery_kind: Option<&str>,
) -> serde_json::Value {
    let wake = bootstrap.wake.as_ref();
    // Durable Wake state, not the lifetime of a process-local claim, owns
    // delivery truth. Retirement and consumption both remove an unresolved
    // Wake from bootstrap; only the exact consumption receipt proves takeover.
    let dispatch_observation = match wake.map(|wake| wake.state) {
        Some(AgentWakeState::Prepared) => Some("dispatch_prepared"),
        Some(AgentWakeState::Delivered) => Some("dispatch_accepted"),
        Some(AgentWakeState::DeliveryUnknown) => Some("dispatch_unknown"),
        Some(_) => None,
        None => observation
            .as_ref()
            .and_then(|observation| observation.active_wake_id.as_deref())
            .filter(|wake_id| {
                matches!(
                    db.has_consumed_agent_wake(
                        principal,
                        &bootstrap.acting_agent.agent_id,
                        &bootstrap.endpoint.endpoint_id,
                        bootstrap.endpoint.controller_generation,
                        wake_id,
                    ),
                    Ok(true)
                )
            })
            .map(|_| "continuation_consumed"),
    };
    json!({
        "agent_continuation": {
            "version": 1,
            "agent_id": bootstrap.acting_agent.agent_id,
            "display_name": bootstrap.acting_agent.display_name,
            "endpoint_id": bootstrap.endpoint.endpoint_id,
            "controller_generation": bootstrap.endpoint.controller_generation,
            "endpoint_lease_expires_at_unix_ms": bootstrap.endpoint.lease_expires_at_unix_ms,
            "host_binding": {
                "bound": binding.adapter_registered,
                "adapter_kind": binding.adapter_kind,
                "production_auto_resume_available": binding.production_auto_resume_available,
            },
            "wake": wake.map(|wake| json!({
                "wake_id": wake.wake_id,
                "state": wake.state,
                "revision": wake.revision,
                "wait_id": wake.wait_id,
                "wait_match_count": wake.wait_match_count,
                "wait_match_sequence": wake.wait_match_sequence,
            })),
            "queued_delivery_count": bootstrap.inbox.queued_delivery_count,
            "dispatch_observation": dispatch_observation,
            "recovery": recovery_kind.map(|kind| json!({ "kind": kind })),
        }
    })
}

impl ToolRuntime {
    pub(crate) fn create_agent_identity(
        &self,
        auth: Option<&AuthContext>,
        input: CreateAgentIdentityInput,
    ) -> ToolResult {
        let principal = match communication_principal(auth) {
            Ok(principal) => principal,
            Err(result) => return result,
        };
        let Some(db) = self.communication_db.as_ref() else {
            return communication_store_unavailable();
        };
        match db.create_agent_identity(
            &principal,
            NewAgentIdentity {
                handle: input.handle,
                display_name: input.display_name,
                description: input.description.unwrap_or_default(),
                specialty_labels: input.specialty_labels,
                idempotency_key: input.idempotency_key,
            },
        ) {
            Ok(result) => serialized_success(result),
            Err(error) => communication_error(error, RecoveryKind::RetrySame),
        }
    }

    pub(crate) fn list_agent_identities(
        &self,
        auth: Option<&AuthContext>,
        input: ListAgentIdentitiesInput,
    ) -> ToolResult {
        let principal = match communication_principal(auth) {
            Ok(principal) => principal,
            Err(result) => return result,
        };
        let Some(db) = self.communication_db.as_ref() else {
            return communication_store_unavailable();
        };
        match db.list_agent_identities(
            &principal,
            input.agent_id.as_deref(),
            input.offset.unwrap_or(0),
            communication_list_limit(input.limit),
        ) {
            Ok(result) => {
                let agents = result
                    .agents
                    .into_iter()
                    .map(|agent| {
                        let production_auto_resume_available = agent.active_endpoint_count > 0
                            && self.agent_continuations.as_ref().is_some_and(|controller| {
                                controller.production_auto_resume_available(
                                    &principal,
                                    &agent.agent_id,
                                    agent.current_controller_generation,
                                )
                            });
                        let agent_continuation_ref =
                            self.listed_agent_continuation_ref(&principal, &agent);
                        AgentIdentityReadinessProjection {
                            agent,
                            production_auto_resume_available,
                            agent_continuation_ref,
                        }
                    })
                    .collect();
                serialized_success(AgentIdentityReadinessPage {
                    total_count: result.total_count,
                    offset: result.offset,
                    next_offset: result.next_offset,
                    truncated: result.truncated,
                    agents,
                })
            }
            Err(error) => communication_error(error, RecoveryKind::RetrySame),
        }
    }

    pub(crate) fn update_agent_identity(
        &self,
        auth: Option<&AuthContext>,
        input: UpdateAgentIdentityInput,
    ) -> ToolResult {
        let principal = match communication_principal(auth) {
            Ok(principal) => principal,
            Err(result) => return result,
        };
        let Some(db) = self.communication_db.as_ref() else {
            return communication_store_unavailable();
        };
        match db.update_agent_identity(
            &principal,
            &input.agent_id,
            input.expected_profile_revision,
            AgentProfilePatch {
                handle: input.handle,
                display_name: input.display_name,
                description: input.description,
                specialty_labels: input.specialty_labels,
            },
        ) {
            Ok(result) => serialized_success(result),
            Err(error) => communication_error(error, RecoveryKind::Reconcile),
        }
    }

    pub(crate) fn attach_agent_endpoint(
        &self,
        auth: Option<&AuthContext>,
        input: RotateAgentContinuationEndpointInput,
    ) -> ToolResult {
        self.attach_agent_endpoint_for_window(auth, None, input)
    }

    pub(crate) fn attach_agent_endpoint_for_window(
        &self,
        auth: Option<&AuthContext>,
        window: Option<&crate::client_window::ClientWindow>,
        input: RotateAgentContinuationEndpointInput,
    ) -> ToolResult {
        let principal = match communication_principal(auth) {
            Ok(principal) => principal,
            Err(result) => return result,
        };
        let Some(db) = self.communication_db.as_ref() else {
            return communication_store_unavailable();
        };
        // Only authenticated request-scoped ChatGPT ClientWindow evidence can
        // reserve first-mount recovery. A bare principal, a caller-supplied
        // attachment label, or an unrelated MCP session is never a substitute.
        // This does not wake a model or mark the newly attached Endpoint live.
        let origin_window_key = window
            .filter(|window| window.source() == "openai-session")
            .map(crate::client_window::ClientWindow::key);
        match db.attach_agent_endpoint_with_host_window(
            &principal,
            NewAgentEndpoint {
                agent_id: input.agent_id,
                host: input.host,
                client_attachment_id: input.client_attachment_id,
                // Public/model/Console attachment cannot self-assert Host
                // continuation capability. Only process-local adapter
                // registration may transition this field to true.
                wake_capable: false,
                idempotency_key: input.idempotency_key,
            },
            origin_window_key,
        ) {
            Ok(result) => {
                if result.state_changed {
                    if let Some(controller) = self.agent_continuations.as_ref() {
                        controller.reconcile_attached_endpoint(
                            &result.endpoint.agent_id,
                            &result.endpoint.endpoint_id,
                            result.endpoint.controller_generation,
                        );
                    }
                }
                let agent_continuation_ref = self.issue_agent_continuation_ref(
                    &principal,
                    &result.endpoint.agent_id,
                    &result.endpoint.endpoint_id,
                    result.endpoint.controller_generation,
                );
                serialized_success(EndpointMutationProjection {
                    mutation: result,
                    agent_continuation_ref,
                })
            }
            Err(error) => communication_error(error, RecoveryKind::RetrySame),
        }
    }

    pub(crate) fn renew_agent_endpoint(
        &self,
        auth: Option<&AuthContext>,
        endpoint_id: String,
        expected_controller_generation: i64,
    ) -> ToolResult {
        let principal = match communication_principal(auth) {
            Ok(principal) => principal,
            Err(result) => return result,
        };
        let Some(db) = self.communication_db.as_ref() else {
            return communication_store_unavailable();
        };
        match db.renew_agent_endpoint(&principal, &endpoint_id, expected_controller_generation) {
            Ok(result) => serialized_success(result),
            Err(error) => communication_error(error, RecoveryKind::Reconcile),
        }
    }

    /// Host-integration boundary for registering a callable continuation
    /// adapter after an explicit Endpoint attach. This is intentionally not a
    /// model-facing tool: callback handles are process-local Host state.
    #[allow(dead_code)]
    pub(crate) fn register_agent_continuation_adapter(
        &self,
        auth: Option<&AuthContext>,
        agent_id: String,
        endpoint_id: String,
        expected_controller_generation: i64,
        adapter: std::sync::Arc<dyn crate::agent_wake::ContinuationAdapter>,
    ) -> ToolResult {
        let principal = match communication_principal(auth) {
            Ok(principal) => principal,
            Err(result) => return result,
        };
        let Some(controller) = self.agent_continuations.as_ref() else {
            return communication_store_unavailable();
        };
        match controller.register_endpoint_adapter(
            principal,
            agent_id,
            endpoint_id,
            expected_controller_generation,
            adapter,
        ) {
            Ok(endpoint) => serialized_success(json!({
                "endpoint": endpoint,
                "adapter_registered": true,
                "state_changed": true,
            })),
            Err(error) => communication_error(error, RecoveryKind::Reconcile),
        }
    }

    /// Host-integration boundary for withdrawing one exact callable adapter
    /// while preserving the durable Endpoint, Inbox, and Wake state.
    #[allow(dead_code)]
    pub(crate) fn unregister_agent_continuation_adapter(
        &self,
        auth: Option<&AuthContext>,
        agent_id: String,
        endpoint_id: String,
        expected_controller_generation: i64,
    ) -> ToolResult {
        let principal = match communication_principal(auth) {
            Ok(principal) => principal,
            Err(result) => return result,
        };
        let Some(controller) = self.agent_continuations.as_ref() else {
            return communication_store_unavailable();
        };
        match controller.unregister_endpoint_adapter(
            &principal,
            &agent_id,
            &endpoint_id,
            expected_controller_generation,
        ) {
            Ok(endpoint) => serialized_success(json!({
                "endpoint": endpoint,
                "adapter_registered": false,
                "state_changed": true,
            })),
            Err(error) => communication_error(error, RecoveryKind::Reconcile),
        }
    }

    fn issue_agent_continuation_ref(
        &self,
        principal: &crate::db::CommunicationPrincipal,
        agent_id: &str,
        endpoint_id: &str,
        controller_generation: i64,
    ) -> Option<String> {
        let db = self.communication_db.as_ref()?;
        match db.get_or_create_agent_continuation_reference(
            principal,
            agent_id,
            endpoint_id,
            controller_generation,
            chrono::Utc::now().timestamp_millis(),
        ) {
            Ok(record) => Some(format_agent_continuation_ref(record.ref_index)),
            Err(error) => {
                tracing::warn!(
                    error_kind = error.code(),
                    "agent continuation ref was not issued"
                );
                None
            }
        }
    }

    fn listed_agent_continuation_ref(
        &self,
        principal: &crate::db::CommunicationPrincipal,
        agent: &crate::db::DurableAgentIdentity,
    ) -> Option<String> {
        if agent.active_endpoint_count != 1 || agent.current_controller_generation < 1 {
            return None;
        }
        self.current_agent_continuation_ref(principal, &agent.agent_id, Some(agent.current_controller_generation))
    }

    /// Read the exact current live carrier; a ref is a presentation selector, not authority.
    pub(super) fn current_agent_continuation_ref(
        &self,
        principal: &CommunicationPrincipal,
        agent_id: &str,
        expected_generation: Option<i64>,
    ) -> Option<String> {
        let db = self.communication_db.as_ref()?;
        let live = match db.current_live_continuation_endpoint(principal, agent_id) {
            Ok(live) => live,
            Err(error) => {
                tracing::warn!(
                    error_kind = error.code(),
                    "agent continuation ref was not issued for the listed Agent"
                );
                return None;
            }
        };
        let (endpoint_id, generation) = live?;
        if expected_generation.is_some_and(|expected| generation != expected) {
            return None;
        }
        self.issue_agent_continuation_ref(principal, agent_id, &endpoint_id, generation)
    }

    fn resolve_agent_continuation_selector(
        &self,
        auth: Option<&AuthContext>,
        agent_continuation_ref: Option<String>,
        agent_id: Option<String>,
        endpoint_id: Option<String>,
        expected_controller_generation: Option<i64>,
    ) -> Result<(String, String, i64), ToolResult> {
        let tuple_supplied =
            agent_id.is_some() || endpoint_id.is_some() || expected_controller_generation.is_some();
        if let Some(agent_continuation_ref) = agent_continuation_ref {
            if tuple_supplied {
                return Err(selector_input_error(
                    "ambiguous_agent_continuation_selector",
                    "Pass agent_continuation_ref or the exact agent_id, endpoint_id, and expected_controller_generation, not both.",
                ));
            }
            let ref_index = parse_agent_continuation_ref(&agent_continuation_ref)
                .ok_or_else(|| {
                    selector_input_error(
                        "invalid_agent_continuation_ref",
                        "agent_continuation_ref must be a server-issued ~ac selector from rotate_agent_continuation_endpoint or list_agent_identities.",
                    )
                })?;
            let principal = communication_principal(auth)?;
            let Some(db) = self.communication_db.as_ref() else {
                return Err(communication_store_unavailable());
            };
            let record = match db.lookup_agent_continuation_reference(&principal, ref_index) {
                Ok(record) => record,
                Err(error) => {
                    return Err(communication_error(error, RecoveryKind::UserAction));
                }
            };
            let Some(record) = record else {
                return Err(selector_input_error(
                    "unknown_agent_continuation_ref",
                    "agent_continuation_ref does not name a continuation for this caller. Read list_agent_identities or rotate_agent_continuation_endpoint again.",
                ));
            };
            return Ok((
                record.agent_id,
                record.endpoint_id,
                record.controller_generation,
            ));
        }
        match (agent_id, endpoint_id, expected_controller_generation) {
            (Some(agent_id), Some(endpoint_id), Some(expected_controller_generation)) => {
                Ok((agent_id, endpoint_id, expected_controller_generation))
            }
            _ => Err(selector_input_error(
                "incomplete_agent_continuation_selector",
                "Pass agent_continuation_ref or all of agent_id, endpoint_id, and expected_controller_generation.",
            )),
        }
    }

    pub(crate) fn present_agent_continuation_with_selector(
        &self,
        auth: Option<&AuthContext>,
        window: Option<&crate::client_window::ClientWindow>,
        agent_continuation_ref: Option<String>,
        agent_id: Option<String>,
        endpoint_id: Option<String>,
        expected_controller_generation: Option<i64>,
    ) -> ToolResult {
        let (agent_id, endpoint_id, expected_controller_generation) = match self
            .resolve_agent_continuation_selector(
                auth,
                agent_continuation_ref,
                agent_id,
                endpoint_id,
                expected_controller_generation,
            ) {
            Ok(tuple) => tuple,
            Err(result) => return result,
        };
        self.present_agent_continuation_for_window(
            auth, window, agent_id, endpoint_id, expected_controller_generation,
        )
    }

    #[cfg(test)]
    pub(crate) fn present_agent_continuation(
        &self,
        auth: Option<&AuthContext>,
        agent_id: String,
        endpoint_id: String,
        expected_controller_generation: i64,
    ) -> ToolResult {
        self.present_agent_continuation_for_window(
            auth, None, agent_id, endpoint_id, expected_controller_generation,
        )
    }

    fn present_agent_continuation_for_window(
        &self,
        auth: Option<&AuthContext>,
        window: Option<&crate::client_window::ClientWindow>,
        agent_id: String,
        endpoint_id: String,
        expected_controller_generation: i64,
    ) -> ToolResult {
        let principal = match communication_principal(auth) {
            Ok(principal) => principal,
            Err(result) => return result,
        };
        let Some(db) = self.communication_db.as_ref() else {
            return communication_store_unavailable();
        };
        let bootstrap = match db.bootstrap_agent_conversation(
            &principal,
            &agent_id,
            &endpoint_id,
            expected_controller_generation,
            None,
            None,
        ) {
            Ok(bootstrap) => bootstrap,
            Err(error) => return communication_error(error, RecoveryKind::Reconcile),
        };
        // Presentation must not promise a bindable card for an Endpoint reserved
        // for another Host Window. Only an explicit authorized rotation may move it.
        if let Some(window) = window {
            match db.mcp_app_registration_window_allows(
                &principal, &agent_id, &endpoint_id, expected_controller_generation,
                Some(window.key()),
            ) {
                Ok(true) => {}
                Ok(false) => return ToolResult::err_with_output(
                    "This Endpoint belongs to another Host Window. Return to that Window or explicitly rotate the Endpoint to move continuation here.",
                    json!({"error_kind": "host_window_mismatch", "state_changed": false}),
                ).with_recovery(RecoveryKind::UserAction),
                Err(error) => return communication_error(error, RecoveryKind::Reconcile),
            }
        }
        let binding = self
            .agent_continuations
            .as_ref()
            .map(|controller| {
                controller.binding_status(&agent_id, &endpoint_id, expected_controller_generation)
            })
            .unwrap_or(crate::agent_wake::AgentHostBindingStatus {
                adapter_registered: false,
                adapter_kind: None,
                production_auto_resume_available: false,
            });
        let observation = self.agent_continuations.as_ref().and_then(|controller| {
            controller.mcp_app_binding_observation(
                &agent_id,
                &endpoint_id,
                expected_controller_generation,
            )
        });
        ToolResult::ok(agent_continuation_projection(
            db,
            &principal,
            bootstrap,
            binding,
            observation,
            None,
        ))
    }

    #[cfg(test)]
    pub(crate) fn agent_continuation_bind(
        &self,
        auth: Option<&AuthContext>,
        agent_id: String,
        endpoint_id: String,
        expected_controller_generation: i64,
        binding_id: String,
    ) -> ToolResult {
        self.agent_continuation_bind_for_window(
            auth,
            None,
            agent_id,
            endpoint_id,
            expected_controller_generation,
            binding_id,
        )
    }

    pub(crate) async fn agent_continuation_bind_and_recover_for_window(
        &self,
        auth: Option<&AuthContext>,
        window: Option<&crate::client_window::ClientWindow>,
        agent_id: String,
        endpoint_id: String,
        expected_controller_generation: i64,
        binding_id: String,
        standby: bool,
    ) -> ToolResult {
        let result = self.agent_continuation_bind_mode_for_window(
            auth, window, agent_id.clone(), endpoint_id.clone(),
            expected_controller_generation, binding_id.clone(), standby,
        );
        if result.success && result.output["view_superseded"] == true {
            return result;
        }
        if !result.success {
            // A failed tools/call may become an opaque Host RPC error. Preserve
            // the exact expiry decision as an observation, not a successful bind.
            // Recovery still independently verifies Window continuity and generation.
            if result.output["error_kind"] == "endpoint_expired" {
                return ToolResult::ok(json!({
                    "endpoint_recovery_required": true,
                    "state_changed": false,
                }));
            }
            return result;
        }
        // Bind has authenticated this exact Agent/Endpoint. Recover only its
        // expired Goal Attempts under the watchdog's existing recovery fences.
        if let (Ok(principal), Some(db)) = (communication_principal(auth), self.communication_db.as_ref()) {
            let scan_db = db.clone();
            let scan_agent = agent_id.clone();
            let candidates = tokio::task::spawn_blocking(move || {
                scan_db.reconnect_goal_recovery_candidates(
                    &principal, &scan_agent, chrono::Utc::now().timestamp_millis(),
                )
            }).await;
            match candidates {
                Ok(Ok(page)) => {
                    let mut changed = false;
                    for row in &page.observations {
                        changed |= crate::goal_wake_recovery::recover_expired_attempt(
                            db, &self.runner_registry, self.agent_continuations.as_ref(), row,
                        ).await;
                    }
                    if changed {
                        let mut refreshed = self.agent_continuation_state_for_window(
                            auth, window, agent_id, endpoint_id,
                            expected_controller_generation, binding_id,
                        );
                        if refreshed.success { refreshed.output["state_changed"] = json!(true); }
                        return refreshed;
                    }
                }
                Ok(Err(error)) => tracing::warn!("Reconnect recovery scan failed: {error}"),
                Err(error) => tracing::warn!("Reconnect recovery scan worker failed: {error}"),
            }
        }
        result
    }

    #[cfg(test)]
    pub(crate) fn agent_continuation_bind_for_window(
        &self,
        auth: Option<&AuthContext>,
        window: Option<&crate::client_window::ClientWindow>,
        agent_id: String,
        endpoint_id: String,
        expected_controller_generation: i64,
        binding_id: String,
    ) -> ToolResult {
        self.agent_continuation_bind_mode_for_window(
            auth, window, agent_id, endpoint_id, expected_controller_generation, binding_id, false,
        )
    }

    fn agent_continuation_bind_mode_for_window(
        &self,
        auth: Option<&AuthContext>,
        window: Option<&crate::client_window::ClientWindow>,
        agent_id: String,
        endpoint_id: String,
        expected_controller_generation: i64,
        binding_id: String,
        standby: bool,
    ) -> ToolResult {
        let principal = match communication_principal(auth) {
            Ok(principal) => principal,
            Err(result) => return result,
        };
        let Some(controller) = self.agent_continuations.as_ref() else {
            return communication_store_unavailable();
        };
        let Some(db) = self.communication_db.as_ref() else {
            return communication_store_unavailable();
        };
        let _endpoint = match controller.register_mcp_app_binding(
            principal.clone(),
            agent_id.clone(),
            endpoint_id.clone(),
            expected_controller_generation,
            binding_id,
            window.map(crate::client_window::ClientWindow::key),
            standby,
        ) {
            Ok(result) => result,
            Err(error) if error.code() == "host_view_superseded" =>
                return ToolResult::ok(json!({"view_superseded": true, "state_changed": false})),
            Err(error) => return communication_error(error, RecoveryKind::Reconcile),
        };
        let bootstrap = match db.bootstrap_agent_conversation(
            &principal,
            &agent_id,
            &endpoint_id,
            expected_controller_generation,
            None,
            None,
        ) {
            Ok(bootstrap) => bootstrap,
            Err(error) => return communication_error(error, RecoveryKind::Reconcile),
        };
        let binding =
            controller.binding_status(&agent_id, &endpoint_id, expected_controller_generation);
        let observation = controller.mcp_app_binding_observation(
            &agent_id,
            &endpoint_id,
            expected_controller_generation,
        );
        let mut output = agent_continuation_projection(db, &principal, bootstrap, binding, observation, None);
        output["state_changed"] = json!(true);
        ToolResult::ok(output)
    }

    pub(crate) fn agent_continuation_recover_endpoint_for_window(
        &self,
        auth: Option<&AuthContext>,
        window: Option<&crate::client_window::ClientWindow>,
        agent_id: String,
        endpoint_id: String,
        expected_controller_generation: i64,
        binding_id: String,
    ) -> ToolResult {
        let principal = match communication_principal(auth) {
            Ok(principal) => principal,
            Err(result) => return result,
        };
        let Some(controller) = self.agent_continuations.as_ref() else {
            return communication_store_unavailable();
        };
        let Some(db) = self.communication_db.as_ref() else {
            return communication_store_unavailable();
        };
        let recovery = match controller.recover_expired_mcp_app_endpoint(
            &principal,
            &agent_id,
            &endpoint_id,
            expected_controller_generation,
            &binding_id,
            window.map(crate::client_window::ClientWindow::key),
        ) {
            Ok(recovery) => recovery,
            Err(error) => return communication_error(error, RecoveryKind::Reconcile),
        };
        let (
            current_endpoint_id,
            current_generation,
            replacement,
            replayed,
            state_changed,
            successor_needs_recovery,
        ) = match recovery {
            crate::db::McpAppEndpointRecovery::Live { endpoint } => (
                endpoint.endpoint_id,
                endpoint.controller_generation,
                json!({
                    "kind": "controller_live",
                    "replacement": null,
                    "successor_needs_recovery": false,
                }),
                false,
                false,
                false,
            ),
            crate::db::McpAppEndpointRecovery::Replaced {
                from_endpoint_id,
                from_controller_generation,
                endpoint,
                replayed,
                state_changed,
                successor_needs_recovery,
            } => {
                let replacement_endpoint_id = endpoint.endpoint_id.clone();
                let replacement_generation = endpoint.controller_generation;
                (
                    replacement_endpoint_id.clone(),
                    replacement_generation,
                    json!({
                        "kind": "endpoint_replaced",
                        "replacement": {
                            "agent_id": agent_id,
                            "from_endpoint_id": from_endpoint_id,
                            "from_controller_generation": from_controller_generation,
                            "endpoint_id": replacement_endpoint_id,
                            "controller_generation": replacement_generation,
                            "reason": "endpoint_expired",
                        },
                        "successor_needs_recovery": successor_needs_recovery,
                    }),
                    replayed,
                    state_changed,
                    successor_needs_recovery,
                )
            }
        };
        if successor_needs_recovery {
            return ToolResult::ok(json!({
                "agent_continuation": null,
                "endpoint_recovery": replacement,
                "replayed": replayed,
                "state_changed": state_changed,
            }));
        }
        let bootstrap = match db.bootstrap_agent_conversation(
            &principal,
            &agent_id,
            &current_endpoint_id,
            current_generation,
            None,
            None,
        ) {
            Ok(bootstrap) => bootstrap,
            Err(error) => return communication_error(error, RecoveryKind::Reconcile),
        };
        let binding =
            controller.binding_status(&agent_id, &current_endpoint_id, current_generation);
        let observation = controller.mcp_app_binding_observation(
            &agent_id,
            &current_endpoint_id,
            current_generation,
        );
        let mut output = agent_continuation_projection(db, &principal, bootstrap, binding, observation, None);
        output["endpoint_recovery"] = replacement;
        output["replayed"] = json!(replayed);
        output["state_changed"] = json!(state_changed);
        ToolResult::ok(output)
    }

    #[cfg(test)]
    pub(crate) fn agent_continuation_state(
        &self,
        auth: Option<&AuthContext>,
        agent_id: String,
        endpoint_id: String,
        expected_controller_generation: i64,
        binding_id: String,
    ) -> ToolResult {
        self.agent_continuation_state_for_window(
            auth,
            None,
            agent_id,
            endpoint_id,
            expected_controller_generation,
            binding_id,
        )
    }

    pub(crate) fn agent_continuation_state_for_window(
        &self,
        auth: Option<&AuthContext>,
        window: Option<&crate::client_window::ClientWindow>,
        agent_id: String,
        endpoint_id: String,
        expected_controller_generation: i64,
        binding_id: String,
    ) -> ToolResult {
        let principal = match communication_principal(auth) {
            Ok(principal) => principal,
            Err(result) => return result,
        };
        let Some(controller) = self.agent_continuations.as_ref() else {
            return communication_store_unavailable();
        };
        let Some(db) = self.communication_db.as_ref() else {
            return communication_store_unavailable();
        };
        let state = match controller.mcp_app_binding_state(
            &principal,
            &agent_id,
            &endpoint_id,
            expected_controller_generation,
            &binding_id,
            window.map(crate::client_window::ClientWindow::key),
        ) {
            Ok(result) => result,
            Err(error) => return communication_error(error, RecoveryKind::Reconcile),
        };
        let (observation, recovery_kind) = match state {
            crate::agent_wake::McpAppBindingState::Bound(observation) => (Some(observation), None),
            crate::agent_wake::McpAppBindingState::RestartRecovery => {
                (None, Some("host_binding_missing_in_process"))
            }
            crate::agent_wake::McpAppBindingState::SupersededView => {
                // Successful, bounded observation: Hosts may erase business
                // error payloads. No new binding, heartbeat or dispatch.
                return ToolResult::ok(json!({"view_superseded": true}));
            }
        };
        let bootstrap = match db.bootstrap_agent_conversation(
            &principal,
            &agent_id,
            &endpoint_id,
            expected_controller_generation,
            None,
            // Observe the current unresolved Wake after the previous one is
            // consumed. Keep the old claim in the controller for a late ACK;
            // acquire retires it when the View actually takes the next Wake.
            None,
        ) {
            Ok(bootstrap) => bootstrap,
            Err(error) => return communication_error(error, RecoveryKind::Reconcile),
        };
        let binding =
            controller.binding_status(&agent_id, &endpoint_id, expected_controller_generation);
        ToolResult::ok(agent_continuation_projection(
            db,
            &principal,
            bootstrap,
            binding,
            observation,
            recovery_kind,
        ))
    }

    #[cfg(test)]
    pub(crate) fn agent_continuation_wake_acquire(
        &self,
        auth: Option<&AuthContext>,
        agent_id: String,
        endpoint_id: String,
        expected_controller_generation: i64,
        binding_id: String,
    ) -> ToolResult {
        self.agent_continuation_wake_acquire_for_window(
            auth,
            None,
            agent_id,
            endpoint_id,
            expected_controller_generation,
            binding_id,
        )
    }

    pub(crate) fn agent_continuation_wake_acquire_for_window(
        &self,
        auth: Option<&AuthContext>,
        window: Option<&crate::client_window::ClientWindow>,
        agent_id: String,
        endpoint_id: String,
        expected_controller_generation: i64,
        binding_id: String,
    ) -> ToolResult {
        let principal = match communication_principal(auth) {
            Ok(principal) => principal,
            Err(result) => return result,
        };
        let Some(controller) = self.agent_continuations.as_ref() else {
            return communication_store_unavailable();
        };
        match controller.acquire_mcp_app_wake(
            &principal,
            &agent_id,
            &endpoint_id,
            expected_controller_generation,
            &binding_id,
            window.map(crate::client_window::ClientWindow::key),
        ) {
            Ok(acquisition) => {
                let state_changed = acquisition
                    .as_ref()
                    .is_some_and(|acquisition| !acquisition.replayed);
                ToolResult::ok(json!({
                    "agent_id": agent_id,
                    "endpoint_id": endpoint_id,
                    "controller_generation": expected_controller_generation,
                    "adapter_kind": crate::agent_wake::MCP_APP_CONTINUATION_ADAPTER_KIND,
                    "wake": acquisition.map(|acquisition| json!({
                        "wake_id": acquisition.wake_id,
                        "attempt_id": acquisition.attempt_id,
                        "state": acquisition.wake_state,
                        "revision": acquisition.wake_revision,
                        "queued_delivery_count": acquisition.queued_delivery_count,
                        "inbox_high_watermark": acquisition.inbox_high_watermark,
                        "dispatch_observation": acquisition.dispatch_phase.map(|phase| phase.as_str()),
                        "replayed": acquisition.replayed,
                    })),
                    "state_changed": state_changed,
                }))
            }
            Err(error) => communication_error(error, RecoveryKind::Reconcile),
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[cfg(test)]
    pub(crate) fn agent_continuation_wake_prepare(
        &self,
        auth: Option<&AuthContext>,
        agent_id: String,
        endpoint_id: String,
        expected_controller_generation: i64,
        binding_id: String,
        wake_id: String,
        attempt_id: String,
    ) -> ToolResult {
        self.agent_continuation_wake_prepare_for_window(
            auth,
            None,
            agent_id,
            endpoint_id,
            expected_controller_generation,
            binding_id,
            wake_id,
            attempt_id,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn agent_continuation_wake_prepare_for_window(
        &self,
        auth: Option<&AuthContext>,
        window: Option<&crate::client_window::ClientWindow>,
        agent_id: String,
        endpoint_id: String,
        expected_controller_generation: i64,
        binding_id: String,
        wake_id: String,
        attempt_id: String,
    ) -> ToolResult {
        let principal = match communication_principal(auth) {
            Ok(principal) => principal,
            Err(result) => return result,
        };
        let Some(controller) = self.agent_continuations.as_ref() else {
            return communication_store_unavailable();
        };
        match controller.prepare_mcp_app_wake(
            &principal,
            &agent_id,
            &endpoint_id,
            expected_controller_generation,
            &binding_id,
            window.map(crate::client_window::ClientWindow::key),
            &wake_id,
            &attempt_id,
        ) {
            Ok(prepared) => ToolResult::ok(json!({
                "agent_id": agent_id,
                "endpoint_id": endpoint_id,
                "controller_generation": expected_controller_generation,
                "wake_id": prepared.wake_id,
                "attempt_id": prepared.attempt_id,
                "wake_revision": prepared.wake_revision,
                "dispatch_observation": crate::agent_wake::McpAppDispatchPhase::Prepared.as_str(),
                "state_changed": true,
                // Only the ModelHidden MCP Apps prepare response carries this bounded
                // protocol payload. Standard structuredContent survives Host bridges;
                // custom ToolResult _meta is not a correctness prerequisite. Typed
                // audit/Session projections and name-based trace suppression omit it.
                "app_protocol": {
                    "automatic_message": prepared.automatic_message,
                }
            })),
            Err(error) => communication_error(error, RecoveryKind::Reconcile),
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[cfg(test)]
    pub(crate) fn agent_continuation_wake_finish(
        &self,
        auth: Option<&AuthContext>,
        agent_id: String,
        endpoint_id: String,
        expected_controller_generation: i64,
        binding_id: String,
        wake_id: String,
        attempt_id: String,
        outcome: String,
    ) -> ToolResult {
        self.agent_continuation_wake_finish_for_window(
            auth,
            None,
            agent_id,
            endpoint_id,
            expected_controller_generation,
            binding_id,
            wake_id,
            attempt_id,
            outcome,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn agent_continuation_wake_finish_for_window(
        &self,
        auth: Option<&AuthContext>,
        window: Option<&crate::client_window::ClientWindow>,
        agent_id: String,
        endpoint_id: String,
        expected_controller_generation: i64,
        binding_id: String,
        wake_id: String,
        attempt_id: String,
        outcome: String,
        host_issue: Option<webcodex_tool_contracts::tool_call::AgentHostDispatchIssue>,
    ) -> ToolResult {
        let dispatch_accepted = match outcome.as_str() {
            "dispatch_accepted" => true,
            "delivery_unknown" => false,
            _ => {
                return ToolResult::err_with_output(
                    "outcome must be dispatch_accepted or delivery_unknown",
                    json!({
                        "error_kind": "invalid_dispatch_outcome",
                        "state_changed": false,
                    }),
                )
                .with_recovery(RecoveryKind::FixInput)
            }
        };
        if dispatch_accepted && host_issue.is_some() {
            return ToolResult::err_with_output(
                "host_issue is only valid with delivery_unknown",
                json!({"error_kind":"invalid_dispatch_observation","state_changed":false}),
            )
            .with_recovery(RecoveryKind::FixInput);
        }
        let principal = match communication_principal(auth) {
            Ok(principal) => principal,
            Err(result) => return result,
        };
        let Some(controller) = self.agent_continuations.as_ref() else {
            return communication_store_unavailable();
        };
        match controller.finish_mcp_app_wake(
            &principal,
            &agent_id,
            &endpoint_id,
            expected_controller_generation,
            &binding_id,
            window.map(crate::client_window::ClientWindow::key),
            &wake_id,
            &attempt_id,
            dispatch_accepted,
            matches!(host_issue, Some(webcodex_tool_contracts::tool_call::AgentHostDispatchIssue::Unsupported)),
        ) {
            Ok(finished) => {
                if !dispatch_accepted && finished.state_changed {
                    tracing::warn!(wake_id = %wake_id, attempt_id = %attempt_id,
                        host_issue = ?host_issue, "Host Wake dispatch unconfirmed");
                }
                ToolResult::ok(json!({
                    "agent_id": agent_id,
                    "endpoint_id": endpoint_id,
                    "controller_generation": expected_controller_generation,
                    "wake_id": finished.wake.wake_id,
                    "attempt_id": attempt_id,
                    "wake_state": finished.wake.state,
                    "wake_revision": finished.wake.revision,
                    "dispatch_observation": finished.dispatch_phase.as_str(),
                    "continuation_consumed": finished.wake.state == AgentWakeState::Consumed,
                    "state_changed": finished.state_changed,
                }))
            }
            Err(error) => communication_error(error, RecoveryKind::Reconcile),
        }
    }

    #[cfg(test)]
    pub(crate) fn agent_continuation_unbind(
        &self,
        auth: Option<&AuthContext>,
        agent_id: String,
        endpoint_id: String,
        expected_controller_generation: i64,
        binding_id: String,
    ) -> ToolResult {
        self.agent_continuation_unbind_for_window(
            auth,
            None,
            agent_id,
            endpoint_id,
            expected_controller_generation,
            binding_id,
        )
    }

    pub(crate) fn agent_continuation_unbind_for_window(
        &self,
        auth: Option<&AuthContext>,
        window: Option<&crate::client_window::ClientWindow>,
        agent_id: String,
        endpoint_id: String,
        expected_controller_generation: i64,
        binding_id: String,
    ) -> ToolResult {
        let principal = match communication_principal(auth) {
            Ok(principal) => principal,
            Err(result) => return result,
        };
        let Some(controller) = self.agent_continuations.as_ref() else {
            return communication_store_unavailable();
        };
        match controller.unregister_mcp_app_binding(
            &principal,
            &agent_id,
            &endpoint_id,
            expected_controller_generation,
            &binding_id,
            window.map(crate::client_window::ClientWindow::key),
        ) {
            Ok(endpoint) => serialized_success(json!({
                "agent_id": agent_id,
                "endpoint_id": endpoint.endpoint_id,
                "controller_generation": endpoint.controller_generation,
                "adapter_kind": crate::agent_wake::MCP_APP_CONTINUATION_ADAPTER_KIND,
                "wake_capable": endpoint.wake_capable,
                "state_changed": true,
            })),
            Err(error) => communication_error(error, RecoveryKind::Reconcile),
        }
    }

    pub(crate) fn detach_agent_endpoint(
        &self,
        auth: Option<&AuthContext>,
        input: DetachAgentEndpointInput,
    ) -> ToolResult {
        let principal = match communication_principal(auth) {
            Ok(principal) => principal,
            Err(result) => return result,
        };
        let Some(db) = self.communication_db.as_ref() else {
            return communication_store_unavailable();
        };
        match db.detach_agent_endpoint(&principal, &input.endpoint_id) {
            Ok(result) => {
                if let Some(controller) = self.agent_continuations.as_ref() {
                    controller.endpoint_detached(
                        &result.endpoint.agent_id,
                        &result.endpoint.endpoint_id,
                        result.endpoint.controller_generation,
                    );
                }
                serialized_success(EndpointMutationProjection {
                    mutation: result,
                    agent_continuation_ref: None,
                })
            }
            Err(error) => communication_error(error, RecoveryKind::RetrySame),
        }
    }

    pub(crate) fn create_conversation(
        &self,
        auth: Option<&AuthContext>,
        input: CreateConversationInput,
    ) -> ToolResult {
        let principal = match communication_principal(auth) {
            Ok(principal) => principal,
            Err(result) => return result,
        };
        let Some(db) = self.communication_db.as_ref() else {
            return communication_store_unavailable();
        };
        match db.create_conversation(
            &principal,
            NewConversation {
                title: input.title,
                agent_ids: input.agent_ids,
                idempotency_key: input.idempotency_key,
            },
        ) {
            Ok(result) => serialized_success(result),
            Err(error) => communication_error(error, RecoveryKind::RetrySame),
        }
    }

    pub(crate) fn list_conversations(
        &self,
        auth: Option<&AuthContext>,
        input: ListConversationsInput,
    ) -> ToolResult {
        let principal = match communication_principal(auth) {
            Ok(principal) => principal,
            Err(result) => return result,
        };
        let access = match access_from_endpoint(
            input.agent_id,
            input.endpoint_id,
            input.expected_controller_generation,
        ) {
            Ok(access) => access,
            Err(result) => return result,
        };
        let Some(db) = self.communication_db.as_ref() else {
            return communication_store_unavailable();
        };
        match db.list_conversations(
            &principal,
            &access,
            input.offset.unwrap_or(0),
            communication_list_limit(input.limit),
        ) {
            Ok(result) => serialized_success(result),
            Err(error) => communication_error(error, RecoveryKind::RetrySame),
        }
    }

    pub(crate) fn read_conversation(
        &self,
        auth: Option<&AuthContext>,
        input: ReadConversationInput,
    ) -> ToolResult {
        let principal = match communication_principal(auth) {
            Ok(principal) => principal,
            Err(result) => return result,
        };
        let access = match access_from_endpoint(
            input.agent_id,
            input.endpoint_id,
            input.expected_controller_generation,
        ) {
            Ok(access) => access,
            Err(result) => return result,
        };
        let Some(db) = self.communication_db.as_ref() else {
            return communication_store_unavailable();
        };
        match db.read_conversation(
            &principal,
            &access,
            &input.conversation_id,
            input.after_seq.unwrap_or(0),
            communication_list_limit(input.limit),
        ) {
            Ok(result) => serialized_success(result),
            Err(error) => communication_error(error, RecoveryKind::RetrySame),
        }
    }

    pub(crate) fn post_conversation_message(
        &self,
        auth: Option<&AuthContext>,
        input: PostConversationMessageInput,
    ) -> ToolResult {
        let principal = match communication_principal(auth) {
            Ok(principal) => principal,
            Err(result) => return result,
        };
        let Some(db) = self.communication_db.as_ref() else {
            return communication_store_unavailable();
        };
        match db.post_conversation_message(
            &principal,
            NewConversationMessage {
                conversation_id: input.conversation_id,
                body: input.body,
                author_agent_id: input.author_agent_id,
                endpoint_id: input.endpoint_id,
                expected_controller_generation: input.expected_controller_generation,
                recipient_agent_ids: input.recipient_agent_ids,
                reply_to: input.reply_to,
                idempotency_key: input.idempotency_key,
                wake_reply_id: input.wake_reply_id,
                reply_operation_index: input.reply_operation_index,
            },
        ) {
            Ok(result) => {
                if result.state_changed {
                    if let Some(controller) = self.agent_continuations.as_ref() {
                        let mut recipients = result
                            .message
                            .deliveries
                            .iter()
                            .map(|delivery| delivery.recipient_agent_id.as_str())
                            .collect::<Vec<_>>();
                        recipients.sort_unstable();
                        recipients.dedup();
                        for recipient in recipients {
                            controller.schedule_agent(recipient);
                        }
                    }
                }
                serialized_success(result)
            }
            Err(error) => communication_error(error, RecoveryKind::RetrySame),
        }
    }

    pub(crate) fn list_agent_inbox(
        &self,
        auth: Option<&AuthContext>,
        input: ListAgentInboxInput,
    ) -> ToolResult {
        let principal = match communication_principal(auth) {
            Ok(principal) => principal,
            Err(result) => return result,
        };
        let Some(db) = self.communication_db.as_ref() else {
            return communication_store_unavailable();
        };
        match db.list_agent_inbox(
            &principal,
            &input.agent_id,
            &input.endpoint_id,
            input.expected_controller_generation,
            input.after_delivery_order.unwrap_or(0),
            communication_list_limit(input.limit),
        ) {
            Ok(result) => serialized_success(result),
            Err(error) => communication_error(error, RecoveryKind::RetrySame),
        }
    }

    pub(crate) fn consume_agent_deliveries(
        &self,
        auth: Option<&AuthContext>,
        input: ConsumeAgentDeliveriesInput,
    ) -> ToolResult {
        let principal = match communication_principal(auth) {
            Ok(principal) => principal,
            Err(result) => return result,
        };
        let Some(db) = self.communication_db.as_ref() else {
            return communication_store_unavailable();
        };
        match db.consume_agent_deliveries(
            &principal,
            &input.agent_id,
            &input.endpoint_id,
            input.expected_controller_generation,
            input.delivery_ids,
        ) {
            Ok(result) => serialized_success(result),
            Err(error) => communication_error(error, RecoveryKind::RetrySame),
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[cfg(test)]
    pub(crate) fn consume_agent_wake(
        &self, auth: Option<&AuthContext>, agent_id: String, endpoint_id: String,
        expected_controller_generation: i64, wake_id: String, consume_token: String,
    ) -> ToolResult {
        self.consume_agent_wake_mode(auth, None, agent_id, endpoint_id, expected_controller_generation,
            wake_id, consume_token, false)
    }

    pub(crate) fn consume_agent_wake_mode(
        &self,
        auth: Option<&AuthContext>,
        window: Option<&crate::client_window::ClientWindow>,
        agent_id: String,
        endpoint_id: String,
        expected_controller_generation: i64,
        wake_id: String,
        consume_token: String,
        require_project_fence: bool,
    ) -> ToolResult {
        let principal = match communication_principal(auth) {
            Ok(principal) => principal,
            Err(result) => return result,
        };
        let Some(db) = self.communication_db.as_ref() else {
            return communication_store_unavailable();
        };
        let result = if let Some(window) = window {
            db.consume_agent_wake_for_host_window(&principal, &agent_id, &endpoint_id,
                expected_controller_generation, &wake_id, &consume_token,
                window.key(), require_project_fence)
        } else if require_project_fence {
            return ToolResult::err("Strict execution requires canonical Host Window provenance");
        } else {
            db.consume_agent_wake(&principal,&agent_id,&endpoint_id,
                expected_controller_generation,&wake_id,&consume_token)
        };
        match result {
            Ok(result) => {
                if result.state_changed {
                    if let Some(controller) = self.agent_continuations.as_ref() {
                        controller.schedule_agent(&agent_id);
                    }
                }
                serialized_success(result)
            }
            Err(error) => communication_error(error, RecoveryKind::RetrySame),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn bootstrap_agent_conversation(
        &self,
        auth: Option<&AuthContext>,
        agent_id: String,
        endpoint_id: String,
        expected_controller_generation: i64,
        conversation_id: Option<String>,
        wake_id: Option<String>,
        activation_idempotency_key: Option<String>,
    ) -> ToolResult {
        let principal = match communication_principal(auth) {
            Ok(principal) => principal,
            Err(result) => return result,
        };
        let Some(db) = self.communication_db.as_ref() else {
            return communication_store_unavailable();
        };
        let mut bootstrap = match db.bootstrap_agent_conversation(
            &principal,
            &agent_id,
            &endpoint_id,
            expected_controller_generation,
            conversation_id.as_deref(),
            wake_id.as_deref(),
        ) {
            Ok(bootstrap) => bootstrap,
            Err(error) => return communication_error(error, RecoveryKind::Reconcile),
        };
        let wake_activation =
            if let Some(activation_idempotency_key) = activation_idempotency_key.as_deref() {
                let Some(wake) = bootstrap.wake.as_ref() else {
                    return communication_error(
                        CommunicationStoreError::new(
                            "wake_not_found",
                            "No unresolved Agent Wake is available for explicit activation",
                        ),
                        RecoveryKind::Reconcile,
                    );
                };
                let activation = match db.accept_explicit_agent_wake_activation(
                    &principal,
                    &agent_id,
                    &endpoint_id,
                    expected_controller_generation,
                    &wake.wake_id,
                    activation_idempotency_key,
                ) {
                    Ok(activation) => activation,
                    Err(error) => return communication_error(error, RecoveryKind::Reconcile),
                };
                bootstrap = match db.bootstrap_agent_conversation(
                    &principal,
                    &agent_id,
                    &endpoint_id,
                    expected_controller_generation,
                    conversation_id.as_deref(),
                    Some(&activation.wake.wake_id),
                ) {
                    Ok(bootstrap) => bootstrap,
                    Err(error) => return communication_error(error, RecoveryKind::Reconcile),
                };
                Some(json!({
                    "wake_id": activation.wake.wake_id,
                    "attempt_id": activation.attempt_id,
                    "consume_token": activation.consume_token,
                    "adapter_kind": "explicit_activation",
                    "replayed": activation.replayed,
                    "state_changed": activation.state_changed,
                }))
            } else {
                None
            };
        let binding = self
            .agent_continuations
            .as_ref()
            .map(|controller| {
                controller.binding_status(&agent_id, &endpoint_id, expected_controller_generation)
            })
            .unwrap_or(crate::agent_wake::AgentHostBindingStatus {
                adapter_registered: false,
                adapter_kind: None,
                production_auto_resume_available: false,
            });
        // Visible capability is the conjunction of durable Endpoint state and
        // a current callable process-local registration.
        bootstrap.endpoint.wake_capable &= binding.adapter_registered
            && bootstrap.endpoint.lifecycle == AgentEndpointLifecycle::Attached;
        let wake_reply = bootstrap
            .wake
            .as_ref()
            .filter(|wake| {
                matches!(
                    wake.state,
                    AgentWakeState::Prepared
                        | AgentWakeState::Delivered
                        | AgentWakeState::DeliveryUnknown
                )
            })
            .map(|wake| {
                json!({
                "wake_id": wake.wake_id,
                "reply_operation_index_min": 0,
                "reply_operation_index_max": 31,
                    "contract": "For each semantically distinct reply in this accepted Wake, call post_conversation_message with this wake_reply_id and a stable per-send reply_operation_index. Exact retry replays one Message; changed reuse fails closed."
                })
            });
        let runtime_wake_capable = bootstrap.endpoint.wake_capable;
        ToolResult::ok(json!({
            "acting_agent": bootstrap.acting_agent,
            "endpoint": bootstrap.endpoint,
            "selected_conversation": bootstrap.selected_conversation,
            "inbox": bootstrap.inbox,
            "wake": bootstrap.wake,
            "host_binding": {
                "adapter_registered": binding.adapter_registered,
                "adapter_kind": binding.adapter_kind,
                "runtime_wake_capable": runtime_wake_capable,
                "production_auto_resume_available": binding.production_auto_resume_available,
                "manual_fallback": !binding.production_auto_resume_available,
            },
            "reply_replay": wake_reply,
            "wake_activation": wake_activation,
            "bootstrap_note": "Durable state remains authoritative. Read the Agent Inbox and relevant Conversation before acting; this bootstrap contains no transcript or Inbox Message body."
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::shared_key_context;
    use std::sync::Arc;

    fn managed_user(user_id: &str) -> AuthContext {
        let mut auth = AuthContext::new(AuthKind::ApiToken);
        auth.user_id = Some(user_id.to_string());
        auth.username = Some(user_id.to_string());
        auth
    }

    fn assert_same_public_failure(foreign: ToolResult, missing: ToolResult, error_kind: &str) {
        assert!(!foreign.success);
        assert!(!missing.success);
        assert_eq!(foreign.error, missing.error);
        assert_eq!(foreign.output, missing.output);
        assert_eq!(foreign.output["error_kind"], error_kind);
        assert_eq!(foreign.output["recovery_kind"], "fix_input");
    }

    #[test]
    fn stale_endpoint_and_wake_fences_require_reconciliation() {
        for error_kind in [
            "endpoint_expired",
            "endpoint_detached",
            "endpoint_not_active",
            "endpoint_generation_stale",
            "wake_endpoint_fence_mismatch",
            "wake_claim_stale",
        ] {
            assert_eq!(
                communication_recovery_kind(error_kind, RecoveryKind::RetrySame),
                RecoveryKind::Reconcile,
                "{error_kind}"
            );
        }

        assert_eq!(
            communication_recovery_kind("wake_consume_token_mismatch", RecoveryKind::RetrySame),
            RecoveryKind::FixInput
        );
        for error_kind in ["goal_project_fence_window_mismatch", "goal_project_fence_unavailable"] {
            assert_eq!(communication_recovery_kind(error_kind, RecoveryKind::RetrySame),
                RecoveryKind::UserAction, "{error_kind}");
        }
    }

    #[test]
    fn durable_principal_ignores_rotating_api_key_identity() {
        let mut first = AuthContext::new(AuthKind::ApiToken);
        first.user_id = Some("user-123".to_string());
        first.api_key_id = Some("token-a".to_string());
        let mut second = first.clone();
        second.api_key_id = Some("token-b".to_string());
        assert_eq!(
            communication_principal(Some(&first)).unwrap(),
            communication_principal(Some(&second)).unwrap()
        );
    }

    #[test]
    fn direct_and_oauth_shared_key_subjects_share_durable_principal() {
        let direct = shared_key_context("same secret");
        let mut oauth = AuthContext::new(AuthKind::OAuth2Token);
        oauth.token_kind = Some("oauth2_shared_key".to_string());
        oauth.shared_key_hash = direct.shared_key_hash.clone();
        assert_eq!(
            communication_principal(Some(&direct)).unwrap(),
            communication_principal(Some(&oauth)).unwrap()
        );
    }

    #[test]
    fn foreign_resources_match_missing_at_tool_result_boundary() {
        let temp = tempfile::tempdir().unwrap();
        let db = Arc::new(crate::db::Database::open(&temp.path().join("tool-privacy.db")).unwrap());
        let runtime = ToolRuntime::new_for_tests().with_communication_database(db);
        let alice = managed_user("alice");
        let bob = managed_user("bob");

        let created_agent = runtime.create_agent_identity(
            Some(&bob),
            CreateAgentIdentityInput {
                handle: "bob-agent".to_string(),
                display_name: "Bob Agent".to_string(),
                description: Some("private profile".to_string()),
                specialty_labels: vec!["privacy".to_string()],
                idempotency_key: "bob-agent-create".to_string(),
            },
        );
        assert!(created_agent.success, "{:?}", created_agent.error);
        let bob_agent_id = created_agent.output["agent"]["agent_id"]
            .as_str()
            .unwrap()
            .to_string();
        let missing_agent = "wc_dagent_mZmZmZmZmZmZmZmZ".to_string();

        let foreign_agent = runtime.update_agent_identity(
            Some(&alice),
            UpdateAgentIdentityInput {
                agent_id: bob_agent_id.clone(),
                expected_profile_revision: 1,
                handle: None,
                display_name: None,
                description: Some("probe".to_string()),
                specialty_labels: None,
            },
        );
        let missing_agent_result = runtime.update_agent_identity(
            Some(&alice),
            UpdateAgentIdentityInput {
                agent_id: missing_agent,
                expected_profile_revision: 1,
                handle: None,
                display_name: None,
                description: Some("probe".to_string()),
                specialty_labels: None,
            },
        );
        assert_same_public_failure(foreign_agent, missing_agent_result, "agent_not_found");

        let created_conversation = runtime.create_conversation(
            Some(&bob),
            CreateConversationInput {
                title: Some("Bob private room".to_string()),
                agent_ids: vec![bob_agent_id],
                idempotency_key: "bob-room-create".to_string(),
            },
        );
        assert!(
            created_conversation.success,
            "{:?}",
            created_conversation.error
        );
        let bob_conversation_id = created_conversation.output["conversation"]["conversation"]
            ["conversation_id"]
            .as_str()
            .unwrap()
            .to_string();
        let missing_conversation = "wc_conv_iIiIiIiIiIiIiIiI".to_string();
        let foreign_conversation = runtime.read_conversation(
            Some(&alice),
            ReadConversationInput {
                conversation_id: bob_conversation_id,
                agent_id: None,
                endpoint_id: None,
                expected_controller_generation: None,
                after_seq: Some(0),
                limit: Some(10),
            },
        );
        let missing_conversation_result = runtime.read_conversation(
            Some(&alice),
            ReadConversationInput {
                conversation_id: missing_conversation,
                agent_id: None,
                endpoint_id: None,
                expected_controller_generation: None,
                after_seq: Some(0),
                limit: Some(10),
            },
        );
        assert_same_public_failure(
            foreign_conversation,
            missing_conversation_result,
            "conversation_not_found",
        );
    }

    #[test]
    fn project_and_runner_credentials_never_become_communication_principals() {
        for kind in [AuthKind::ProjectCredential, AuthKind::AgentToken] {
            let auth = AuthContext::new(kind);
            let error = communication_principal(Some(&auth)).unwrap_err();
            assert_eq!(
                error.output["error_kind"],
                "communication_principal_unavailable"
            );
        }
    }
}
