//! Canonical Runtime Project admission for explicitly enrolled Agent Tasks.
//! The local lane orders enrollment against this Runtime's concurrent calls.
//! It is not a cross-process or arbitrary external-writer exclusion mechanism.
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, Weak};
use tokio::sync::{OwnedRwLockReadGuard, OwnedRwLockWriteGuard, RwLock};

#[derive(Default)]
pub(crate) struct ProjectAttemptAdmissionLanes {
    projects: Mutex<BTreeMap<String, Weak<RwLock<()>>>>,
}

pub(crate) enum ProjectAttemptAdmissionPermit {
    Ordinary { _guard: OwnedRwLockReadGuard<()> },
    Scoped { _guard: OwnedRwLockWriteGuard<()> },
}

impl ProjectAttemptAdmissionLanes {
    fn lane(&self, project: &str) -> Arc<RwLock<()>> {
        let mut projects = self.projects.lock().unwrap_or_else(|e| e.into_inner());
        projects.retain(|_, lane| lane.strong_count() > 0);
        if let Some(lane) = projects.get(project).and_then(Weak::upgrade) {
            return lane;
        }
        let lane = Arc::new(RwLock::new(()));
        projects.insert(project.to_owned(), Arc::downgrade(&lane));
        lane
    }

    // Never wait while a composite call might already hold a shared lane.
    // Ordinary unprotected calls retain concurrent execution. Enrollment
    // and scoped calls must obtain exclusivity before consulting the Store.
    pub(crate) fn try_acquire(
        &self,
        project: &str,
        scoped: bool,
    ) -> Option<ProjectAttemptAdmissionPermit> {
        let lane = self.lane(project);
        if scoped {
            lane.try_write_owned()
                .ok()
                .map(|guard| ProjectAttemptAdmissionPermit::Scoped { _guard: guard })
        } else {
            lane.try_read_owned()
                .ok()
                .map(|guard| ProjectAttemptAdmissionPermit::Ordinary { _guard: guard })
        }
    }
}

/// Exact consumed Attempt selector is validated by Store reservation at
/// canonical Runner enqueue, not by this parsing/transport check.
pub(crate) struct AttemptJobScope<'a> {
    db: &'a crate::Database,
    principal: webcodex_store::CommunicationPrincipal,
    selector: u64,
}

pub(crate) fn supports_attempt_effect_tool(name: &str) -> bool {
    matches!(
        name,
        "run_shell" | "run_process" | "run_script" | "edit_project_files"
    )
}

impl AttemptJobScope<'_> {
    pub(crate) fn reserve_edit(
        &self,
        project: &str,
        request: webcodex_store::AgentTaskEditRequest<'_>,
    ) -> Result<webcodex_store::AgentTaskOperationPin, String> {
        self.db
            .reserve_agent_task_edit_operation(&self.principal, self.selector, project, request)
            .map_err(|error| format!("{}: {}", error.code(), error.message()))
    }

    pub(crate) fn settle_edit(&self, pin: &webcodex_store::AgentTaskOperationPin) {
        if let Err(error) = self.db.settle_verified_agent_task_operation(pin) {
            tracing::warn!("scoped edit pin remains unresolved: {}", error.code());
        }
    }
}

/// Consume only canonical pre-projection transactional edit outcome facts.
/// A missing or ambiguous receipt is never sufficient to release a writer.
pub(crate) fn edit_effect_is_settled(result: &super::ToolResult) -> bool {
    use super::execution_outcome::{ExecutionOutcomeFacts, ExecutionState};
    match ExecutionOutcomeFacts::from_result(result).execution_state() {
        Some(ExecutionState::NotStarted) => result.output["state_changed"].as_bool() == Some(false),
        Some(ExecutionState::Completed) => {
            if result.success {
                result.output["state_changed"].is_boolean()
            } else {
                result.output["state_changed"].as_bool() == Some(false)
            }
        }
        _ => false,
    }
}

