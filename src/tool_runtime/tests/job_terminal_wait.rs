//! E3 generic Job terminal attention contract and registration-race coverage.

use super::super::*;
use super::support::*;
use crate::job_terminal_attention::{principal_for_auth, JobTerminalContinuationController};
use crate::runner_protocol::{RunnerCapabilities, RunnerJobUpdateRequest, RunnerRequest};
use serde_json::json;
use std::sync::Arc;
use tempfile::TempDir;
use webcodex_store::{JobTerminalDeliveryState, JobTerminalWaitState};

async fn attention_runtime() -> (TempDir, ToolRuntime, Arc<crate::Database>) {
    let temp = tempfile::tempdir().unwrap();
    let db =
        Arc::new(crate::Database::open(&temp.path().join("job-terminal-attention.db")).unwrap());
    let controller = JobTerminalContinuationController::new(db.clone());
    let registry = Arc::new(
        crate::job_receipts::production_registry_with_terminal_attention(
            db.clone(),
            controller.clone(),
        )
        .await,
    );
    let runtime = ToolRuntime::new(registry, Arc::new(RuntimeInfo::default()))
        .with_job_terminal_attention(db.clone(), controller);
    (temp, runtime, db)
}

async fn attention_runtime_with_controller() -> (
    TempDir,
    ToolRuntime,
    Arc<crate::Database>,
    JobTerminalContinuationController,
) {
    let temp = tempfile::tempdir().unwrap();
    let db = Arc::new(
        crate::Database::open(&temp.path().join("job-terminal-attention-controller.db")).unwrap(),
    );
    let controller = JobTerminalContinuationController::new(db.clone());
    let registry = Arc::new(
        crate::job_receipts::production_registry_with_terminal_attention(
            db.clone(),
            controller.clone(),
        )
        .await,
    );
    let runtime = ToolRuntime::new(registry, Arc::new(RuntimeInfo::default()))
        .with_job_terminal_attention(db.clone(), controller.clone());
    (temp, runtime, db, controller)
}

fn app_binding(byte: u8) -> String {
    format!(
        "wc_host_binding_{}",
        webcodex_core::compact::encode([byte; 16])
    )
}

async fn start_owned_job(
    runtime: &ToolRuntime,
    client_id: &str,
    project_id: &str,
    auth: &crate::auth::AuthContext,
) -> (String, RunnerRequest) {
    let caps = RunnerCapabilities {
        async_jobs: true,
        async_shell_jobs: true,
        ..Default::default()
    };
    let instance = format!("inst-{client_id}");
    let mut registration = crate::test_support::runner_registration(client_id, &instance, caps);
    registration.owner = auth.username.clone();
    runtime
        .runner_registry
        .register_with_auth(
            registration,
            Some(&crate::test_support::runner_access(auth)),
        )
        .await
        .unwrap();
    crate::test_support::apply_project_inventory_snapshot(
        &runtime.runner_registry,
        client_id,
        &instance,
        vec![registered_project(
            project_id,
            &format!("/tmp/{project_id}"),
        )],
    )
    .await;
    let started = runtime
        .dispatch_with_auth(
            ToolCall::RunJob {
                project: format!("agent:{client_id}:{project_id}"),
                command: format!("echo {client_id}"),
                session_id: None,
                timeout_secs: Some(60),
                cwd: None,
                purpose: None,
                shell: None,
            },
            Some(auth),
        )
        .await;
    assert!(started.success, "{:?}", started.error);
    let job_id = started.output["job_id"].as_str().unwrap().to_string();
    let request = wait_for_runner_request_for_client(runtime, client_id).await;
    assert_eq!(request.job_id.as_deref(), Some(job_id.as_str()));
    (job_id, request)
}

