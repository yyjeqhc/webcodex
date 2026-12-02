use serde_json::json;

use super::helpers::{command_rejected_message, project_relative_runner_cwd, resolve_runner_cwd};
use super::process::{
    add_structured_continuation_facts, execution_admission_failure_result,
    process_tool_failure_result, terminal_structured_job_result,
};
use super::structured_execution::{
    add_timeout_cap_notice, apply_runner_timeout_cap, await_structured_job_result,
    await_structured_request_result, StructuredExecutionBudget, StructuredRequestKind,
};
use super::tool_audit::{assertion_validation_identity, run_script_validation_identity};
use super::{ExecutionPurpose, ToolResult, ToolRuntime};
use crate::auth::AuthContext;
use crate::runner_http::{
    script_preview, JobStartContext, JobStartExecution, JobStartRequest, JobValidationCorrelation,
    ShellJobVisibility,
};
use crate::runner_protocol::{
    validate_script_request, ShellCommandExecutionState, ShellScriptLanguage, ShellScriptPayload,
};

fn decorate(
    output: &mut serde_json::Value,
    purpose: ExecutionPurpose,
    summary: &str,
    language: ShellScriptLanguage,
    cwd: &str,
    executor: &str,
) {
    output["execution_source"] = json!("run_script");
    output["purpose"] = json!(purpose.as_str());
    output["script_summary"] = json!(summary);
    output["language"] = json!(language.as_str());
    output["cwd"] = json!(cwd);
    output["executor"] = json!(executor);
}

