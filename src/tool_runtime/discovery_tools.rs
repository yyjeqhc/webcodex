//! Runtime dispatch adapters for discovery and observability tool calls.

use super::kernel::ToolProtocolCapabilities;
use super::runtime_info::ListRunnersOptions;
use super::tool_inputs::ListToolsOptions;
use super::{ToolCall, ToolResult, ToolRuntime};
use crate::auth::AuthContext;

impl ToolRuntime {
    pub(crate) async fn dispatch_discovery_tool(
        &self,
        call: ToolCall,
        auth: Option<&AuthContext>,
        protocol_capabilities: ToolProtocolCapabilities,
        discovery_tools: Option<&std::collections::BTreeSet<String>>,
        correlation: &mut super::ToolCallCorrelation,
    ) -> ToolResult {
        match call {
            ToolCall::ListTools {
                category,
                features,
                summary_only,
                limit,
            } => ToolResult::ok(self.list_tools_payload(ListToolsOptions {
                category,
                features,
                summary_only,
                limit,
            })),
            ToolCall::ListRunners {
                client_id,
                client_ids,
                include_projects,
                projects_offset,
                summary_only,
                query,
                status,
                limit,
                offset,
            } => {
                self.list_runners_with_options(
                    auth,
                    ListRunnersOptions {
                        client_id,
                        client_ids,
                        include_projects,
                        projects_offset,
                        summary_only,
                        query,
                        status,
                        limit,
                        offset,
                    },
                )
                .await
            }
            ToolCall::RuntimeStatus {
                compact,
                summary_only,
                client_id,
            } => {
                let result = self
                    .runtime_status_with_options(auth, compact, summary_only, client_id.clone())
                    .await;
                // Only successful, account-attributed selections can be connection evidence.
                if result.success
                    && auth.is_some_and(|auth| {
                        auth.personal_user_id().is_some()
                            || auth.managed_oauth_window_identity().is_some()
                    })
                {
                    correlation.status_runner = client_id;
                }
                result
            }
            call @ ToolCall::ReadToolTrace { .. } => {
                self.read_tool_trace_diagnostic(call, auth).await
            }
            ToolCall::ToolManifest {
                query,
                limit,
                tool_name,
                category,
                intent,
                include_recommended_flows,
                include_risk_summary,
            } => {
                self.tool_manifest(
                    discovery_tools,
                    auth,
                    tool_name,
                    category,
                    intent,
                    include_recommended_flows,
                    include_risk_summary,
                    query,
                    limit,
                    protocol_capabilities,
                )
                .await
            }
            _ => unreachable!("non-discovery tool routed to discovery dispatcher"),
        }
    }
}
