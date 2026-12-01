//! Workflow closeout observations, decisions, and bounded finish projection.

use super::projection::{
    append_workspace_warnings, resolved_project_payload, workspace_payload_from_show_changes,
};
use super::*;
use crate::tool_runtime::acceptance_evidence::AcceptanceContext;
use crate::tool_runtime::closeout_evidence::CLOSEOUT_SESSION_EVENT_LIMIT;
use crate::tool_runtime::closeout_facts::{CloseoutFacts, Observation, ValidationStatus};
use crate::tool_runtime::closeout_projection::{
    hygiene_observation, install_closeout_decision, workspace_observation,
};

impl ToolRuntime {
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn finish_coding_task(
        &self,
        project: String,
        session_id: String,
        outputs: Vec<String>,
        summary_only: bool,
        include_diff: Option<bool>,
        include_workspace: Option<bool>,
        include_hygiene: Option<bool>,
        include_handoff: Option<bool>,
        include_validation_summary: Option<bool>,
        auth: Option<&AuthContext>,
    ) -> ToolResult {
        if !super::super::task_outputs::validate_task_output_paths(&outputs) {
            return ToolResult::err_with_output("outputs must contain at most 16 unique non-sensitive project-relative file paths (512 UTF-8 bytes each)", json!({"error_kind":"invalid_task_outputs"}));
        }
        // summary_only never returns raw change provenance, so generating bounded
        // diff bodies cannot make the compact result more decision-complete. Keep
        // full closeout behavior unchanged while allowing the common compact path
        // to reuse exact/current review snapshots without fabricating a canonical
        // show_changes payload from git_diff_hunks output.
        let include_diff = !summary_only && include_diff.unwrap_or(true);
        let include_workspace = include_workspace.unwrap_or(true);
        let include_hygiene = include_hygiene.unwrap_or(true);
        let include_handoff = include_handoff.unwrap_or(true);
        let include_validation_summary = include_validation_summary.unwrap_or(true);

        if let Err(result) = self
            .authorize_session_target(&session_id, "finish_coding_task", Some(&project), auth)
            .await
        {
            return result;
        }
        let resolved = match self.resolve_project_input_for_auth(&project, auth).await {
            Ok(resolved) => resolved,
            Err(err) => return err.into_tool_result(),
        };
        // A caller may omit the display summary, but cannot suppress required
        // validation evidence for an operator-configured Project.
        let include_validation_summary = include_validation_summary
            || self
                .project_quality_policies
                .get(&resolved.resolved_id)
                .is_some();
        let session_summary = match self
            .sessions
            .summary(&session_id, Some(CLOSEOUT_SESSION_EVENT_LIMIT))
        {
            Some(summary) => summary,
            None => {
                return absent_workflow_session_result(&self.sessions, &session_id, auth);
            }
        };
        let session_project = session_summary
            .project
            .clone()
            .unwrap_or_else(|| "<projectless>".to_string());
        if session_summary.project.as_deref() != Some(resolved.resolved_id.as_str()) {
            return session_project_mismatch_result(
                &session_id,
                "finish_coding_task",
                &SessionProjectMismatch {
                    session_project,
                    request_project: resolved.resolved_id.clone(),
                },
            );
        }
        let mut final_warnings = Vec::new();
        let task_outputs = if outputs.is_empty() {
            None
        } else {
            Some(
                self.observe_task_outputs(&resolved.resolved_id, &session_id, outputs, auth)
                    .await,
            )
        };

        let mut review_snapshot_reuse = json!({
            "status": "miss",
            "reason_code": "snapshot_unavailable",
        });
        let reusable_snapshot = if summary_only {
            review_caller_fingerprint(auth).ok().and_then(|caller| {
                self.presentation.latest_workspace_review_snapshot(
                    &caller,
                    &resolved.resolved_id,
                    Some(&session_id),
                )
            })
        } else {
            review_snapshot_reuse["reason_code"] =
                json!("full_output_requires_canonical_show_changes");
            None
        };
        let reusable_snapshot = if let Some(snapshot) = reusable_snapshot {
            if !workspace_snapshot_complete_for_closeout(&snapshot, false) {
                review_snapshot_reuse["reason_code"] = json!("snapshot_projection_incomplete");
                None
            } else {
                match self
                    .workspace_review_source_identity(&resolved.resolved_id)
                    .await
                {
                    Ok(current) if current == snapshot.source => {
                        review_snapshot_reuse = json!({
                            "status": "hit",
                            "reason_code": Value::Null,
                            "snapshot_id": snapshot.snapshot_id,
                        });
                        Some(snapshot)
                    }
                    Ok(_) => {
                        review_snapshot_reuse["reason_code"] = json!("snapshot_stale");
                        None
                    }
                    Err(_) => {
                        review_snapshot_reuse["reason_code"] =
                            json!("snapshot_freshness_unavailable");
                        None
                    }
                }
            }
        } else {
            None
        };

        let changes_result = if let Some(snapshot) = reusable_snapshot.as_ref() {
            ToolResult::ok(closeout_workspace_observation_from_review_snapshot(
                snapshot,
            ))
        } else {
            let show_changes_call = ToolCall::ShowChanges {
                project: resolved.resolved_id.clone(),
                session_id: Some(session_id.clone()),
                include_diff: Some(include_diff),
                max_hunks: None,
                max_hunk_lines: None,
                session_event_limit: Some(50),
            };
            let show_changes_start = self.sessions.record_tool_call_started_with_options(
                Some(&session_id),
                SessionTransport::Api,
                show_changes_call.tool_name(),
                &show_changes_call.session_log_arguments(),
                Some(resolved.resolved_id.clone()),
                crate::tool_runtime::sessions::session_tool_contract(show_changes_call.tool_name()),
            );
            let result = self
                .show_changes(
                    resolved.resolved_id.clone(),
                    Some(session_id.clone()),
                    Some(include_diff),
                    None,
                    None,
                    Some(50),
                )
                .await;
            self.sessions.record_tool_call_finished(
                show_changes_start,
                result.success,
                &result.output,
                result.error.as_deref(),
                None,
            );
            result
        };
        tracing::debug!(
            target: "webcodex::git_review",
            closeout_review_snapshot_reuse = %review_snapshot_reuse["status"],
            closeout_review_snapshot_reason = %review_snapshot_reuse["reason_code"],
            "finish_coding_task Git review snapshot reuse"
        );
        if !changes_result.success {
            final_warnings.push(json!({
                "kind": "show_changes_failed",
                "message": changes_result.error,
            }));
        }
        let workspace = workspace_payload_from_show_changes(&changes_result.output);
        let observed_workspace = workspace_observation(&workspace, true, changes_result.success);
        append_workspace_warnings(&workspace, &mut final_warnings);
        let permissions = permission_summary_from_events(
            &session_summary.events,
            crate::tool_runtime::permissions::DEFAULT_PERMISSION_RECENT_LIMIT,
        );

        let (hygiene, observed_hygiene) = if include_hygiene {
            let hygiene_call = ToolCall::WorkspaceHygieneCheck {
                project: resolved.resolved_id.clone(),
                max_findings: None,
                include_tracked: None,
                session_id: Some(session_id.clone()),
            };
            let hygiene_start = self.sessions.record_tool_call_started_with_options(
                Some(&session_id),
                SessionTransport::Api,
                hygiene_call.tool_name(),
                &hygiene_call.session_log_arguments(),
                Some(resolved.resolved_id.clone()),
                crate::tool_runtime::sessions::session_tool_contract(hygiene_call.tool_name()),
            );
            let result = self
                .workspace_hygiene_check(
                    resolved.resolved_id.clone(),
                    None,
                    None,
                    Some(session_id.clone()),
                )
                .await;
            self.sessions.record_tool_call_finished(
                hygiene_start,
                result.success,
                &result.output,
                result.error.as_deref(),
                None,
            );
            if !result.success {
                final_warnings.push(json!({
                    "kind": "workspace_hygiene_failed",
                    "message": result.error,
                }));
            }
            let observed = hygiene_observation(&result.output, true, result.success);
            (result.output, observed)
        } else {
            (Value::Null, Observation::NotChecked)
        };
        append_hygiene_warnings(&hygiene, &mut final_warnings);

        let mut failed_handoff = Value::Null;
        let handoff_observation = if include_handoff {
            match self
                .session_handoff_observation(
                    session_id.clone(),
                    Some(resolved.resolved_id.clone()),
                    Some(include_workspace),
                    Some(true),
                    Some(include_validation_summary),
                    true,
                    Some(20),
                    auth,
                )
                .await
            {
                Ok(observation) => Some(observation),
                Err(result) => {
                    final_warnings
                        .push(json!({"kind": "session_handoff_failed", "message": result.error}));
                    failed_handoff = result.output;
                    None
                }
            }
        } else {
            None
        };
        // A nested handoff returns its captured evidence rather than making
        // finish materialize the same validation Jobs and re-read the ledger.
        let (handoff, evidence, job_snapshot, external_observations) = if let Some(observation) =
            handoff_observation
        {
            (
                observation.result.output,
                observation.evidence,
                observation.jobs,
                observation.external_observations,
            )
        } else {
            let jobs = self
                .active_jobs_snapshot(Some(&resolved.resolved_id), Some(&session_id), auth, 10)
                .await;
            let evidence = self
                .collect_closeout_session_evidence(
                    &session_summary,
                    include_validation_summary,
                    20,
                    auth,
                )
                .await;
            let external_observations = self
                .handoff_external_observations(&session_id, evidence.summary.project.as_deref());
            (failed_handoff, evidence, jobs, external_observations)
        };
        let jobs = job_snapshot.to_value();
        if let Some(warnings) = jobs.get("warnings").and_then(Value::as_array) {
            final_warnings.extend(warnings.iter().cloned());
        }
        let validation = evidence.validation_value(10);
        let closeout_session_summary = &evidence.summary;
        let work_result_presentation = match self
            .final_changes_presentation_needed(&resolved.resolved_id, &closeout_session_summary)
            .await
        {
            Ok(true) => Some(json!({
                "suggested_call": crate::tool_runtime::SuggestedToolCall::fallback_recovery(
                    "present_work_result",
                    json!({"project": resolved.resolved_id.clone()}),
                ).to_value()
            })),
            Ok(false) => None,
            Err(message) => {
                final_warnings.push(json!({
                    "kind": "work_result_presentation_probe_failed",
                    "message": message,
                }));
                None
            }
        };
        let projection_closeout_session_summary = &evidence.summary;
        let review_evidence = evidence.review.to_value();
        let (work_performed, changed_paths) =
            closeout_work_projection(&projection_closeout_session_summary.events);

        // Continuation feedback reuses the same attempt summary and validation
        // delta projections as start/handoff. It is a read-only projection over
        // the existing closeout summary, validation, and job metadata; it never
        // re-runs validation, mutates the ledger, or replaces the closeout
        // verdict.
        let (discussion, guidance_available) = self.discussion_snapshot(&session_id);
        let continuation_validation = if include_validation_summary {
            validation.clone()
        } else {
            json!({ "available": false, "not_requested": true })
        };
        let continuation_feedback = if closeout_session_summary.events.is_empty() {
            not_applicable_continuation_feedback_value("empty_session")
        } else {
            continuation_feedback_value(ContinuationFeedbackInput {
                session_summary: &projection_closeout_session_summary,
                validation: &continuation_validation,
                jobs: job_snapshot.continuation_snapshot(),
                discussion: &discussion,
                continuation: "continued",
                suggest_exploration_continuity: false,
                workspace_conflicts: observed_workspace
                    .observed()
                    .and_then(|workspace| workspace.conflicts)
                    .is_some_and(|count| count > 0),
                hooks: continuation_projection_hooks(),
                current_validation: evidence
                    .validation
                    .continuation_snapshot(include_validation_summary),
                tool_failures: ContinuationToolFailureSnapshot::new(
                    &evidence.failures.actionable_unexpected_event_ids,
                ),
            })
        };

        // When a nested handoff supplied the first snapshot, this comparison also
        // spans the rest of closeout. With include_handoff=false it still fences
        // the local read against a concurrent accepted external report.
        let external_observations_changed_during_snapshot = external_observations
            != self.handoff_external_observations(
                &session_id,
                projection_closeout_session_summary.project.as_deref(),
            );

        // Capture policy inputs before constructing any full/compact result.
        let mut facts = evidence.facts(
            observed_workspace,
            Some(observed_hygiene),
            job_snapshot.facts(),
        );
        let session_changed_during_snapshot = evidence.revision.is_none()
            || evidence.revision != self.sessions.handoff_revision(&session_id);
        self.apply_project_quality_requirements(
            &mut facts,
            &resolved.resolved_id,
            resolved
                .runner_connected
                .then_some(resolved.root_fingerprint.as_deref())
                .flatten(),
            &evidence.summary,
            session_changed_during_snapshot || external_observations_changed_during_snapshot,
            evidence.revision,
        );
        let acceptance_context = || AcceptanceContext {
            outputs: task_outputs.as_ref(),
            snapshot_changed: session_changed_during_snapshot
                || external_observations_changed_during_snapshot,
            history_partial: !webcodex_workflow_session::current_attempt_event_view(
                &evidence.summary,
            )
            .complete,
            ..Default::default()
        };
        let review_continuation_available = changes_result
            .output
            .pointer("/diff_review_handoff/next_call/tool")
            .and_then(Value::as_str)
            == Some("read_git_diff_hunks");
        let initial_actions = finish_suggested_next_actions(&facts, review_continuation_available);
        let presentation_needed = work_result_presentation.is_some();

        let mut output = json!({
            "project": project,
            "resolved_project": resolved_project_payload(&resolved),
            "session_id": session_id,
            "workspace": workspace,
            "changes": {
                "read_workspace_changes": changes_result.output,
                "review_snapshot_reuse": review_snapshot_reuse,
                "hunks_truncated": changes_result.output
                    .get("hunks_truncated")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            },
            "validation": validation,
            "continuation_feedback": continuation_feedback,
            "permissions": permissions,
            "tool_failures": evidence.failures.to_value(),
            "review_evidence": review_evidence,
            "work_performed": work_performed,
            "changed_paths": changed_paths,
            "hygiene": hygiene,
            "handoff": handoff,
            "jobs": jobs,
            "deterministic": true,
            "llm_summary": false,
            "final_warnings": final_warnings,
        });
        if let Some(presentation) = work_result_presentation {
            output["presentation"] = presentation;
        }
        if let Some(outputs) = task_outputs.as_ref() {
            output["task_outputs"] = json!(outputs);
        }
        output["suggested_next_actions"] = json!(initial_actions);
        output["handoff_brief"] = build_handoff_brief(HandoffBriefInput {
            session_summary: &projection_closeout_session_summary,
            discussion: guidance_available.then_some(&discussion),
            continuation_feedback: output.get("continuation_feedback").unwrap_or(&Value::Null),
            workspace_requested: include_workspace,
            workspace: output.get("workspace"),
            validation_requested: include_validation_summary,
            validation: output.get("validation"),
            jobs: output.get("jobs"),
            external_observations: Some(&external_observations),
            guidance_available,
            existing_suggested_actions: output.get("suggested_next_actions"),
            session_changed_during_snapshot,
            external_observations_changed_during_snapshot,
        });
        if let Some(follow_up) = self.active_goal_context_for_session(auth, &session_id) {
            output["goal_follow_up"] = follow_up;
        }
        let mut decision =
            finish_decision_output(&facts, &output, &initial_actions, acceptance_context());
        if !decision.blocking && presentation_needed {
            if let Err(result) = self
                .seal_work_result_changes_for_closeout(
                    &resolved.resolved_id,
                    &closeout_session_summary,
                    auth,
                )
                .await
            {
                let message = result.error.unwrap_or_else(|| {
                    "Final changes could not be sealed at coding closeout".to_string()
                });
                output["final_warnings"]
                    .as_array_mut()
                    .expect("finish final_warnings must remain an array")
                    .push(json!({
                        "kind": "work_result_seal_failed",
                        "message": message,
                    }));
                decision =
                    finish_decision_output(&facts, &output, &initial_actions, acceptance_context());
            }
        }
        if summary_only {
            return ToolResult::ok(compact_finish_output(decision.output));
        }
        let decision = decision.output;
        for field in [
            "facts",
            "hard_blockers",
            "advisories",
            "task_outcome",
            "acceptance",
            "evidence_history",
            "evidence_integrity",
            "informational_notes",
        ] {
            output[field] = decision.get(field).cloned().unwrap_or(Value::Null);
        }
        output["suggested_next_actions"] = decision["suggested_next_actions"].clone();
        ToolResult::ok(output)
    }