async fn complete_job(
    runtime: &ToolRuntime,
    client_id: &str,
    request: &RunnerRequest,
    update_seq: Option<u64>,
) {
    runtime
        .runner_registry
        .update_job(RunnerJobUpdateRequest {
            update_seq,
            request_id: Some(request.request_id.clone()),
            stdout_chunk: Some("done\n".to_string()),
            exit_code: Some(0),
            duration_ms: Some(25),
            ..runner_job_update(
                client_id.to_string(),
                format!("inst-{client_id}"),
                request.job_id.clone().expect("Job request id"),
                "completed".to_string(),
                true,
            )
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn active_job_arms_then_terminalizes_durably_without_observe_jobs_polling() {
    let (_temp, runtime, db) = attention_runtime().await;
    let hash = "a".repeat(64);
    let auth = shared_key_auth_context(&hash);
    let (job_id, request) = start_owned_job(&runtime, "e3-active", "project-a", &auth).await;

    let armed = runtime
        .dispatch_with_auth(
            ToolCall::WaitForJobTerminal {
                job_id: job_id.clone(),
                idempotency_key: "e3-active-arm".to_string(),
            },
            Some(&auth),
        )
        .await;
    assert!(armed.success, "{:?}", armed.error);
    assert_eq!(armed.output["job_id"], job_id);
    assert_eq!(armed.output["state"], "waiting");
    assert_eq!(armed.output["delivery_state"], "not_ready");
    assert_eq!(armed.output["automatic_resume_available"], false);
    assert_eq!(armed.output["fallback_tool"], "observe_jobs");
    for forbidden in ["stdout", "stderr", "command", "cwd", "environment"] {
        assert!(armed.output.get(forbidden).is_none(), "leaked {forbidden}");
    }

    // Canonical Runner terminal truth is sufficient: the test intentionally does
    // not call observe_jobs between the Job handoff and the durable terminal fact.
    complete_job(&runtime, "e3-active", &request, Some(1)).await;

    let principal = principal_for_auth(Some(&auth));
    let wait_id = armed.output["wait_id"].as_str().unwrap();
    let stored = db
        .read_job_terminal_wait(&principal, wait_id, chrono::Utc::now().timestamp())
        .unwrap();
    assert_eq!(stored.state, JobTerminalWaitState::Triggered);
    assert_eq!(stored.delivery_state, JobTerminalDeliveryState::Pending);
    assert_eq!(stored.terminal_status.as_deref(), Some("completed"));
    assert_eq!(stored.terminal_outcome.as_deref(), Some("succeeded"));
}

#[tokio::test]
async fn already_terminal_registration_is_immediate_and_keyed_replay_is_stable() {
    let (_temp, runtime, _db) = attention_runtime().await;
    let auth = shared_key_auth_context(&"b".repeat(64));
    let (job_id, request) = start_owned_job(&runtime, "e3-terminal", "project-b", &auth).await;
    complete_job(&runtime, "e3-terminal", &request, Some(1)).await;

    let first = runtime
        .dispatch_with_auth(
            ToolCall::WaitForJobTerminal {
                job_id: job_id.clone(),
                idempotency_key: "e3-after-terminal".to_string(),
            },
            Some(&auth),
        )
        .await;
    assert!(first.success, "{:?}", first.error);
    assert_eq!(first.output["state"], "triggered");
    assert_eq!(first.output["delivery_state"], "pending");
    assert_eq!(first.output["terminal_status"], "completed");
    assert_eq!(first.output["replayed"], false);

    let replay = runtime
        .dispatch_with_auth(
            ToolCall::WaitForJobTerminal {
                job_id,
                idempotency_key: "e3-after-terminal".to_string(),
            },
            Some(&auth),
        )
        .await;
    assert!(replay.success, "{:?}", replay.error);
    assert_eq!(replay.output["wait_id"], first.output["wait_id"]);
    assert_eq!(replay.output["replayed"], true);
    assert_eq!(replay.output["automatic_resume_available"], false);
}

#[tokio::test]
async fn unauthorized_registration_is_existence_hiding_and_session_window_are_not_authority() {
    let (_temp, runtime, _db) = attention_runtime().await;
    let auth_a = shared_key_auth_context(&"c".repeat(64));
    let auth_b = shared_key_auth_context(&"d".repeat(64));
    let (job_id, _request) = start_owned_job(&runtime, "e3-owner", "project-c", &auth_a).await;

    let denied = runtime
        .dispatch_with_auth(
            ToolCall::WaitForJobTerminal {
                job_id: job_id.clone(),
                idempotency_key: "foreign-arm".to_string(),
            },
            Some(&auth_b),
        )
        .await;
    let missing = runtime
        .dispatch_with_auth(
            ToolCall::WaitForJobTerminal {
                job_id: "missing-e3-job".to_string(),
                idempotency_key: "missing-arm".to_string(),
            },
            Some(&auth_b),
        )
        .await;
    assert!(!denied.success);
    assert!(!missing.success);
    assert_eq!(denied.output["error_kind"], "unknown_job");
    assert_eq!(missing.output["error_kind"], "unknown_job");

    // Session/window/observation fields do not exist in the E3 registration
    // contract and therefore cannot become visibility or execution authority.
    let spec = crate::tool_runtime::registered_tool_specs()
        .into_iter()
        .find(|spec| spec.name == "wait_for_job_terminal")
        .unwrap();
    assert_eq!(spec.input_schema["additionalProperties"], false);
    for field in ["job_id", "idempotency_key"] {
        assert_eq!(spec.input_schema["properties"][field]["minLength"], 1);
        assert_eq!(spec.input_schema["properties"][field]["maxLength"], 128);
    }
    for absent in ["session_id", "client_window", "after_observation_token"] {
        assert!(spec.input_schema["properties"].get(absent).is_none());
    }
    let old_token_error = ToolCall::from_tool_name(
        "wait_for_job_terminal",
        json!({
            "job_id": job_id.clone(),
            "idempotency_key": "old-token-must-not-participate",
            "after_observation_token": "obsolete-process-local-cursor"
        }),
    )
    .expect_err("obsolete observation cursors must fail closed instead of being ignored");
    assert!(
        old_token_error.contains("[field]: unknown field"),
        "{old_token_error}"
    );
    assert!(
        old_token_error.contains("accepted top-level fields include"),
        "{old_token_error}"
    );
    assert!(
        !old_token_error.contains("after_observation_token"),
        "{old_token_error}"
    );
    assert!(
        !old_token_error.contains("obsolete-process-local-cursor"),
        "{old_token_error}"
    );
}

#[tokio::test]
async fn keyed_replay_reports_current_exact_carrier_capability_only_for_its_wait() {
    let (_temp, runtime, _db, controller) = attention_runtime_with_controller().await;
    let runtime = runtime.with_model_workflow_policy(
        crate::model_workflow::ModelWorkflowPolicy::from_values(None, Some("unattended")).unwrap(),
    );
    let auth = shared_key_auth_context(&"7".repeat(64));
    let (job_id, _request) =
        start_owned_job(&runtime, "e3-carrier", "project-carrier", &auth).await;
    let armed = runtime
        .dispatch_with_auth(
            ToolCall::WaitForJobTerminal {
                job_id: job_id.clone(),
                idempotency_key: "exact-carrier-replay".to_string(),
            },
            Some(&auth),
        )
        .await;
    assert!(armed.success, "{:?}", armed.error);
    assert_eq!(armed.output["automatic_resume_available"], false);
    let wait_id = armed.output["wait_id"].as_str().unwrap().to_string();
    let principal = principal_for_auth(Some(&auth));
    let binding_id = app_binding(21);
    controller
        .bind_mcp_app(
            &principal,
            &wait_id,
            binding_id.clone(),
            Some("window-replay"),
            chrono::Utc::now().timestamp(),
        )
        .unwrap();

    let replay = runtime
        .dispatch_with_auth(
            ToolCall::WaitForJobTerminal {
                job_id: job_id.clone(),
                idempotency_key: "exact-carrier-replay".to_string(),
            },
            Some(&auth),
        )
        .await;
    assert!(replay.success, "{:?}", replay.error);
    assert_eq!(replay.output["wait_id"], wait_id);
    assert_eq!(replay.output["replayed"], true);
    assert_eq!(replay.output["automatic_resume_available"], true);

    let (other_job_id, _other_request) =
        start_owned_job(&runtime, "e3-carrier-other", "project-carrier-other", &auth).await;
    let other = runtime
        .dispatch_with_auth(
            ToolCall::WaitForJobTerminal {
                job_id: other_job_id,
                idempotency_key: "unrelated-carrier-wait".to_string(),
            },
            Some(&auth),
        )
        .await;
    assert!(other.success, "{:?}", other.error);
    assert_eq!(other.output["automatic_resume_available"], false);

    controller
        .unbind_mcp_app(
            &principal,
            &wait_id,
            &binding_id,
            Some("window-replay"),
            chrono::Utc::now().timestamp(),
        )
        .unwrap();
    let after_unbind = runtime
        .dispatch_with_auth(
            ToolCall::WaitForJobTerminal {
                job_id,
                idempotency_key: "exact-carrier-replay".to_string(),
            },
            Some(&auth),
        )
        .await;
    assert!(after_unbind.success, "{:?}", after_unbind.error);
    assert_eq!(after_unbind.output["automatic_resume_available"], false);
}

#[tokio::test]
async fn presentation_reauthorizes_exact_wait_and_exposes_no_ambient_authority_selectors() {
    let (_temp, runtime, _db) = attention_runtime().await;
    let owner = shared_key_auth_context(&"8".repeat(64));
    let foreign = shared_key_auth_context(&"9".repeat(64));
    let (job_id, _request) =
        start_owned_job(&runtime, "e3-present", "project-present", &owner).await;
    let armed = runtime
        .dispatch_with_auth(
            ToolCall::WaitForJobTerminal {
                job_id: job_id.clone(),
                idempotency_key: "presentation-wait".to_string(),
            },
            Some(&owner),
        )
        .await;
    let wait_id = armed.output["wait_id"].as_str().unwrap().to_string();

    let presented = runtime
        .present_job_terminal_continuation(Some(&owner), wait_id.clone())
        .await;
    assert!(presented.success, "{:?}", presented.error);
    assert_eq!(
        presented.output["job_terminal_continuation"]["wait_id"],
        wait_id
    );
    assert_eq!(
        presented.output["job_terminal_continuation"]["job_id"],
        job_id
    );
    assert_eq!(
        presented.output["job_terminal_continuation"]["automatic_resume_available"],
        false
    );

    let denied = runtime
        .present_job_terminal_continuation(Some(&foreign), wait_id.clone())
        .await;
    assert!(!denied.success);
    assert_eq!(denied.output["error_kind"], "job_terminal_wait_not_found");

    assert!(crate::tool_runtime::registered_tool_specs()
        .iter()
        .any(|spec| spec.name == "present_job_terminal_continuation"));
    let schema =
        webcodex_tool_contracts::input_schema_for_tool("present_job_terminal_continuation");
    assert_eq!(schema["required"], json!(["wait_id"]));
    for forbidden in [
        "job_id",
        "session_id",
        "client_window",
        "peer_id",
        "principal_digest",
        "project",
    ] {
        assert!(schema["properties"].get(forbidden).is_none());
    }
}

#[tokio::test]
async fn app_binding_uses_hashed_host_sideband_only_and_never_returns_raw_identity_or_fence() {
    let (_temp, runtime, db, _controller) = attention_runtime_with_controller().await;
    let runtime = runtime.with_model_workflow_policy(
        crate::model_workflow::ModelWorkflowPolicy::from_values(None, Some("unattended")).unwrap(),
    );
    let auth = shared_key_auth_context(&"6".repeat(64));
    let (job_id, _request) =
        start_owned_job(&runtime, "e3-sideband", "project-sideband", &auth).await;
    let armed = runtime
        .dispatch_with_auth(
            ToolCall::WaitForJobTerminal {
                job_id,
                idempotency_key: "host-sideband-wait".to_string(),
            },
            Some(&auth),
        )
        .await;
    assert!(armed.success, "{:?}", armed.error);
    let wait_id = armed.output["wait_id"].as_str().unwrap().to_string();
    let raw_host_session = "PRIVATE_CHATGPT_HOST_SESSION_12345";
    let params = json!({
        "name": "bind_job_terminal_continuation",
        "arguments": {},
        "_meta": {"openai/session": raw_host_session}
    });
    let window = crate::client_window::stateless_mcp_window(&params);
    let canonical = window.identity.as_ref().expect("valid Host sideband");
    assert_ne!(canonical.key(), raw_host_session);
    assert!(!canonical.key().contains(raw_host_session));

    let binding_id = app_binding(22);
    let bound = runtime
        .job_terminal_continuation_bind_for_window(
            Some(&auth),
            Some(canonical),
            wait_id.clone(),
            binding_id.clone(),
        )
        .await;
    assert!(bound.success, "{:?}", bound.error);
    let serialized = serde_json::to_string(&bound).unwrap();
    assert!(!serialized.contains(raw_host_session));
    assert!(!serialized.contains(&binding_id));
    assert_eq!(bound.output["host_binding"]["bound"], true);
    assert_eq!(
        bound.output["job_terminal_continuation"]["automatic_resume_available"],
        true
    );

    let durable = db
        .read_job_terminal_wait(
            &principal_for_auth(Some(&auth)),
            &wait_id,
            chrono::Utc::now().timestamp(),
        )
        .unwrap();
    let durable_json = serde_json::to_string(&durable).unwrap();
    assert!(!durable_json.contains(raw_host_session));
    assert!(!durable_json.contains(&binding_id));

    let missing = runtime
        .job_terminal_continuation_bind_for_window(Some(&auth), None, wait_id, app_binding(23))
        .await;
    assert!(!missing.success);
    assert_eq!(
        missing.output["error_kind"],
        "job_terminal_client_window_unavailable"
    );
}

#[tokio::test]
async fn retained_terminal_receipt_reconciles_waiting_registration_after_store_reopen() {
    let (temp, runtime, db) = attention_runtime().await;
    let db_path = temp.path().join("job-terminal-attention.db");
    let auth = shared_key_auth_context(&"f".repeat(64));
    let (job_id, request) = start_owned_job(&runtime, "e3-restart", "project-restart", &auth).await;
    complete_job(&runtime, "e3-restart", &request, Some(1)).await;

    let access = crate::runner_http::runner_access_from_auth(Some(&auth));
    let snapshot = runtime
        .runner_registry
        .job_terminal_registration_snapshot_for_auth(access.as_ref(), &job_id)
        .await
        .unwrap();
    let source = crate::job_terminal_attention::source_from_snapshot(&snapshot);
    let principal = principal_for_auth(Some(&auth));
    let now = chrono::Utc::now().timestamp();
    let waiting = db
        .create_job_terminal_wait(
            &principal,
            webcodex_store::NewJobTerminalWait {
                source,
                idempotency_key: "e3-restart-wait".to_string(),
                expires_at: snapshot.wait_expires_at,
                already_terminal: None,
            },
            now,
        )
        .unwrap();
    assert_eq!(waiting.wait.state, JobTerminalWaitState::Waiting);
    let wait_id = waiting.wait.wait_id.clone();

    drop(runtime);
    drop(db);
    let reopened = Arc::new(crate::Database::open(&db_path).unwrap());
    reopened
        .recover_job_terminal_deliveries_after_restart(chrono::Utc::now().timestamp())
        .unwrap();
    let controller = JobTerminalContinuationController::new(reopened.clone());
    let _registry = crate::job_receipts::production_registry_with_terminal_attention(
        reopened.clone(),
        controller,
    )
    .await;

    let restored = reopened
        .read_job_terminal_wait(&principal, &wait_id, chrono::Utc::now().timestamp())
        .unwrap();
    assert_eq!(restored.state, JobTerminalWaitState::Triggered);
    assert_eq!(restored.delivery_state, JobTerminalDeliveryState::Pending);
    assert_eq!(restored.terminal_status.as_deref(), Some("completed"));
    assert_eq!(restored.terminal_outcome.as_deref(), Some("succeeded"));
}
#[tokio::test]
async fn registration_concurrent_with_terminalization_has_exactly_one_triggered_result() {
    let (_temp, runtime, db) = attention_runtime().await;
    let hook = super::super::job_terminal_wait::JobTerminalRegistrationTestHook::new();
    let first_snapshot = hook.first_snapshot.clone();
    let resume = hook.resume_after_terminal.clone();
    let runtime = Arc::new(runtime.with_job_terminal_registration_test_hook(hook));
    let auth = shared_key_auth_context(&"e".repeat(64));
    let (job_id, request) = start_owned_job(&runtime, "e3-race", "project-race", &auth).await;

    let runtime_for_arm = runtime.clone();
    let auth_for_arm = auth.clone();
    let job_for_arm = job_id.clone();
    let arm = tokio::spawn(async move {
        runtime_for_arm
            .dispatch_with_auth(
                ToolCall::WaitForJobTerminal {
                    job_id: job_for_arm,
                    idempotency_key: "e3-race-arm".to_string(),
                },
                Some(&auth_for_arm),
            )
            .await
    });

    first_snapshot.wait().await;
    complete_job(&runtime, "e3-race", &request, Some(1)).await;
    resume.wait().await;

    let armed = arm.await.unwrap();
    assert!(armed.success, "{:?}", armed.error);
    assert_eq!(armed.output["state"], "triggered");
    assert_eq!(armed.output["delivery_state"], "pending");

    let principal = principal_for_auth(Some(&auth));
    let wait_id = armed.output["wait_id"].as_str().unwrap();
    let stored = db
        .read_job_terminal_wait(&principal, wait_id, chrono::Utc::now().timestamp())
        .unwrap();
    assert_eq!(stored.state, JobTerminalWaitState::Triggered);
    assert_eq!(stored.delivery_state, JobTerminalDeliveryState::Pending);
}

#[tokio::test]
async fn readiness_cancellation_and_server_restart_need_no_persistent_wait_recovery() {
    use webcodex_tool_contracts::tool_call::JobReadinessMode::Any;
    let (temp, runtime, db) = attention_runtime().await;
    let auth = shared_key_auth_context(&"a".repeat(64));
    let (id, request) = start_owned_job(&runtime, "readiness-restart", "project-r", &auth).await;
    {
        let wait = runtime.wait_for_job_readiness(vec![id.clone()], Any, 45, Some(&auth));
        tokio::pin!(wait);
        assert!(futures_util::poll!(&mut wait).is_pending());
    }
    complete_job(&runtime, "readiness-restart", &request, Some(1)).await;
    let path = temp.path().join("job-terminal-attention.db");
    let conn = rusqlite::Connection::open(&path).unwrap();
    let rows: i64 = conn
        .query_row("SELECT COUNT(*) FROM wc_job_terminal_waits", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(rows, 0);
    drop(conn);
    drop(runtime);
    drop(db);
    // Reopen actual retained Job receipts with a fresh registry, not wait recovery.
    let db = Arc::new(crate::Database::open(&path).unwrap());
    let controller = JobTerminalContinuationController::new(db.clone());
    let registry = Arc::new(
        crate::job_receipts::production_registry_with_terminal_attention(db, controller).await,
    );
    let restarted = ToolRuntime::new(registry, Arc::new(RuntimeInfo::default()));
    let result = restarted
        .wait_for_job_readiness(vec![id], Any, 1, Some(&auth))
        .await;
    assert!(result.success, "{:?}", result.error);
    assert_eq!(result.output["wait_state"], "ready");
    assert_eq!(result.output["waited_ms"], 0);
}

#[tokio::test]
async fn readiness_activity_project_comes_only_from_exact_authorized_job_provenance() {
    let (_temp, runtime, _db) = attention_runtime().await;
    let owner = shared_key_auth_context(&"c".repeat(64));
    let other = shared_key_auth_context(&"d".repeat(64));
    let (first, first_request) = start_owned_job(&runtime, "ready-project-a", "one", &owner).await;

    assert_eq!(
        runtime
            .common_job_activity_project_for_auth(std::slice::from_ref(&first), Some(&owner))
            .await
            .as_deref(),
        Some("agent:ready-project-a:one")
    );
    complete_job(&runtime, "ready-project-a", &first_request, Some(1)).await;
    let mut correlation = super::super::window_activity::ToolCallCorrelation::default();
    let dispatched = runtime
        .dispatch_job_tool(
            ToolCall::WaitForJobReadiness {
                job_ids: vec![first.clone()],
                mode: webcodex_tool_contracts::tool_call::JobReadinessMode::Any,
                wait_secs: 1,
            },
            Some(&owner),
            None,
            &mut correlation,
        )
        .await;
    assert!(dispatched.success, "{:?}", dispatched.error);
    assert_eq!(dispatched.output["wait_state"], "ready");
    assert_eq!(
        correlation.resolved_project.as_deref(),
        Some("agent:ready-project-a:one")
    );
    assert!(runtime
        .common_job_activity_project_for_auth(std::slice::from_ref(&first), Some(&other))
        .await
        .is_none());

    let (second, _) = start_owned_job(&runtime, "ready-project-b", "two", &owner).await;
    assert!(
        runtime
            .common_job_activity_project_for_auth(&[first.clone(), second], Some(&owner))
            .await
            .is_none(),
        "mixed-Project wait sets must remain unanchored"
    );
    assert!(
        runtime
            .common_job_activity_project_for_auth(
                &[first, "wc_job_missing".to_string()],
                Some(&owner)
            )
            .await
            .is_none(),
        "unknown Job identity must never produce a Project anchor"
    );
}

#[tokio::test]
async fn readiness_mixed_visibility_hides_the_whole_set_even_if_visible_job_is_terminal() {
    use webcodex_tool_contracts::tool_call::JobReadinessMode::{All, Any};
    let (_temp, runtime, _db) = attention_runtime().await;
    let owner = shared_key_auth_context(&"a".repeat(64));
    let other = shared_key_auth_context(&"b".repeat(64));
    let (visible, request) = start_owned_job(&runtime, "ready-visible", "one", &owner).await;
    let (hidden, _) = start_owned_job(&runtime, "ready-hidden", "two", &other).await;
    complete_job(&runtime, "ready-visible", &request, Some(1)).await;
    for mode in [Any, All] {
        for invalid in [&hidden, "wc_job_missing", "invalid/job/id"] {
            let result = runtime
                .wait_for_job_readiness(
                    vec![visible.clone(), invalid.to_string()],
                    mode,
                    45,
                    Some(&owner),
                )
                .await;
            assert!(!result.success);
            assert!(result.output.is_null());
            assert_eq!(
                result.error.as_deref(),
                Some("Job readiness set is unavailable or identity-invalid")
            );
        }
    }
}

#[tokio::test]
async fn mcp_events_live_job_reopens_and_delivers_without_redispatch() {
    use crate::mcp::events::tests::{deliver, oauth_account, subscribe};
    let (tmp, rt, db) = attention_runtime().await;
    db.enable_events();
    let a = oauth_account(&db);
    let (job, request) = start_owned_job(&rt, "events", "demo", &a).await;
    subscribe(&rt, &a, &job, "agent:events:demo").await;
    assert!(db
        .claim_event(chrono::Utc::now().timestamp_micros())
        .unwrap()
        .is_none());
    complete_job(&rt, "events", &request, Some(1)).await;
    complete_job(&rt, "events", &request, Some(1)).await;
    drop(rt);
    drop(db);
    let db =
        Arc::new(crate::Database::open(&tmp.path().join("job-terminal-attention.db")).unwrap());
    db.enable_events();
    let controller = JobTerminalContinuationController::new(db.clone());
    let registry = crate::job_receipts::production_registry_with_terminal_attention(
        db.clone(),
        controller.clone(),
    )
    .await;
    let rt = ToolRuntime::new(Arc::new(registry), Arc::new(RuntimeInfo::default()))
        .with_job_terminal_attention(db, controller);
    deliver(&rt, &a, &job).await;
}

#[tokio::test]
async fn mcp_events_project_delivery_rechecks_access_after_timeout() {
    use crate::mcp::events::tests::{account, revoke_pending, subscribe_project};
    let (_tmp, rt, db) = attention_runtime().await;
    db.enable_events();
    let a = account(&db, "alice");
    let (job, request) = start_owned_job(&rt, "events", "demo", &a).await;
    subscribe_project(&rt, &a, "agent:events:demo").await;
    complete_job(&rt, "events", &request, Some(1)).await;
    revoke_pending(&rt, &a, &job).await;
}