impl ToolRuntime {
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn run_script_with_contract_for_resource(
        &self,
        project: String,
        language: ShellScriptLanguage,
        script: String,
        args: Vec<String>,
        stdin: Option<String>,
        timeout_secs: Option<u64>,
        sync_wait_secs: Option<u64>,
        cwd: Option<String>,
        purpose: Option<ExecutionPurpose>,
        ssh_resource: Option<&str>,
        session_id: Option<String>,
        validation_assertion_name: Option<&str>,
        auth: Option<&AuthContext>,
        agent_task_attempt_ref: Option<&str>,
    ) -> ToolResult {
        let scoped = match self.attempt_job_scope(agent_task_attempt_ref, ssh_resource, auth) {
            Ok(scope) => scope,
            Err(result) => return result,
        };
        let budget =
            match StructuredExecutionBudget::resolve_script_with_sync_wait(timeout_secs, sync_wait_secs) {
            Ok(budget) => budget,
            Err(error) => {
                return process_tool_failure_result(
                    command_rejected_message(
                        format!("run_script {error}"),
                        "pass positive timeout_secs/sync_wait_secs values or omit them for defaults; oversized values are clamped to the supported runtime and synchronous-wait ceilings.",
                    ),
                    "invalid_arguments",
                    ShellCommandExecutionState::NotStarted,
                )
            }
        };
        let timeout = budget.effective_timeout_secs;
        let payload = ShellScriptPayload {
            language,
            script,
            args,
        };
        if let Err(error) =
            validate_script_request(&payload, stdin.as_deref(), cwd.as_deref(), timeout)
        {
            return process_tool_failure_result(
                command_rejected_message(
                    error,
                    "correct the typed script fields and retry; use run_shell only when an explicit command-string or SSH shell is required.",
                ),
                "invalid_arguments",
                ShellCommandExecutionState::NotStarted,
            );
        }
        if ssh_resource.is_some() {
            return process_tool_failure_result(
                command_rejected_message(
                    "named Session SSH resources do not support typed script payloads",
                    "use run_shell explicitly for this SSH resource, or run_script against the Runner-host project.",
                ),
                "unsupported_resource",
                ShellCommandExecutionState::NotStarted,
            );
        }
        let summary = script_preview(language.as_str(), payload.script.len(), payload.args.len());
        let declared_purpose = purpose.unwrap_or_default();
        let validation_identity = run_script_validation_identity(
            language.as_str(),
            &payload.script,
            &payload.args,
            stdin.as_deref(),
            cwd.as_deref(),
            Some(declared_purpose.as_str()),
        )
        .map(|mut identity| {
            if let Some(assertion_name) = validation_assertion_name {
                identity.identity = assertion_validation_identity(assertion_name);
            }
            identity
        });
        let proj = match self.resolve_project(&project).await {
            Ok(project) => project,
            Err(error) => {
                return process_tool_failure_result(
                    command_rejected_message(
                        error.to_message(),
                        "verify the project id with list_projects, then retry with a registered project.",
                    ),
                    "agent_offline",
                    ShellCommandExecutionState::NotStarted,
                )
            }
        };
        let client_id = proj.client_id.clone();
        let (budget, timeout_notice) = apply_runner_timeout_cap(
            &self.runner_registry,
            &client_id,
            auth,
            timeout_secs,
            budget,
        )
        .await;
        let timeout = budget.effective_timeout_secs;
        let effective_cwd = match resolve_runner_cwd(&proj, cwd.as_deref()) {
                Ok(cwd) => cwd,
                Err(error) => {
                    return process_tool_failure_result(
                        command_rejected_message(
                            error,
                            "choose '.', an existing project-relative cwd, or an absolute path inside the registered project root.",
                        ),
                        "permission_denied",
                        ShellCommandExecutionState::NotStarted,
                    )
                }
            };
        let resolved_cwd =
            project_relative_runner_cwd(&proj, &effective_cwd).unwrap_or_else(|_| ".".to_string());
        // Generation-2 admission guarantees async typed structured Jobs;
        // sync_wait_secs now controls projection timing, not Runner compatibility.
        let async_handoff_available = true;
        if async_handoff_available && (timeout > budget.sync_wait_secs || scoped.is_some()) {
            let job = self.start_attempt_capable_job(
                    JobStartRequest {
                        client_id: client_id,
                        cwd: Some(effective_cwd),
                        timeout_secs: timeout,
                        execution: JobStartExecution::Script {
                            script: payload,
                            stdin,
                            correlation: JobValidationCorrelation {
                                validation_identity: validation_identity
                                    .as_ref()
                                    .map(|identity| identity.identity.clone()),
                                validation_tool: validation_identity.as_ref().and_then(
                                    |identity| identity.validation_tool.map(str::to_string),
                                ),
                                assertion_name: validation_identity
                                    .as_ref()
                                    .filter(|identity| identity.identity.starts_with("assertion:"))
                                    .and_then(|_| validation_assertion_name.map(str::to_string)),
                            },
                        },
                        context: JobStartContext {
                            project_id: Some(project.clone()),
                            session_id: session_id,
                            project_cwd: Some(resolved_cwd.clone()),
                            purpose: Some(declared_purpose.as_str().to_string()),
                            shell: Some(language.as_str().to_string()),
                            visibility: ShellJobVisibility::HiddenUntilHandoff,
                        },
                        codex: None,
                    },
                    auth,
                    scoped.as_ref(),
                )
                .await;
            let job = match job {
                Ok(job) => job,
                Err(error) => {
                    let mut result = execution_admission_failure_result(
                        error,
                        "confirm the Runner is connected and advertises structured_execution_jobs, then retry only if target state proves no script started.",
                    );
                    decorate(
                        &mut result.output,
                        declared_purpose,
                        &summary,
                        language,
                        &resolved_cwd,
                        "agent",
                    );
                    add_structured_continuation_facts(
                        &mut result,
                        timeout,
                        budget.sync_wait_secs,
                        true,
                    );
                    return result;
                }
            };
            if scoped.is_some() {
                let mut result = super::project_attempt_admission::scoped_job_continuation(
                    job, budget, &summary, declared_purpose);
                add_timeout_cap_notice(&mut result, timeout_notice);
                decorate(&mut result.output, declared_purpose, &summary, language, &resolved_cwd, "agent");
                return result;
            }
            let mut result = match await_structured_job_result(
                self.runner_registry.clone(),
                job.job_id,
                self.structured_execution_sync_wait,
                auth,
                budget,
                &summary,
                declared_purpose,
                terminal_structured_job_result,
            )
            .await
            {
                Ok(result) => result,
                Err(failure) => return failure.into_tool_result(&project, budget),
            };
            add_timeout_cap_notice(&mut result, timeout_notice);
            decorate(
                &mut result.output,
                declared_purpose,
                &summary,
                language,
                &resolved_cwd,
                "agent",
            );
            return result;
        }
        let wait_timeout = timeout;
        let (request_id, receiver) = match self
            .runner_registry
            .enqueue_script_typed(
                client_id,
                Some(effective_cwd),
                payload,
                stdin,
                timeout,
                wait_timeout,
                "tool_runtime".to_string(),
            )
            .await
        {
            Ok(enqueued) => enqueued,
            Err(error) => {
                return execution_admission_failure_result(
                        error,
                        match language {
                            ShellScriptLanguage::Javascript => "confirm the Runner is connected and advertises structured_script_payload plus structured_script_javascript, then retry only if target state proves no script started.",
                            ShellScriptLanguage::Typescript => "confirm the Runner is connected and advertises structured_script_payload plus structured_script_typescript, then retry only if target state proves no script started.",
                            ShellScriptLanguage::Python => "confirm the Runner is connected and advertises structured_script_payload plus structured_script_python, then retry only if target state proves no script started.",
                            _ => "confirm the Runner is connected and advertises structured_script_payload, then retry only if target state proves no script started.",
                        },
                    )
            }
        };
        let mut result = await_structured_request_result(
            &self.runner_registry,
            &request_id,
            receiver,
            wait_timeout,
            StructuredRequestKind::Script,
        )
        .await;
        decorate(
            &mut result.output,
            declared_purpose,
            &summary,
            language,
            &resolved_cwd,
            "agent",
        );
        add_structured_continuation_facts(
            &mut result,
            timeout,
            if async_handoff_available {
                budget.sync_wait_secs
            } else {
                timeout
            },
            async_handoff_available,
        );
        result
    }
}