    pub(super) fn discussion_snapshot(
        &self,
        session_id: &str,
    ) -> (sessions::SessionDiscussionSummary, bool) {
        match self.sessions.discussion_summary(session_id, Some(20)) {
            Ok(discussion) => (discussion, true),
            Err(_) => (
                sessions::SessionDiscussionSummary {
                    counts: sessions::SessionDiscussionCounts {
                        total: 0,
                        open: 0,
                        resolved: 0,
                        guidance: 0,
                        progress: 0,
                        risk: 0,
                        todo: 0,
                        question: 0,
                        answer: 0,
                        decision: 0,
                        open_guidance: 0,
                        open_questions: 0,
                        open_risks: 0,
                        open_todos: 0,
                    },
                    open_guidance: Vec::new(),
                    open_questions: Vec::new(),
                    open_risks: Vec::new(),
                    open_todos: Vec::new(),
                    high_priority_open_todos: Vec::new(),
                    recent_answers: Vec::new(),
                    recent_completions: Vec::new(),
                    recent_progress: Vec::new(),
                    recent_decisions: Vec::new(),
                },
                false,
            ),
        }
    }
}
fn closeout_workspace_observation_from_review_snapshot(snapshot: &GitReviewSnapshot) -> Value {
    // This is an internal compact-closeout projection, deliberately not a
    // show_changes result. Full closeout always executes canonical show_changes so
    // its public nested contract never changes shape on a snapshot reuse hit.
    json!({
        "clean": snapshot.summary.get("clean").cloned().unwrap_or(Value::Null),
        "git_available": snapshot.summary.get("git_available").cloned().unwrap_or(Value::Null),
        "non_git_project": snapshot.summary.get("non_git_project").cloned().unwrap_or(Value::Null),
        "counts": snapshot.summary.get("counts").cloned().unwrap_or_else(|| json!({})),
        "warnings": snapshot.summary.get("warnings").cloned().unwrap_or_else(|| json!([])),
        "review_snapshot_id": snapshot.snapshot_id,
        "review_snapshot_reused": true,
    })
}