impl super::ToolRuntime {
    pub(crate) fn attempt_job_scope<'a>(
        &'a self,
        selector: Option<&str>,
        ssh_resource: Option<&str>,
        auth: Option<&crate::auth::AuthContext>,
    ) -> Result<Option<AttemptJobScope<'a>>, super::ToolResult> {
        use super::process::process_tool_failure_result;
        use crate::runner_protocol::ShellCommandExecutionState::NotStarted;
        let Some(selector) = selector else {
            return Ok(None);
        };
        let index = super::agent_task::parse_agent_task_attempt_ref(selector).ok_or_else(|| {
            process_tool_failure_result("Invalid Attempt selector", "invalid_arguments", NotStarted)
        })?;
        if ssh_resource.is_some() || auth.is_none() {
            return Err(process_tool_failure_result(
                "Attempt-scoped execution requires authenticated local Runner execution",
                "permission_denied",
                NotStarted,
            ));
        }
        let principal = super::agent_task::task_principal(auth)?;
        let db = self.communication_db.as_deref().ok_or_else(|| {
            process_tool_failure_result("Attempt store unavailable", "runtime_error", NotStarted)
        })?;
        Ok(Some(AttemptJobScope {
            db,
            principal,
            selector: index,
        }))
    }

    /// All supported non-detached Job tools share one admission hook and one
    /// settlement rule. Do not release a pin on cancellation/drop/timeout.
    pub(crate) async fn start_attempt_capable_job(
        &self,
        mut request: crate::runner_http::JobStartRequest,
        auth: Option<&crate::auth::AuthContext>,
        scope: Option<&AttemptJobScope<'_>>,
    ) -> Result<
        crate::runner_protocol::ShellJobInfo,
        webcodex_runner_registry::ExecutionAdmissionError,
    > {
        if scope.is_some() {
            request.context.visibility = crate::runner_http::ShellJobVisibility::Public;
        }
        let mut operation_pin = None;
        let mut reserve =
            |identity: webcodex_runner_registry::JobAdmissionIdentity<'_>| -> Result<(), String> {
                let scope = scope.ok_or("Attempt scope unavailable")?;
                operation_pin = Some(
                    scope
                        .db
                        .reserve_agent_task_job_operation(
                            &scope.principal,
                            scope.selector,
                            identity.project_id,
                            webcodex_store::AgentTaskOperationJob {
                                job_id: identity.job_id,
                                request_id: identity.request_id,
                                client_id: identity.client_id,
                                runner_instance_id: identity.runner_instance_id,
                                kind: identity.kind,
                            },
                        )
                        .map_err(|error| format!("{}: {}", error.code(), error.message()))?,
                );
                Ok(())
            };
        let admission = scope.map(|_| {
            &mut reserve
                as &mut (dyn FnMut(
                    webcodex_runner_registry::JobAdmissionIdentity<'_>,
                ) -> Result<(), String>
                          + Send)
        });
        let result = self
            .runner_registry
            .start_job_with_admission(
                request,
                "tool_runtime".into(),
                crate::runner_http::runner_access_from_auth(auth).as_ref(),
                None,
                admission,
            )
            .await;
        // This non-detached path cannot return Err after enqueue.
        if result.is_err() {
            if let (Some(scope), Some(pin)) = (scope, operation_pin.as_ref()) {
                if let Err(error) = scope.db.settle_verified_agent_task_operation(pin) {
                    tracing::warn!(
                        "rejected scoped Job admission pin remains unresolved: {}",
                        error.code()
                    );
                }
            }
        }
        result
    }
}

/// Scoped Jobs are public before dispatch; never use hidden terminal cleanup.
pub(crate) fn scoped_job_continuation(
    job: crate::runner_protocol::ShellJobInfo,
    budget: super::structured_execution::StructuredExecutionBudget,
    summary: &str,
    purpose: super::ExecutionPurpose,
) -> super::ToolResult {
    use super::structured_execution::*;
    let (state, started) = continued_execution_state(&job.status, job.started_at.is_some());
    continued_structured_job_result(
        StructuredJobObservation {
            job,
            stdout_tail: String::new(),
            stderr_tail: String::new(),
            stdout_lines: 0,
            stderr_lines: 0,
            stdout_truncated: false,
            stderr_truncated: false,
        },
        state,
        started,
        budget,
        summary,
        purpose,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn edit_settlement_requires_canonical_conclusive_effect_facts() {
        use crate::tool_runtime::ToolResult;
        use serde_json::json;
        for output in [
            json!({"execution_state":"outcome_unknown","state_changed":false}),
            json!({"execution_state":"completed"}),
            json!({"execution_state":"not_started","state_changed":true}),
            json!({"state_changed":false}),
        ] {
            assert!(!edit_effect_is_settled(&ToolResult::err_with_output(
                "uncertain",
                output
            )));
        }
        assert!(edit_effect_is_settled(&ToolResult::err_with_output(
            "rolled back",
            json!({
                "execution_state":"completed","state_changed":false
            })
        )));
        assert!(edit_effect_is_settled(&ToolResult::ok(json!({
            "execution_state":"completed","state_changed":true
        }))));
    }

    #[test]
    fn enrollment_and_ordinary_effects_cannot_enter_same_lane_concurrently() {
        let lanes = ProjectAttemptAdmissionLanes::default();
        let first = lanes.try_acquire("project-a", false).unwrap();
        let second = lanes.try_acquire("project-a", false).unwrap();
        assert!(lanes.try_acquire("project-a", true).is_none());
        assert!(lanes.try_acquire("project-b", true).is_some());
        drop((first, second));
        let scoped = lanes.try_acquire("project-a", true).unwrap();
        assert!(lanes.try_acquire("project-a", false).is_none());
        assert!(lanes.try_acquire("project-a", true).is_none());
        drop(scoped);
        assert!(lanes.try_acquire("project-a", false).is_some());
    }
}