pub(super) struct FinishDecisionOutput {
    pub(super) output: Value,
    pub(super) blocking: bool,
}

/// Serialize a previously captured policy view. Presentation is not a policy input.
pub(super) fn finish_decision_output(
    facts: &CloseoutFacts,
    presentation: &Value,
    initial_actions: &[String],
    acceptance_context: AcceptanceContext<'_>,
) -> FinishDecisionOutput {
    let hygiene = facts.hygiene_observed();
    let mut decision = json!({
        "workspace_clean": facts.workspace_clean(),
        "workspace_conflicts": facts.workspace_conflicts().unwrap_or(0),
        "hygiene_clean": hygiene.and_then(|h| h.clean).unwrap_or(true),
        "hygiene_secret_like_paths": hygiene.map(|h| h.secret_like_paths).unwrap_or(0),
        "hygiene_truncated": hygiene.is_some_and(|h| h.truncated),
        "jobs": compact_jobs(presentation.get("jobs").unwrap_or(&Value::Null)),
        "tool_failures": compact_tool_failures(presentation.get("tool_failures").unwrap_or(&Value::Null)),
        "validation": compact_validation(presentation.get("validation").unwrap_or(&Value::Null)),
        "work_performed": presentation.get("work_performed").cloned().unwrap_or_else(|| json!([])),
        "changed_paths": presentation.get("changed_paths").cloned().unwrap_or_else(|| json!([])),
        "warnings": presentation.get("final_warnings").cloned().unwrap_or_else(|| json!([])),
        "suggested_next_actions": initial_actions,
    });
    if let Some(presentation) = presentation.get("presentation") {
        decision["presentation"] = presentation.clone();
    }
    if let Some(follow_up) = presentation.get("goal_follow_up") {
        decision["goal_follow_up"] = follow_up.clone();
    }
    let policy = install_closeout_decision(&mut decision, facts, initial_actions);
    // The typed observation is retained from collection, not reconstructed from JSON.
    let task_outputs = acceptance_context.outputs.filter(|outputs| outputs.valid());
    if let Some(outputs) = task_outputs {
        super::super::task_outputs::attach_task_outputs(&mut decision, outputs);
    }
    let outputs_blocking =
        task_outputs.is_some_and(super::super::task_outputs::task_outputs_block_closeout);
    let mut actions = initial_actions.to_vec();
    if outputs_blocking {
        actions.push(super::super::task_outputs::UNVERIFIED_TASK_OUTPUTS_ACTION.to_string());
    }
    for action in &policy.actions {
        if !actions.contains(action) {
            actions.push(action.clone());
        }
    }
    if task_outputs.is_some_and(|outputs| !outputs.items.is_empty())
        && facts.validation.current_evidence_status == Some(ValidationStatus::Unproven)
    {
        // Artifact metadata establishes identity, not task semantics or stable inputs.
        for action in &mut actions {
            if action == super::super::handoff::UNPROVEN_SOURCE_REVIEW_ACTION {
                *action = "Check task assertions and input/output stability; metadata confirms file identity, not content/counts. Report any limits alongside verified results. Rerunning alone does not establish stability.".into();
            }
        }
    }
    decision["suggested_next_actions"] = json!(actions);
    decision["acceptance"] = super::super::acceptance_evidence::acceptance_evidence(
        facts,
        AcceptanceContext {
            outputs: task_outputs,
            ..acceptance_context
        },
    );
    decision
        .as_object_mut()
        .expect("finish decision output is an object")
        .remove("verdict");
    FinishDecisionOutput {
        blocking: policy.blocking() || outputs_blocking,
        output: decision,
    }
}

/// Narrow the owned canonical decision without rebuilding its shared fields.
pub(super) fn compact_finish_output(mut decision: Value) -> Value {
    decision
        .as_object_mut()
        .expect("finish decision is an object")
        .retain(|key, _| {
            matches!(
                key.as_str(),
                "workspace_clean"
                    | "workspace_conflicts"
                    | "hygiene_clean"
                    | "hygiene_secret_like_paths"
                    | "hygiene_truncated"
                    | "jobs"
                    | "validation"
                    | "tool_failures"
                    | "task_outcome"
                    | "acceptance"
                    | "evidence_integrity"
                    | "warnings"
                    | "suggested_next_actions"
                    | "presentation"
                    | "goal_follow_up"
                    | "task_outputs"
            )
        });
    decision["validation"] = compact_finish_validation(&decision["validation"]);
    decision["summary_only"] = json!(true);
    decision
}

fn compact_finish_validation(validation: &Value) -> Value {
    let current = validation.get("current_evidence").unwrap_or(&Value::Null);
    json!({
        "status": validation.get("status").cloned().unwrap_or_else(|| json!("not_run")),
        "reason": validation.get("reason").cloned().unwrap_or(Value::Null),
        "latest_status": validation.get("latest_status").cloned().unwrap_or_else(|| json!("unknown")),
        "successes": validation.get("successes").and_then(Value::as_u64).unwrap_or(0),
        "failures": validation.get("failures").and_then(Value::as_u64).unwrap_or(0),
        "resolved_failure_count": validation.pointer("/resolved_failures/count").and_then(Value::as_u64).unwrap_or(0),
        "unresolved_failure_count": validation.pointer("/unresolved_failures/count").and_then(Value::as_u64).unwrap_or(0),
        "evidence_gap_count": validation.pointer("/evidence_gaps/count").and_then(Value::as_u64).unwrap_or(0),
        "current_status": current.get("status").cloned().unwrap_or_else(|| json!("unknown")),
        "current_reason": current.get("reason").cloned().unwrap_or(Value::Null),
        "current_validation_events": current.get("events_total").and_then(Value::as_u64).unwrap_or(0),
        "current_successes": current.get("successes").and_then(Value::as_u64).unwrap_or(0),
        "current_failures": current.get("failures").and_then(Value::as_u64).unwrap_or(0),
        "current_resolved_failure_count": current.get("resolved_failure_count").and_then(Value::as_u64).unwrap_or(0),
        "current_unresolved_failure_count": current.get("unresolved_failure_count").and_then(Value::as_u64).unwrap_or(0),
        "current_evidence_gap_event_count": current.get("evidence_gap_event_count").and_then(Value::as_u64).unwrap_or(0),
        "stale_failure_count": current.get("stale_failure_count").and_then(Value::as_u64).unwrap_or(0),
        "cargo_test_zero_tests_run": validation_has_cargo_test_zero_tests(validation),
    })
}

pub(super) fn finish_suggested_next_actions(
    facts: &CloseoutFacts,
    review_continuation_available: bool,
) -> Vec<String> {
    let mut actions = Vec::new();
    if facts.failures.actionable_unexpected_count > 0 {
        actions.push("review unexpected failed tool calls before proceeding".into());
    }
    if facts.failures.expectation_mismatch_count > 0 {
        actions.push("review result expectation mismatches before proceeding".into());
    }
    if facts.failures.unexpected_success_count > 0 {
        actions.push("review failure expectations that unexpectedly succeeded".into());
    }
    if facts.workspace_clean() == Some(false) {
        actions.push(
            if review_continuation_available {
                "continue the review with review_changes when its continuation is available"
            } else {
                "review workspace changes with review_changes"
            }
            .into(),
        );
    }
    if facts.jobs.blocking_active_count > 0 {
        actions.push("preserve the blocking Job identities; finish independent work, then wait_for_job_readiness and observe_jobs on those same Jobs; cancel only when intended".into());
    }
    if facts.validation.cargo_test_zero_tests {
        actions.push("cargo_test ran zero tests; verify the test filter or command".into());
    }
    actions
}

fn append_hygiene_warnings(hygiene: &Value, warnings: &mut Vec<Value>) {
    let finding_count = hygiene
        .get("counts")
        .and_then(|counts| counts.get("findings"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if finding_count > 0 {
        warnings.push(json!({
            "kind": "workspace_hygiene_findings",
            "findings": finding_count,
            "message": "workspace hygiene findings should be reviewed",
        }));
    }
}
