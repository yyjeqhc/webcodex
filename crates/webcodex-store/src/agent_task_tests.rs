use super::agent_task::*;
use super::agent_wait::{
    AgentWaitEventSelector, AgentWaitMode, AgentWaitState, NewAgentWait,
    AGENT_WAIT_EVENT_KIND_AGENT_TASK_TERMINAL,
};
use super::agent_wake::{AgentWakeState, AGENT_WAKE_CONSUME_TOKEN_PREFIX};
use super::communication::{
    NewAgentEndpoint, NewAgentIdentity, NewConversation, NewConversationMessage,
};
use super::goal::{GoalCorrelationKind, GoalLifecycle, NewGoal};
use super::store_primitives::{CommunicationPrincipal, COMMUNICATION_PRINCIPAL_DIGEST_PREFIX};
use super::Database;
use crate::server_instance::ServerInstanceGuard;
use rusqlite::params;
use std::sync::{mpsc, Arc, Barrier};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use webcodex_core::coding_agent::{CodingAgentExecutionState, CodingAgentRunState};

const T0: i64 = 1_000_000;

fn wall_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("wall clock after Unix epoch")
        .as_millis()
        .try_into()
        .expect("wall-clock milliseconds fit i64")
}

fn principal(hex: char) -> CommunicationPrincipal {
    CommunicationPrincipal {
        kind: "user".to_string(),
        digest: format!(
            "{COMMUNICATION_PRINCIPAL_DIGEST_PREFIX}{}",
            hex.to_string().repeat(64)
        ),
    }
}

fn agent(db: &Database, owner: &CommunicationPrincipal, label: &str) -> String {
    db.create_agent_identity(
        owner,
        NewAgentIdentity {
            handle: label.to_string(),
            display_name: label.to_string(),
            description: String::new(),
            specialty_labels: Vec::new(),
            idempotency_key: format!("create-{label}"),
        },
    )
    .unwrap()
    .agent
    .agent_id
}

fn task_input(assignee_agent_id: Option<String>, key: &str) -> NewAgentTask {
    NewAgentTask {
        title: "Durable work".to_string(),
        instruction: "Perform bounded durable work without assuming a window or Endpoint."
            .to_string(),
        assignee_agent_id,
        source_conversation_id: None,
        source_message_id: None,
        referenced_project_id: Some("agent:special:reference-only".to_string()),
        idempotency_key: key.to_string(),
    }
}

fn create_assigned_task(
    db: &Database,
    owner: &CommunicationPrincipal,
    assignee: &str,
    key: &str,
) -> String {
    db.create_agent_task_at(owner, task_input(Some(assignee.to_string()), key), T0)
        .unwrap()
        .task
        .summary
        .task_id
}

fn start(
    db: &Database,
    owner: &CommunicationPrincipal,
    task_id: &str,
    assignee: &str,
    key: &str,
    now: i64,
) -> AgentTaskAttemptStartMutation {
    db.start_agent_task_attempt_at(owner, task_id, assignee, key, now)
        .unwrap()
}

fn attach_wake_endpoint(
    db: &Database,
    owner: &CommunicationPrincipal,
    agent_id: &str,
    host: &str,
    client_attachment_id: Option<&str>,
    key: &str,
) -> super::communication::AgentEndpointRecord {
    db.attach_agent_endpoint(
        owner,
        NewAgentEndpoint {
            agent_id: agent_id.to_string(),
            host: host.to_string(),
            client_attachment_id: client_attachment_id.map(str::to_string),
            wake_capable: true,
            idempotency_key: key.to_string(),
        },
    )
    .unwrap()
    .endpoint
}

struct EndpointTakeoverFixture {
    assignee: String,
    task_id: String,
    task_attempt_id: String,
    task_attempt_fence: String,
    task_attempt_controller_generation: i64,
    pre_dispatch_lease_expires_at_unix_ms: i64,
    dispatch_grace_expires_at_unix_ms: i64,
    endpoint_id: String,
    endpoint_controller_generation: i64,
    wake_id: String,
    wake_attempt_id: String,
    wake_claim_fence: String,
    consume_token: String,
}

fn attempt_lease_expires_at(db: &Database, attempt_id: &str) -> i64 {
    db.conn_for_tests()
        .query_row(
            "SELECT lease_expires_at_unix_ms FROM wc_agent_task_attempts WHERE attempt_id = ?1",
            [attempt_id],
            |row| row.get(0),
        )
        .unwrap()
}

fn prepared_endpoint_takeover_fixture(
    db: &Database,
    owner: &CommunicationPrincipal,
    label: &str,
    started_at: i64,
) -> EndpointTakeoverFixture {
    let assignee = agent(db, owner, &format!("{label}-agent"));
    let task_id = create_assigned_task(db, owner, &assignee, &format!("{label}-task"));
    let started = start(
        db,
        owner,
        &task_id,
        &assignee,
        &format!("{label}-attempt"),
        started_at,
    );
    let pre_dispatch_lease_expires_at_unix_ms = started_at + DEFAULT_AGENT_TASK_ATTEMPT_LEASE_MS;
    assert_eq!(
        started.attempt.lease_expires_at_unix_ms, pre_dispatch_lease_expires_at_unix_ms,
        "A4b starts with the ordinary short pre-dispatch Attempt lease"
    );
    let execution = db
        .start_agent_task_endpoint_continuation_at(
            owner,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            started.attempt.attempt_controller_generation,
            started_at + 1,
        )
        .unwrap();
    let endpoint = attach_wake_endpoint(
        db,
        owner,
        &assignee,
        "ChatGPT",
        Some(&format!("{label}-view")),
        &format!("{label}-endpoint"),
    );
    let claim = db
        .claim_next_agent_wake(
            owner,
            &assignee,
            &endpoint.endpoint_id,
            endpoint.controller_generation,
            "mcp_app",
        )
        .unwrap()
        .unwrap();
    assert_eq!(claim.wake.wake_id, execution.execution.wake_id);
    assert_eq!(attempt_lease_expires_at(db, &started.attempt.attempt_id),
        pre_dispatch_lease_expires_at_unix_ms, "claim alone does not extend the short lease");
    db.prepare_agent_wake_dispatch_at(
        owner,
        &assignee,
        &endpoint.endpoint_id,
        endpoint.controller_generation,
        &claim.wake.wake_id,
        &claim.attempt.attempt_id,
        &claim.claim_fence,
        &claim.consume_token,
        started_at + 2,
    )
    .unwrap();
    assert_eq!(
        attempt_lease_expires_at(db, &started.attempt.attempt_id),
        started_at + 2 + AGENT_TASK_ENDPOINT_DISPATCH_GRACE_MS,
        "Prepared must reserve scheduling grace before calling the Host"
    );
    let task_attempt_controller_generation = db
        .read_agent_task(owner, &task_id)
        .unwrap()
        .summary
        .latest_attempt
        .unwrap()
        .attempt_controller_generation;
    EndpointTakeoverFixture {
        assignee,
        task_id,
        task_attempt_id: started.attempt.attempt_id,
        task_attempt_fence: started.attempt_fence,
        task_attempt_controller_generation,
        pre_dispatch_lease_expires_at_unix_ms,
        dispatch_grace_expires_at_unix_ms: started_at + 2 + AGENT_TASK_ENDPOINT_DISPATCH_GRACE_MS,
        endpoint_id: endpoint.endpoint_id,
        endpoint_controller_generation: endpoint.controller_generation,
        wake_id: claim.wake.wake_id,
        wake_attempt_id: claim.attempt.attempt_id,
        wake_claim_fence: claim.claim_fence,
        consume_token: claim.consume_token,
    }
}

fn dispatched_endpoint_takeover_fixture(
    db: &Database,
    owner: &CommunicationPrincipal,
    label: &str,
    started_at: i64,
) -> EndpointTakeoverFixture {
    let fixture = prepared_endpoint_takeover_fixture(db, owner, label, started_at);
    db.complete_agent_wake_delivery_at(
        owner,
        &fixture.assignee,
        &fixture.endpoint_id,
        fixture.endpoint_controller_generation,
        &fixture.wake_id,
        &fixture.wake_attempt_id,
        &fixture.wake_claim_fence,
        started_at + 2,
    )
    .unwrap();
    assert_eq!(
        attempt_lease_expires_at(db, &fixture.task_attempt_id),
        fixture.dispatch_grace_expires_at_unix_ms,
        "Host ACK preserves the already established Prepared scheduling grace"
    );
    fixture
}

fn dispatch_and_consume_next_wake(
    db: &Database,
    owner: &CommunicationPrincipal,
    assignee: &str,
    endpoint_id: &str,
    endpoint_controller_generation: i64,
) -> (String, String, String) {
    let claim = db
        .claim_next_agent_wake(
            owner,
            assignee,
            endpoint_id,
            endpoint_controller_generation,
            "active_turn_negative_proof_test",
        )
        .unwrap()
        .expect("pending Wake");
    let trigger_kind = claim.wake.trigger_kind.clone();
    let wake_id = claim.wake.wake_id.clone();
    let consume_token = claim.consume_token.clone();
    db.prepare_agent_wake_dispatch(
        owner,
        assignee,
        endpoint_id,
        endpoint_controller_generation,
        &wake_id,
        &claim.attempt.attempt_id,
        &claim.claim_fence,
        &consume_token,
    )
    .unwrap();
    db.complete_agent_wake_delivery(
        owner,
        assignee,
        endpoint_id,
        endpoint_controller_generation,
        &wake_id,
        &claim.attempt.attempt_id,
        &claim.claim_fence,
    )
    .unwrap();
    let consumed = db
        .consume_agent_wake(
            owner,
            assignee,
            endpoint_id,
            endpoint_controller_generation,
            &wake_id,
            &consume_token,
        )
        .unwrap();
    assert_eq!(consumed.state, AgentWakeState::Consumed);
    (trigger_kind, wake_id, consume_token)
}

fn coding_binding_intent(label: &str) -> AgentTaskCodingRunBindingIntent {
    AgentTaskCodingRunBindingIntent {
        run_id: format!("wc_agent_run_{label}"),
        runtime_project_id: "agent:special:reference-only".to_string(),
        provider_id: "codex".to_string(),
        provider_instance_id: format!("provider-instance-{label}"),
        authority_fingerprint: format!("auth_{label}"),
        coding_agent_intent_fingerprint: format!("coding-intent-{label}"),
        binding_intent_fingerprint: format!("binding-intent-{label}"),
    }
}

fn coding_observation(
    intent: &AgentTaskCodingRunBindingIntent,
    run_state: &str,
    execution_state: &str,
    revision: i64,
) -> AgentTaskCodingRunObservation {
    AgentTaskCodingRunObservation {
        run_id: intent.run_id.clone(),
        runtime_project_id: intent.runtime_project_id.clone(),
        provider_id: intent.provider_id.clone(),
        provider_instance_id: intent.provider_instance_id.clone(),
        authority_fingerprint: intent.authority_fingerprint.clone(),
        coding_agent_intent_fingerprint: intent.coding_agent_intent_fingerprint.clone(),
        run_state: CodingAgentRunState::from_wire(run_state).expect("valid test run state"),
        execution_state: CodingAgentExecutionState::from_wire(execution_state)
            .expect("valid test execution state"),
        observation_revision: revision,
        terminal_stop_reason: match (run_state, execution_state) {
            ("completed", _) => Some("end_turn".to_string()),
            ("cancelled", "completed") => Some("cancelled".to_string()),
            _ => None,
        },
        terminal_error_code: match run_state {
            "failed" => Some("provider_failed".to_string()),
            "lost" => Some("coding_agent_transport_lost".to_string()),
            _ => None,
        },
        terminal_message: matches!(run_state, "completed" | "failed" | "cancelled" | "lost")
            .then(|| format!("terminal-{run_state}")),
        completed_at_unix: matches!(run_state, "completed" | "failed" | "cancelled" | "lost")
            .then_some(1234),
    }
}

fn prepare_coding_binding(
    db: &Database,
    owner: &CommunicationPrincipal,
    task_id: &str,
    assignee: &str,
    started: &AgentTaskAttemptStartMutation,
    intent: &AgentTaskCodingRunBindingIntent,
    now: i64,
) -> AgentTaskCodingRunPrepared {
    db.prepare_agent_task_coding_run_at(
        owner,
        "agent:special:reference-only",
        task_id,
        &started.attempt.attempt_id,
        assignee,
        &started.attempt_fence,
        started.attempt.attempt_controller_generation,
        intent,
        now,
    )
    .unwrap()
}

fn prepare_coding_dispatch(
    db: &Database,
    owner: &CommunicationPrincipal,
    task_id: &str,
    assignee: &str,
    started: &AgentTaskAttemptStartMutation,
    intent: &AgentTaskCodingRunBindingIntent,
    now: i64,
) {
    prepare_coding_binding(db, owner, task_id, assignee, started, intent, now);
    db.claim_agent_task_coding_run_dispatch(
        owner,
        task_id,
        &started.attempt.attempt_id,
        assignee,
        &started.attempt_fence,
        1,
        &intent.binding_intent_fingerprint,
    )
    .unwrap();
}

#[test]
fn coding_run_binding_is_unique_replayable_and_fenced_before_dispatch() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-coding-binding.db")).unwrap();
    let owner = principal('1');
    let assignee = agent(&db, &owner, "coding-binding-agent");
    let task_id = create_assigned_task(&db, &owner, &assignee, "coding-binding-task");
    let now = wall_now_ms();
    let started = start(
        &db,
        &owner,
        &task_id,
        &assignee,
        "coding-binding-start",
        now,
    );

    let context = db
        .agent_task_coding_run_start_context_at(
            &owner,
            "agent:special:reference-only",
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            1,
            now + 1,
        )
        .unwrap();
    assert_eq!(
        context.task.instruction,
        task_input(None, "ignored").instruction
    );
    assert_eq!(context.attempt.attempt_id, started.attempt.attempt_id);
    let project_error = db
        .agent_task_coding_run_start_context_at(
            &owner,
            "agent:special:wrong-project",
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            1,
            now + 1,
        )
        .unwrap_err();
    assert_eq!(project_error.code(), "agent_task_project_mismatch");

    let intent = coding_binding_intent("binding-one");
    let prepared =
        prepare_coding_binding(&db, &owner, &task_id, &assignee, &started, &intent, now + 2);
    assert_eq!(
        prepared.binding.dispatch_state,
        AgentTaskCodingRunDispatchState::Prepared
    );
    assert!(!prepared.replayed);
    assert_eq!(
        db.read_agent_task(&owner, &task_id)
            .unwrap()
            .summary
            .execution_kind,
        Some(AgentTaskExecutionKind::CodingAgentRun)
    );

    let replay =
        prepare_coding_binding(&db, &owner, &task_id, &assignee, &started, &intent, now + 3);
    assert!(replay.replayed);
    assert_eq!(replay.binding.run_id, intent.run_id);

    let mut changed = intent.clone();
    changed.provider_id = "other-provider".to_string();
    changed.binding_intent_fingerprint = "binding-intent-changed".to_string();
    let conflict = db
        .prepare_agent_task_coding_run_at(
            &owner,
            "agent:special:reference-only",
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            1,
            &changed,
            now + 4,
        )
        .unwrap_err();
    assert_eq!(conflict.code(), "agent_task_coding_run_binding_conflict");

    let first_claim = db
        .claim_agent_task_coding_run_dispatch(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            1,
            &intent.binding_intent_fingerprint,
        )
        .unwrap();
    assert!(first_claim.may_dispatch);
    assert_eq!(
        first_claim.binding.dispatch_state,
        AgentTaskCodingRunDispatchState::OutcomeUnknown
    );
    let retry_claim = db
        .claim_agent_task_coding_run_dispatch(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            1,
            &intent.binding_intent_fingerprint,
        )
        .unwrap();
    assert!(!retry_claim.may_dispatch);
    assert_eq!(retry_claim.binding.run_id, intent.run_id);
    assert_eq!(
        db.conn_for_tests()
            .query_row(
                "SELECT COUNT(*) FROM wc_agent_task_coding_runs",
                [],
                |row| { row.get::<_, i64>(0) }
            )
            .unwrap(),
        1
    );
}

#[test]
fn definitive_not_started_releases_backend_fence_after_lease_expiry() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-coding-not-started.db")).unwrap();
    let owner = principal('2');
    let agent_a = agent(&db, &owner, "coding-not-started-a");
    let agent_b = agent(&db, &owner, "coding-not-started-b");
    let now = wall_now_ms();

    let task_id = create_assigned_task(&db, &owner, &agent_a, "coding-not-started-task");
    let started = start(
        &db,
        &owner,
        &task_id,
        &agent_a,
        "coding-not-started-start",
        now,
    );
    let intent = coding_binding_intent("not-started-one");
    prepare_coding_dispatch(&db, &owner, &task_id, &agent_a, &started, &intent, now + 1);
    let not_started = db
        .record_agent_task_coding_run_not_started(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &intent.run_id,
        )
        .unwrap();
    assert_eq!(
        not_started.dispatch_state,
        AgentTaskCodingRunDispatchState::NotStarted
    );
    let second = db
        .start_agent_task_attempt_at(
            &owner,
            &task_id,
            &agent_a,
            "coding-not-started-second",
            started.attempt.lease_expires_at_unix_ms,
        )
        .unwrap();
    assert_eq!(second.attempt.attempt_number, 2);

    let reassign_task =
        create_assigned_task(&db, &owner, &agent_a, "coding-not-started-reassign-task");
    let reassign_started = start(
        &db,
        &owner,
        &reassign_task,
        &agent_a,
        "coding-not-started-reassign-start",
        now + 10,
    );
    let reassign_intent = coding_binding_intent("not-started-reassign");
    prepare_coding_dispatch(
        &db,
        &owner,
        &reassign_task,
        &agent_a,
        &reassign_started,
        &reassign_intent,
        now + 11,
    );
    db.record_agent_task_coding_run_not_started(
        &owner,
        &reassign_task,
        &reassign_started.attempt.attempt_id,
        &reassign_intent.run_id,
    )
    .unwrap();
    let reassigned = db
        .assign_agent_task_at(
            &owner,
            &reassign_task,
            &agent_b,
            reassign_started.attempt.lease_expires_at_unix_ms,
        )
        .unwrap();
    assert_eq!(
        reassigned.task.summary.assignee_agent_id.as_deref(),
        Some(agent_b.as_str())
    );
}

#[test]
fn unresolved_coding_execution_blocks_replacement_and_reassignment_after_lease_expiry() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-coding-blocking.db")).unwrap();
    let owner = principal('3');
    let agent_a = agent(&db, &owner, "coding-block-a");
    let agent_b = agent(&db, &owner, "coding-block-b");
    let now = wall_now_ms();

    for (index, run_state, execution_state, expected_error) in [
        (0_i64, None, None, "agent_task_execution_outcome_unknown"),
        (
            1,
            Some("running"),
            Some("started"),
            "agent_task_execution_active",
        ),
        (
            2,
            Some("waiting_permission"),
            Some("started"),
            "agent_task_execution_active",
        ),
        (
            3,
            Some("lost"),
            Some("outcome_unknown"),
            "agent_task_execution_outcome_unknown",
        ),
    ] {
        let task_id =
            create_assigned_task(&db, &owner, &agent_a, &format!("coding-block-task-{index}"));
        let started = start(
            &db,
            &owner,
            &task_id,
            &agent_a,
            &format!("coding-block-start-{index}"),
            now + index * 20,
        );
        let intent = coding_binding_intent(&format!("blocking-{index}"));
        prepare_coding_dispatch(
            &db,
            &owner,
            &task_id,
            &agent_a,
            &started,
            &intent,
            now + index * 20 + 1,
        );
        if let (Some(run_state), Some(execution_state)) = (run_state, execution_state) {
            db.record_agent_task_coding_run_observation(
                &owner,
                &task_id,
                &started.attempt.attempt_id,
                &coding_observation(&intent, run_state, execution_state, 1),
            )
            .unwrap();
        }
        let replacement = db
            .start_agent_task_attempt_at(
                &owner,
                &task_id,
                &agent_a,
                &format!("coding-block-replacement-{index}"),
                started.attempt.lease_expires_at_unix_ms,
            )
            .unwrap_err();
        assert_eq!(replacement.code(), expected_error, "case {index}");
        let reassignment = db
            .assign_agent_task_at(
                &owner,
                &task_id,
                &agent_b,
                started.attempt.lease_expires_at_unix_ms + 1,
            )
            .unwrap_err();
        assert_eq!(reassignment.code(), expected_error, "case {index}");
        let task = db
            .read_agent_task_at(
                &owner,
                &task_id,
                started.attempt.lease_expires_at_unix_ms + 2,
            )
            .unwrap();
        assert_eq!(task.summary.state, AgentTaskState::Active);
        assert!(task.summary.execution_bound);
    }
}

#[test]
fn backend_terminal_truth_reconciles_exact_attempt_after_ordinary_lease_expiry() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-coding-terminal.db")).unwrap();
    let owner = principal('4');
    let assignee = agent(&db, &owner, "coding-terminal-agent");
    let goal_controller = agent(&db, &owner, "coding-terminal-controller");
    let waiter = agent(&db, &owner, "coding-terminal-waiter");
    let wait_endpoint = attach_wake_endpoint(
        &db,
        &owner,
        &waiter,
        "ChatGPT",
        Some("coding-terminal-wait-view"),
        "coding-terminal-wait-endpoint",
    );
    let now = wall_now_ms();
    let task_id = create_assigned_task(&db, &owner, &assignee, "coding-terminal-task");
    let agent_wait = db
        .create_agent_wait(
            &owner,
            NewAgentWait {
                target_agent_id: waiter.clone(),
                goal_id: None,
                endpoint_id: wait_endpoint.endpoint_id.clone(),
                expected_controller_generation: wait_endpoint.controller_generation,
                mode: AgentWaitMode::Any,
                events: vec![AgentWaitEventSelector {
                    kind: AGENT_WAIT_EVENT_KIND_AGENT_TASK_TERMINAL.to_string(),
                    task_id: task_id.clone(),
                }],
                idempotency_key: "coding-terminal-agent-wait".to_string(),
            },
        )
        .unwrap()
        .agent_wait;
    assert_eq!(agent_wait.state, AgentWaitState::Waiting);
    let goal_id = db
        .create_goal_at(
            &owner,
            NewGoal {
                completion_conditions: Vec::new(),
                steps: Vec::new(),
                title: "Coding terminal Goal".to_string(),
                objective: "Re-evaluate high-level intent after backend terminal truth."
                    .to_string(),
                controller_agent_id: Some(goal_controller.clone()),
                idempotency_key: "coding-terminal-goal".to_string(),
            },
            now,
        )
        .unwrap()
        .goal
        .summary
        .goal_id;
    db.associate_goal_reference_at(
        &owner,
        &goal_id,
        GoalCorrelationKind::AgentTask,
        &task_id,
        "coding-terminal-goal-link",
        now + 1,
    )
    .unwrap();
    let started = start(
        &db,
        &owner,
        &task_id,
        &assignee,
        "coding-terminal-start",
        now,
    );
    let intent = coding_binding_intent("terminal-completed");
    prepare_coding_dispatch(&db, &owner, &task_id, &assignee, &started, &intent, now + 1);
    let completed = coding_observation(&intent, "completed", "completed", 7);
    db.record_agent_task_coding_run_observation(
        &owner,
        &task_id,
        &started.attempt.attempt_id,
        &completed,
    )
    .unwrap();

    let stale_generic = db
        .complete_agent_task_attempt_at(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            1,
            AgentTaskState::Succeeded,
            Some("stale browser completion"),
            None,
            "stale-generic-completion",
            started.attempt.lease_expires_at_unix_ms,
        )
        .unwrap_err();
    assert_eq!(stale_generic.code(), "agent_task_attempt_stale");

    let reconciled = db
        .terminalize_agent_task_coding_run(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &completed,
            Some("bounded coding result"),
            Some("coding_agent_completed"),
        )
        .unwrap();
    assert!(reconciled.state_changed);
    assert_eq!(reconciled.attention_event_count, 1);
    assert_eq!(
        reconciled.attention_target_agent_ids,
        vec![goal_controller.clone()]
    );
    assert_eq!(reconciled.wait_target_agent_ids, vec![waiter.clone()]);
    let resumed_wait = db.read_agent_wait(&owner, &agent_wait.wait_id).unwrap();
    assert_eq!(resumed_wait.state, AgentWaitState::Triggered);
    assert_eq!(resumed_wait.match_count, 1);
    assert_eq!(resumed_wait.matches[0].task_id, task_id);
    assert_eq!(
        db.conn_for_tests()
            .query_row(
                "SELECT COUNT(*) FROM wc_agent_wakes
                 WHERE trigger_kind = 'agent_wait_events' AND source_wait_id = ?1 AND state = 'pending'",
                [agent_wait.wait_id.as_str()],
                |row| row.get::<_, i64>(0),
            )
            .unwrap(),
        1,
        "terminal CodingAgent reconciliation must durably trigger the Agent Wait in the same transaction"
    );
    assert_eq!(reconciled.task.state, AgentTaskState::Succeeded);
    assert_eq!(reconciled.attempt.state, AgentTaskAttemptState::Succeeded);
    assert_eq!(
        reconciled.binding.dispatch_state,
        AgentTaskCodingRunDispatchState::Terminal
    );
    let attention_count: i64 = db
        .conn_for_tests()
        .query_row(
            "SELECT COUNT(*)
             FROM wc_agent_attention_events e
             JOIN wc_agent_wakes w ON w.source_event_id = e.event_id
             WHERE e.kind = 'agent_task_terminal' AND e.goal_id = ?1
               AND e.task_id = ?2 AND e.task_attempt_id = ?3
               AND e.target_agent_id = ?4 AND e.terminal_task_state = 'succeeded'
               AND w.trigger_kind = 'attention_event' AND w.state = 'pending'",
            params![
                goal_id,
                task_id,
                started.attempt.attempt_id,
                goal_controller
            ],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(attention_count, 1);
    let goal = db.read_goal(&owner, &goal_id).unwrap();
    assert_eq!(goal.summary.lifecycle, GoalLifecycle::Active);
    assert_eq!(goal.summary.revision, 2);

    let replay_observation = db
        .record_agent_task_coding_run_observation(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &completed,
        )
        .unwrap();
    assert_eq!(
        replay_observation.dispatch_state,
        AgentTaskCodingRunDispatchState::Terminal
    );
    let replay = db
        .terminalize_agent_task_coding_run(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &completed,
            Some("bounded coding result"),
            Some("coding_agent_completed"),
        )
        .unwrap();
    assert!(!replay.state_changed);
    assert_eq!(replay.attention_event_count, 0);
    let replay_attention_count: i64 = db
        .conn_for_tests()
        .query_row(
            "SELECT COUNT(*) FROM wc_agent_attention_events
             WHERE goal_id = ?1 AND task_attempt_id = ?2",
            params![goal_id, started.attempt.attempt_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(replay_attention_count, 1);
}

#[test]
fn backend_terminal_truth_routes_goal_scoped_wait_without_duplicate_attention() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-coding-goal-scoped-wait.db")).unwrap();
    let owner = principal('5');
    let worker = agent(&db, &owner, "coding-goal-scoped-worker");
    let controller = agent(&db, &owner, "coding-goal-scoped-controller");
    let endpoint = attach_wake_endpoint(
        &db,
        &owner,
        &controller,
        "ChatGPT",
        Some("coding-goal-scoped-controller-view"),
        "coding-goal-scoped-endpoint",
    );
    let now = wall_now_ms();
    let task_id = create_assigned_task(&db, &owner, &worker, "coding-goal-scoped-task");
    let goal_id = db
        .create_goal_at(
            &owner,
            NewGoal {
                completion_conditions: Vec::new(),
                steps: Vec::new(),
                title: "Coding Goal-scoped rendezvous".to_string(),
                objective: "Route exact terminal attention through the explicit rendezvous."
                    .to_string(),
                controller_agent_id: Some(controller.clone()),
                idempotency_key: "coding-goal-scoped-goal".to_string(),
            },
            now,
        )
        .unwrap()
        .goal
        .summary
        .goal_id;
    db.associate_goal_reference_at(
        &owner,
        &goal_id,
        GoalCorrelationKind::AgentTask,
        &task_id,
        "coding-goal-scoped-link",
        now + 1,
    )
    .unwrap();
    let agent_wait = db
        .create_agent_wait(
            &owner,
            NewAgentWait {
                target_agent_id: controller.clone(),
                goal_id: Some(goal_id.clone()),
                endpoint_id: endpoint.endpoint_id.clone(),
                expected_controller_generation: endpoint.controller_generation,
                mode: AgentWaitMode::All,
                events: vec![AgentWaitEventSelector {
                    kind: AGENT_WAIT_EVENT_KIND_AGENT_TASK_TERMINAL.to_string(),
                    task_id: task_id.clone(),
                }],
                idempotency_key: "coding-goal-scoped-wait".to_string(),
            },
        )
        .unwrap()
        .agent_wait;
    assert_eq!(agent_wait.state, AgentWaitState::Waiting);
    assert_eq!(agent_wait.match_count, 0);

    let started = start(
        &db,
        &owner,
        &task_id,
        &worker,
        "coding-goal-scoped-start",
        now + 2,
    );
    let intent = coding_binding_intent("goal-scoped-terminal-completed");
    prepare_coding_dispatch(&db, &owner, &task_id, &worker, &started, &intent, now + 3);
    let completed = coding_observation(&intent, "completed", "completed", 9);
    db.record_agent_task_coding_run_observation(
        &owner,
        &task_id,
        &started.attempt.attempt_id,
        &completed,
    )
    .unwrap();

    let reconciled = db
        .terminalize_agent_task_coding_run(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &completed,
            Some("bounded coding result"),
            Some("coding_agent_completed"),
        )
        .unwrap();
    assert!(reconciled.state_changed);
    assert_eq!(reconciled.attention_event_count, 0);
    assert!(reconciled.attention_target_agent_ids.is_empty());
    assert_eq!(
        reconciled.wait_target_agent_ids,
        vec![controller.clone()],
        "CodingAgent terminal reconciliation must schedule only the explicit scoped Wait"
    );
    let triggered = db.read_agent_wait(&owner, &agent_wait.wait_id).unwrap();
    assert_eq!(triggered.state, AgentWaitState::Triggered);
    assert_eq!(triggered.match_count, 1);
    assert_eq!(triggered.goal_id.as_deref(), Some(goal_id.as_str()));
    let attention_count: i64 = db
        .conn_for_tests()
        .query_row(
            "SELECT COUNT(*) FROM wc_agent_attention_events
             WHERE goal_id = ?1 AND task_id = ?2 AND task_attempt_id = ?3",
            params![goal_id, task_id, started.attempt.attempt_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(attention_count, 0);
    let wait_wake_count: i64 = db
        .conn_for_tests()
        .query_row(
            "SELECT COUNT(*) FROM wc_agent_wakes
             WHERE trigger_kind = 'agent_wait_events' AND source_wait_id = ?1 AND state = 'pending'",
            [agent_wait.wait_id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(wait_wake_count, 1);
}

#[test]
fn coding_run_observation_merge_preserves_newer_terminal_truth() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-coding-monotonic.db")).unwrap();
    let owner = principal('a');
    let assignee = agent(&db, &owner, "coding-monotonic-agent");
    let now = wall_now_ms();
    let task_id = create_assigned_task(&db, &owner, &assignee, "coding-monotonic-task");
    let started = start(
        &db,
        &owner,
        &task_id,
        &assignee,
        "coding-monotonic-start",
        now,
    );
    let intent = coding_binding_intent("monotonic-run");
    prepare_coding_dispatch(&db, &owner, &task_id, &assignee, &started, &intent, now + 1);

    let running_rev1 = coding_observation(&intent, "running", "started", 1);
    db.record_agent_task_coding_run_observation(
        &owner,
        &task_id,
        &started.attempt.attempt_id,
        &running_rev1,
    )
    .unwrap();

    let mut completed_rev2 = coding_observation(&intent, "completed", "completed", 2);
    completed_rev2.terminal_message = Some("authoritative rev2 completion".to_string());
    completed_rev2.completed_at_unix = Some(2222);
    db.record_agent_task_coding_run_observation(
        &owner,
        &task_id,
        &started.attempt.attempt_id,
        &completed_rev2,
    )
    .unwrap();
    let terminal = db
        .terminalize_agent_task_coding_run(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &completed_rev2,
            Some("authoritative result"),
            Some("coding_agent_completed"),
        )
        .unwrap();
    assert_eq!(terminal.task.state, AgentTaskState::Succeeded);
    assert_eq!(terminal.attempt.state, AgentTaskAttemptState::Succeeded);

    let stale = db
        .record_agent_task_coding_run_observation(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &running_rev1,
        )
        .unwrap();
    assert_eq!(
        stale.dispatch_state,
        AgentTaskCodingRunDispatchState::Terminal
    );
    assert_eq!(stale.last_observation_revision, Some(2));
    assert_eq!(
        stale.last_observed_run_state,
        Some(CodingAgentRunState::Completed)
    );
    assert_eq!(
        stale.last_observed_execution_state,
        Some(CodingAgentExecutionState::Completed)
    );
    assert_eq!(stale.terminal_stop_reason.as_deref(), Some("end_turn"));
    assert_eq!(stale.terminal_error_code, None);
    assert_eq!(
        stale.terminal_message.as_deref(),
        Some("authoritative rev2 completion")
    );
    assert_eq!(stale.completed_at_unix, Some(2222));

    let exact_replay = db
        .record_agent_task_coding_run_observation(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &completed_rev2,
        )
        .unwrap();
    assert_eq!(exact_replay, stale);
    let replay_terminal = db
        .terminalize_agent_task_coding_run(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &completed_rev2,
            Some("authoritative result"),
            Some("coding_agent_completed"),
        )
        .unwrap();
    assert!(!replay_terminal.state_changed);

    let running_rev3 = coding_observation(&intent, "running", "started", 3);
    let regression = db
        .record_agent_task_coding_run_observation(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &running_rev3,
        )
        .unwrap_err();
    assert_eq!(
        regression.code(),
        "agent_task_coding_run_observation_conflict"
    );
    let unchanged = db
        .read_agent_task_coding_run_binding(&owner, &task_id, &started.attempt.attempt_id)
        .unwrap();
    assert_eq!(unchanged, stale);
    let task = db.read_agent_task(&owner, &task_id).unwrap();
    assert_eq!(task.summary.state, AgentTaskState::Succeeded);
    assert_eq!(
        task.summary.latest_attempt.unwrap().state,
        AgentTaskAttemptState::Succeeded
    );
}

#[test]
fn coding_run_observation_equal_revision_conflict_keeps_stored_truth() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-coding-revision-conflict.db")).unwrap();
    let owner = principal('b');
    let assignee = agent(&db, &owner, "coding-revision-conflict-agent");
    let now = wall_now_ms();
    let task_id = create_assigned_task(&db, &owner, &assignee, "coding-revision-conflict-task");
    let started = start(
        &db,
        &owner,
        &task_id,
        &assignee,
        "coding-revision-conflict-start",
        now,
    );
    let intent = coding_binding_intent("revision-conflict-run");
    prepare_coding_dispatch(&db, &owner, &task_id, &assignee, &started, &intent, now + 1);

    let running_rev2 = coding_observation(&intent, "running", "started", 2);
    let stored = db
        .record_agent_task_coding_run_observation(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &running_rev2,
        )
        .unwrap();
    let completed_rev2 = coding_observation(&intent, "completed", "completed", 2);
    let conflict = db
        .record_agent_task_coding_run_observation(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &completed_rev2,
        )
        .unwrap_err();
    assert_eq!(
        conflict.code(),
        "agent_task_coding_run_observation_conflict"
    );
    let unchanged = db
        .read_agent_task_coding_run_binding(&owner, &task_id, &started.attempt.attempt_id)
        .unwrap();
    assert_eq!(unchanged, stored);
    assert_eq!(unchanged.last_observation_revision, Some(2));
    assert_eq!(
        unchanged.last_observed_run_state,
        Some(CodingAgentRunState::Running)
    );
    assert_eq!(unchanged.terminal_stop_reason, None);
    assert_eq!(unchanged.terminal_message, None);
}

#[test]
fn coding_run_terminal_observation_stays_monotonic_after_restart() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("agent-task-coding-monotonic-restart.db");
    let owner = principal('c');
    let now = wall_now_ms();
    let (task_id, attempt_id, running_rev1, completed_rev2) = {
        let db = Database::open(&path).unwrap();
        let assignee = agent(&db, &owner, "coding-monotonic-restart-agent");
        let task_id = create_assigned_task(&db, &owner, &assignee, "coding-monotonic-restart-task");
        let started = start(
            &db,
            &owner,
            &task_id,
            &assignee,
            "coding-monotonic-restart-start",
            now,
        );
        let intent = coding_binding_intent("monotonic-restart-run");
        prepare_coding_dispatch(&db, &owner, &task_id, &assignee, &started, &intent, now + 1);
        let running_rev1 = coding_observation(&intent, "running", "started", 1);
        db.record_agent_task_coding_run_observation(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &running_rev1,
        )
        .unwrap();
        let mut completed_rev2 = coding_observation(&intent, "completed", "completed", 2);
        completed_rev2.terminal_message = Some("restart rev2 completion".to_string());
        completed_rev2.completed_at_unix = Some(3333);
        db.record_agent_task_coding_run_observation(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &completed_rev2,
        )
        .unwrap();
        db.terminalize_agent_task_coding_run(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &completed_rev2,
            Some("restart result"),
            Some("coding_agent_completed"),
        )
        .unwrap();
        (
            task_id,
            started.attempt.attempt_id,
            running_rev1,
            completed_rev2,
        )
    };

    let reopened = Database::open(&path).unwrap();
    let stale = reopened
        .record_agent_task_coding_run_observation(&owner, &task_id, &attempt_id, &running_rev1)
        .unwrap();
    assert_eq!(
        stale.dispatch_state,
        AgentTaskCodingRunDispatchState::Terminal
    );
    assert_eq!(stale.last_observation_revision, Some(2));
    assert_eq!(
        stale.last_observed_run_state,
        Some(CodingAgentRunState::Completed)
    );
    assert_eq!(
        stale.terminal_message.as_deref(),
        completed_rev2.terminal_message.as_deref()
    );
    assert_eq!(stale.completed_at_unix, Some(3333));
    let task = reopened.read_agent_task(&owner, &task_id).unwrap();
    assert_eq!(task.summary.state, AgentTaskState::Succeeded);
    assert_eq!(
        task.summary.latest_attempt.unwrap().state,
        AgentTaskAttemptState::Succeeded
    );
}

#[test]
fn failed_cancelled_and_lost_have_bounded_exact_terminal_semantics() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-coding-terminal-states.db")).unwrap();
    let owner = principal('5');
    let assignee = agent(&db, &owner, "coding-terminal-states-agent");
    let now = wall_now_ms();

    for (index, run_state, reason) in [
        (0_i64, "failed", "provider_failed"),
        (1_i64, "cancelled", "coding_agent_cancelled"),
    ] {
        let task_id = create_assigned_task(
            &db,
            &owner,
            &assignee,
            &format!("coding-terminal-state-task-{index}"),
        );
        let started = start(
            &db,
            &owner,
            &task_id,
            &assignee,
            &format!("coding-terminal-state-start-{index}"),
            now + index * 20,
        );
        let intent = coding_binding_intent(&format!("terminal-state-{index}"));
        prepare_coding_dispatch(
            &db,
            &owner,
            &task_id,
            &assignee,
            &started,
            &intent,
            now + index * 20 + 1,
        );
        let observation = coding_observation(&intent, run_state, "completed", 3);
        db.record_agent_task_coding_run_observation(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &observation,
        )
        .unwrap();
        let mutation = db
            .terminalize_agent_task_coding_run(
                &owner,
                &task_id,
                &started.attempt.attempt_id,
                &observation,
                Some("bounded terminal result"),
                Some(reason),
            )
            .unwrap();
        assert_eq!(mutation.task.state, AgentTaskState::Failed);
        assert_eq!(mutation.attempt.state, AgentTaskAttemptState::Failed);
        assert_eq!(mutation.attempt.terminal_reason.as_deref(), Some(reason));
    }

    let lost_task = create_assigned_task(&db, &owner, &assignee, "coding-lost-task");
    let lost_started = start(
        &db,
        &owner,
        &lost_task,
        &assignee,
        "coding-lost-start",
        now + 50,
    );
    let lost_intent = coding_binding_intent("lost-terminal-state");
    prepare_coding_dispatch(
        &db,
        &owner,
        &lost_task,
        &assignee,
        &lost_started,
        &lost_intent,
        now + 51,
    );
    let lost = coding_observation(&lost_intent, "lost", "outcome_unknown", 4);
    let binding = db
        .record_agent_task_coding_run_observation(
            &owner,
            &lost_task,
            &lost_started.attempt.attempt_id,
            &lost,
        )
        .unwrap();
    assert_eq!(
        binding.dispatch_state,
        AgentTaskCodingRunDispatchState::OutcomeUnknown
    );
    let terminal_error = db
        .terminalize_agent_task_coding_run(
            &owner,
            &lost_task,
            &lost_started.attempt.attempt_id,
            &lost,
            Some("must not commit"),
            Some("must not commit"),
        )
        .unwrap_err();
    assert_eq!(terminal_error.code(), "agent_task_coding_run_not_terminal");
    assert_eq!(
        db.read_agent_task(&owner, &lost_task)
            .unwrap()
            .summary
            .state,
        AgentTaskState::Active
    );
    let completed_after_lost = coding_observation(&lost_intent, "completed", "completed", 6);
    let recovered = db
        .terminalize_agent_task_coding_run(
            &owner,
            &lost_task,
            &lost_started.attempt.attempt_id,
            &completed_after_lost,
            Some("recovered definitive result"),
            Some("coding_agent_completed"),
        )
        .unwrap();
    assert_eq!(recovered.task.state, AgentTaskState::Succeeded);
    assert_eq!(recovered.attempt.state, AgentTaskAttemptState::Succeeded);
    assert_eq!(
        recovered.binding.dispatch_state,
        AgentTaskCodingRunDispatchState::Terminal
    );
    assert_eq!(recovered.binding.last_observation_revision, Some(6));
    assert_eq!(
        recovered.binding.last_observed_run_state,
        Some(CodingAgentRunState::Completed)
    );
}

#[test]
fn old_coding_run_cannot_terminalize_task_after_later_attempt_exists() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-coding-later-attempt.db")).unwrap();
    let owner = principal('6');
    let assignee = agent(&db, &owner, "coding-later-agent");
    let now = wall_now_ms();
    let task_id = create_assigned_task(&db, &owner, &assignee, "coding-later-task");
    let first = start(&db, &owner, &task_id, &assignee, "coding-later-first", now);
    let intent = coding_binding_intent("later-attempt-old-run");
    prepare_coding_dispatch(&db, &owner, &task_id, &assignee, &first, &intent, now + 1);
    db.record_agent_task_coding_run_not_started(
        &owner,
        &task_id,
        &first.attempt.attempt_id,
        &intent.run_id,
    )
    .unwrap();
    let second = db
        .start_agent_task_attempt_at(
            &owner,
            &task_id,
            &assignee,
            "coding-later-second",
            first.attempt.lease_expires_at_unix_ms,
        )
        .unwrap();
    assert_eq!(second.attempt.attempt_number, 2);

    let old_terminal = coding_observation(&intent, "completed", "completed", 9);
    db.record_agent_task_coding_run_observation(
        &owner,
        &task_id,
        &first.attempt.attempt_id,
        &old_terminal,
    )
    .unwrap();
    let stale = db
        .terminalize_agent_task_coding_run(
            &owner,
            &task_id,
            &first.attempt.attempt_id,
            &old_terminal,
            Some("old result"),
            Some("coding_agent_completed"),
        )
        .unwrap_err();
    assert_eq!(stale.code(), "agent_task_attempt_stale");
    let task = db.read_agent_task(&owner, &task_id).unwrap();
    assert_eq!(task.summary.state, AgentTaskState::Active);
    assert_eq!(
        task.summary.latest_attempt.unwrap().attempt_id,
        second.attempt.attempt_id
    );
}

#[test]
fn coding_run_binding_survives_restart_without_endpoint_or_window_state() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("agent-task-coding-restart.db");
    let owner = principal('7');
    let foreign = principal('8');
    let now = wall_now_ms();
    let (task_id, attempt_id, run_id) = {
        let db = Database::open(&path).unwrap();
        let assignee = agent(&db, &owner, "coding-restart-agent");
        let task_id = create_assigned_task(&db, &owner, &assignee, "coding-restart-task");
        let started = start(
            &db,
            &owner,
            &task_id,
            &assignee,
            "coding-restart-start",
            now,
        );
        let intent = coding_binding_intent("restart-run");
        prepare_coding_dispatch(&db, &owner, &task_id, &assignee, &started, &intent, now + 1);
        db.record_agent_task_coding_run_observation(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &coding_observation(&intent, "running", "started", 11),
        )
        .unwrap();
        (task_id, started.attempt.attempt_id, intent.run_id)
    };

    let reopened = Database::open(&path).unwrap();
    let binding = reopened
        .read_agent_task_coding_run_binding(&owner, &task_id, &attempt_id)
        .unwrap();
    assert_eq!(binding.run_id, run_id);
    assert_eq!(binding.runtime_project_id, "agent:special:reference-only");
    assert_eq!(binding.provider_id, "codex");
    assert_eq!(
        binding.dispatch_state,
        AgentTaskCodingRunDispatchState::Bound
    );
    assert_eq!(
        binding.last_observed_run_state,
        Some(CodingAgentRunState::Running)
    );
    assert_eq!(binding.last_observation_revision, Some(11));
    let task = reopened.read_agent_task(&owner, &task_id).unwrap();
    assert!(task.summary.execution_bound);
    assert_eq!(
        task.summary.execution_status,
        Some(AgentTaskExecutionStatus::Active)
    );
    assert_eq!(
        task.summary.recovery_kind,
        AgentTaskExecutionRecoveryKind::Observe
    );

    let foreign_error = reopened
        .read_agent_task_coding_run_binding(&foreign, &task_id, &attempt_id)
        .unwrap_err();
    assert_eq!(foreign_error.code(), "agent_task_not_found");
}

#[test]
fn corrupt_coding_run_observation_states_fail_closed_on_binding_load() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-coding-corrupt-observation.db")).unwrap();
    let owner = principal('0');
    let assignee = agent(&db, &owner, "coding-corrupt-observation-agent");
    let task_id = create_assigned_task(&db, &owner, &assignee, "coding-corrupt-observation-task");
    let now = wall_now_ms();
    let started = start(
        &db,
        &owner,
        &task_id,
        &assignee,
        "coding-corrupt-observation-start",
        now,
    );
    let intent = coding_binding_intent("corrupt-observation-run");
    prepare_coding_dispatch(&db, &owner, &task_id, &assignee, &started, &intent, now + 1);
    db.record_agent_task_coding_run_observation(
        &owner,
        &task_id,
        &started.attempt.attempt_id,
        &coding_observation(&intent, "running", "started", 1),
    )
    .unwrap();

    db.conn_for_tests()
        .execute(
            "UPDATE wc_agent_task_coding_runs
             SET last_observed_run_state = 'future_state'
             WHERE task_id = ?1 AND attempt_id = ?2",
            params![task_id, started.attempt.attempt_id],
        )
        .unwrap();
    assert!(db
        .read_agent_task_coding_run_binding(&owner, &task_id, &started.attempt.attempt_id)
        .is_err());

    db.conn_for_tests()
        .execute(
            "UPDATE wc_agent_task_coding_runs
             SET last_observed_run_state = 'running',
                 last_observed_execution_state = 'future_state'
             WHERE task_id = ?1 AND attempt_id = ?2",
            params![task_id, started.attempt.attempt_id],
        )
        .unwrap();
    assert!(db
        .read_agent_task_coding_run_binding(&owner, &task_id, &started.attempt.attempt_id)
        .is_err());
}

#[test]
fn agent_task_create_is_keyed_bounded_and_restart_durable() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("agent-task-create.db");
    let db = Database::open(&path).unwrap();
    let owner = principal('1');
    let assignee = agent(&db, &owner, "creator-agent");
    let created = db
        .create_agent_task_at(
            &owner,
            task_input(Some(assignee.clone()), "task-create-key"),
            T0,
        )
        .unwrap();
    assert!(created.created);
    assert!(!created.replayed);
    assert!(created.state_changed);
    assert!(created
        .task
        .summary
        .task_id
        .starts_with(AGENT_TASK_ID_PREFIX));
    assert_eq!(created.task.summary.state, AgentTaskState::Ready);
    assert_eq!(
        created.task.summary.assignee_agent_id.as_deref(),
        Some(assignee.as_str())
    );
    assert_eq!(
        created.task.summary.referenced_project_id.as_deref(),
        Some("agent:special:reference-only")
    );
    assert!(created.task.summary.latest_attempt.is_none());

    let replay = db
        .create_agent_task_at(
            &owner,
            task_input(Some(assignee.clone()), "task-create-key"),
            T0 + 1,
        )
        .unwrap();
    assert_eq!(replay.task.summary.task_id, created.task.summary.task_id);
    assert!(replay.replayed);
    assert!(!replay.state_changed);

    let mut changed = task_input(Some(assignee), "task-create-key");
    changed.instruction.push_str(" changed");
    let conflict = db
        .create_agent_task_at(&owner, changed, T0 + 2)
        .unwrap_err();
    assert_eq!(conflict.code(), "communication_idempotency_conflict");

    let task_id = created.task.summary.task_id.clone();
    drop(db);
    let reopened = Database::open(&path).unwrap();
    let recovered = reopened.read_agent_task(&owner, &task_id).unwrap();
    assert_eq!(recovered.summary.task_id, task_id);
    assert_eq!(recovered.summary.state, AgentTaskState::Ready);
    assert_eq!(recovered.instruction, created.task.instruction);
}

#[test]
fn unassigned_and_foreign_assignee_tasks_fail_closed_until_explicit_assignment() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-assignment.db")).unwrap();
    let owner = principal('2');
    let foreign = principal('3');
    let owned_agent = agent(&db, &owner, "owned-assignee");
    let foreign_agent = agent(&db, &foreign, "foreign-assignee");

    let unassigned = db
        .create_agent_task_at(&owner, task_input(None, "unassigned"), T0)
        .unwrap();
    let task_id = unassigned.task.summary.task_id;
    let error = db
        .start_agent_task_attempt_at(
            &owner,
            &task_id,
            &owned_agent,
            "start-before-assign",
            T0 + 10,
        )
        .unwrap_err();
    assert_eq!(error.code(), "agent_task_unassigned");

    let foreign_error = db
        .assign_agent_task_at(&owner, &task_id, &foreign_agent, T0 + 11)
        .unwrap_err();
    assert_eq!(foreign_error.code(), "agent_not_found");

    let foreign_create = db
        .create_agent_task_at(
            &owner,
            task_input(Some(foreign_agent), "foreign-create-assignee"),
            T0 + 11,
        )
        .unwrap_err();
    assert_eq!(foreign_create.code(), "agent_not_found");

    let assigned = db
        .assign_agent_task_at(&owner, &task_id, &owned_agent, T0 + 12)
        .unwrap();
    assert!(assigned.state_changed);
    assert_eq!(
        assigned.task.summary.assignee_agent_id.as_deref(),
        Some(owned_agent.as_str())
    );
    let attempt = start(
        &db,
        &owner,
        &task_id,
        &owned_agent,
        "start-after-assign",
        T0 + 13,
    );
    assert_eq!(attempt.attempt.attempt_number, 1);
}

#[test]
fn concurrent_attempt_start_creates_exactly_one_authoritative_attempt() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("agent-task-race.db");
    let setup = Database::open(&path).unwrap();
    let owner = principal('4');
    let assignee = agent(&setup, &owner, "race-agent");
    let task_id = create_assigned_task(&setup, &owner, &assignee, "race-task");
    drop(setup);

    let barrier = Arc::new(Barrier::new(2));
    let mut handles = Vec::new();
    for suffix in ["a", "b"] {
        let path = path.clone();
        let barrier = barrier.clone();
        let owner = owner.clone();
        let assignee = assignee.clone();
        let task_id = task_id.clone();
        handles.push(std::thread::spawn(move || {
            let db = Database::open(&path).unwrap();
            barrier.wait();
            db.start_agent_task_attempt_at(
                &owner,
                &task_id,
                &assignee,
                &format!("race-start-{suffix}"),
                T0 + 100,
            )
        }));
    }
    let results = handles
        .into_iter()
        .map(|handle| handle.join().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter_map(|result| result.as_ref().err())
            .map(|error| error.code())
            .collect::<Vec<_>>(),
        vec!["agent_task_attempt_active"]
    );

    let reopened = Database::open(&path).unwrap();
    let count: i64 = reopened
        .conn_for_tests()
        .query_row(
            "SELECT COUNT(*) FROM wc_agent_task_attempts WHERE task_id = ?1",
            [task_id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 1);
}

#[test]
fn live_coding_dispatch_mutations_sample_server_time_after_serialization_wait() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("agent-task-coding-serialized-clock.db");
    let db = Arc::new(Database::open(&path).unwrap());
    let owner = principal('d');
    let assignee = agent(&db, &owner, "coding-serialized-clock-agent");
    let now = wall_now_ms();

    let prepare_task =
        create_assigned_task(&db, &owner, &assignee, "coding-serialized-prepare-task");
    let prepare_attempt = start(
        &db,
        &owner,
        &prepare_task,
        &assignee,
        "coding-serialized-prepare-start",
        now,
    );
    let prepare_intent = coding_binding_intent("serialized-prepare");

    let claim_task = create_assigned_task(&db, &owner, &assignee, "coding-serialized-claim-task");
    let claim_attempt = start(
        &db,
        &owner,
        &claim_task,
        &assignee,
        "coding-serialized-claim-start",
        now + 1,
    );
    let claim_intent = coding_binding_intent("serialized-claim");
    prepare_coding_binding(
        &db,
        &owner,
        &claim_task,
        &assignee,
        &claim_attempt,
        &claim_intent,
        now + 2,
    );

    // Hold the same Database mutex/transaction boundary used by live A4a mutations.
    // Both workers enter their production wrappers before the lease is shortened, then
    // wait until after expiry. A pre-serialization clock sample would incorrectly let
    // prepare create a binding or claim cross the external-dispatch fence.
    let guard = db.conn_for_tests();
    let (ready_tx, ready_rx) = mpsc::channel();

    let prepare_db = Arc::clone(&db);
    let prepare_owner = owner.clone();
    let prepare_assignee = assignee.clone();
    let prepare_task_id = prepare_task.clone();
    let prepare_attempt_id = prepare_attempt.attempt.attempt_id.clone();
    let prepare_fence = prepare_attempt.attempt_fence.clone();
    let prepare_intent_for_thread = prepare_intent.clone();
    let prepare_ready = ready_tx.clone();
    let prepare_handle = std::thread::spawn(move || {
        prepare_ready.send(()).unwrap();
        prepare_db.prepare_agent_task_coding_run(
            &prepare_owner,
            "agent:special:reference-only",
            &prepare_task_id,
            &prepare_attempt_id,
            &prepare_assignee,
            &prepare_fence,
            1,
            &prepare_intent_for_thread,
        )
    });

    let claim_db = Arc::clone(&db);
    let claim_owner = owner.clone();
    let claim_assignee = assignee.clone();
    let claim_task_id = claim_task.clone();
    let claim_attempt_id = claim_attempt.attempt.attempt_id.clone();
    let claim_fence = claim_attempt.attempt_fence.clone();
    let claim_fingerprint = claim_intent.binding_intent_fingerprint.clone();
    let claim_ready = ready_tx.clone();
    let claim_handle = std::thread::spawn(move || {
        claim_ready.send(()).unwrap();
        claim_db.claim_agent_task_coding_run_dispatch(
            &claim_owner,
            &claim_task_id,
            &claim_attempt_id,
            &claim_assignee,
            &claim_fence,
            1,
            &claim_fingerprint,
        )
    });

    ready_rx.recv().unwrap();
    ready_rx.recv().unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let expires_at = wall_now_ms().saturating_add(200);
    guard
        .execute(
            "UPDATE wc_agent_task_attempts
             SET lease_expires_at_unix_ms = ?1
             WHERE attempt_id IN (?2, ?3)",
            params![
                expires_at,
                prepare_attempt.attempt.attempt_id,
                claim_attempt.attempt.attempt_id,
            ],
        )
        .unwrap();
    std::thread::sleep(Duration::from_millis(300));
    drop(guard);

    let prepare_error = prepare_handle.join().unwrap().unwrap_err();
    assert_eq!(prepare_error.code(), "agent_task_attempt_stale");
    let claim_error = claim_handle.join().unwrap().unwrap_err();
    assert_eq!(claim_error.code(), "agent_task_attempt_stale");

    assert_eq!(
        db.conn_for_tests()
            .query_row(
                "SELECT COUNT(*) FROM wc_agent_task_coding_runs WHERE attempt_id = ?1",
                [prepare_attempt.attempt.attempt_id.as_str()],
                |row| row.get::<_, i64>(0),
            )
            .unwrap(),
        0,
        "expired prepare must not create a durable backend binding",
    );
    assert_eq!(
        db.read_agent_task_coding_run_binding(
            &owner,
            &claim_task,
            &claim_attempt.attempt.attempt_id,
        )
        .unwrap()
        .dispatch_state,
        AgentTaskCodingRunDispatchState::Prepared,
        "expired claim must not cross the durable outcome-unknown dispatch fence",
    );
}

#[test]
fn live_lease_mutations_sample_server_time_after_serialization_wait() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("agent-task-serialized-clock.db");
    let db = Arc::new(Database::open(&path).unwrap());
    let owner = principal('e');
    let assignee = agent(&db, &owner, "serialized-clock-agent");

    let heartbeat_task = create_assigned_task(&db, &owner, &assignee, "heartbeat-clock-task");
    let heartbeat_attempt = start(
        &db,
        &owner,
        &heartbeat_task,
        &assignee,
        "heartbeat-clock-start",
        T0 + 15,
    );
    let completion_task = create_assigned_task(&db, &owner, &assignee, "completion-clock-task");
    let completion_attempt = start(
        &db,
        &owner,
        &completion_task,
        &assignee,
        "completion-clock-start",
        T0 + 16,
    );

    // Hold the same Database mutex that production mutations serialize through.
    // Workers announce immediately before entering the public mutation wrapper. The
    // lease is then moved to a point after any pre-lock clock sample but before the
    // mutex is released. A wrapper that sampled time before serialization would
    // incorrectly renew/complete; the production path must sample after it acquires
    // the authoritative transaction.
    let guard = db.conn_for_tests();
    let (ready_tx, ready_rx) = mpsc::channel();

    let heartbeat_db = Arc::clone(&db);
    let heartbeat_owner = owner.clone();
    let heartbeat_assignee = assignee.clone();
    let heartbeat_task_id = heartbeat_task.clone();
    let heartbeat_attempt_id = heartbeat_attempt.attempt.attempt_id.clone();
    let heartbeat_fence = heartbeat_attempt.attempt_fence.clone();
    let heartbeat_ready = ready_tx.clone();
    let heartbeat_handle = std::thread::spawn(move || {
        heartbeat_ready.send(()).unwrap();
        heartbeat_db.heartbeat_agent_task_attempt(
            &heartbeat_owner,
            &heartbeat_task_id,
            &heartbeat_attempt_id,
            &heartbeat_assignee,
            &heartbeat_fence,
            1,
        )
    });

    let completion_db = Arc::clone(&db);
    let completion_owner = owner.clone();
    let completion_assignee = assignee.clone();
    let completion_task_id = completion_task.clone();
    let completion_attempt_id = completion_attempt.attempt.attempt_id.clone();
    let completion_fence = completion_attempt.attempt_fence.clone();
    let completion_ready = ready_tx.clone();
    let completion_handle = std::thread::spawn(move || {
        completion_ready.send(()).unwrap();
        completion_db.complete_agent_task_attempt(
            &completion_owner,
            &completion_task_id,
            &completion_attempt_id,
            &completion_assignee,
            &completion_fence,
            1,
            AgentTaskState::Succeeded,
            Some("late result"),
            None,
            "completion-clock-finish",
        )
    });

    ready_rx.recv().unwrap();
    ready_rx.recv().unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let expires_at = wall_now_ms().saturating_add(200);
    guard
        .execute(
            "UPDATE wc_agent_task_attempts
             SET lease_expires_at_unix_ms = ?1
             WHERE attempt_id IN (?2, ?3)",
            params![
                expires_at,
                heartbeat_attempt.attempt.attempt_id,
                completion_attempt.attempt.attempt_id,
            ],
        )
        .unwrap();
    std::thread::sleep(Duration::from_millis(300));
    drop(guard);

    let heartbeat_error = heartbeat_handle.join().unwrap().unwrap_err();
    assert_eq!(heartbeat_error.code(), "agent_task_attempt_stale");
    let completion_error = completion_handle.join().unwrap().unwrap_err();
    assert_eq!(completion_error.code(), "agent_task_attempt_stale");
}

#[test]
fn exact_start_retry_returns_same_attempt_and_fence_even_after_later_attempt() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-start-replay.db")).unwrap();
    let owner = principal('5');
    let assignee = agent(&db, &owner, "retry-agent");
    let task_id = create_assigned_task(&db, &owner, &assignee, "retry-task");
    let first = start(&db, &owner, &task_id, &assignee, "start-one", T0 + 10);
    assert!(first
        .attempt
        .attempt_id
        .starts_with(AGENT_TASK_ATTEMPT_ID_PREFIX));
    assert!(first
        .attempt_fence
        .starts_with(AGENT_TASK_ATTEMPT_FENCE_PREFIX));
    let direct_replay = start(&db, &owner, &task_id, &assignee, "start-one", T0 + 11);
    assert_eq!(direct_replay.attempt.attempt_id, first.attempt.attempt_id);
    assert_eq!(direct_replay.attempt_fence, first.attempt_fence);
    assert!(direct_replay.replayed);

    let second = start(
        &db,
        &owner,
        &task_id,
        &assignee,
        "start-two",
        first.attempt.lease_expires_at_unix_ms,
    );
    assert_eq!(second.attempt.attempt_number, 2);
    assert_ne!(second.attempt.attempt_id, first.attempt.attempt_id);
    assert_ne!(second.attempt_fence, first.attempt_fence);

    let old_replay = start(
        &db,
        &owner,
        &task_id,
        &assignee,
        "start-one",
        second.attempt.started_at_unix_ms + 1,
    );
    assert_eq!(old_replay.attempt.attempt_id, first.attempt.attempt_id);
    assert_eq!(old_replay.attempt_fence, first.attempt_fence);
    assert_eq!(old_replay.attempt.state, AgentTaskAttemptState::Expired);
    assert_eq!(
        old_replay.task.latest_attempt.unwrap().attempt_id,
        second.attempt.attempt_id
    );
}

#[test]
fn lease_expiry_permanently_fences_old_attempt_and_never_transfers_assignment() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-lease.db")).unwrap();
    let owner = principal('6');
    let agent_a = agent(&db, &owner, "lease-a");
    let agent_b = agent(&db, &owner, "lease-b");
    let task_id = create_assigned_task(&db, &owner, &agent_a, "lease-task");
    let first = start(&db, &owner, &task_id, &agent_a, "lease-start-1", T0 + 20);
    let before_expiry = first.attempt.lease_expires_at_unix_ms - 1;
    let heartbeat = db
        .heartbeat_agent_task_attempt_at(
            &owner,
            &task_id,
            &first.attempt.attempt_id,
            &agent_a,
            &first.attempt_fence,
            first.attempt.attempt_controller_generation,
            before_expiry,
        )
        .unwrap();
    assert!(heartbeat.attempt.lease_active);
    let extended_expiry = heartbeat.attempt.lease_expires_at_unix_ms;
    assert!(extended_expiry > first.attempt.lease_expires_at_unix_ms);

    let stale_heartbeat = db
        .heartbeat_agent_task_attempt_at(
            &owner,
            &task_id,
            &first.attempt.attempt_id,
            &agent_a,
            &first.attempt_fence,
            first.attempt.attempt_controller_generation,
            extended_expiry,
        )
        .unwrap_err();
    assert_eq!(stale_heartbeat.code(), "agent_task_attempt_stale");
    let stale_completion = db
        .complete_agent_task_attempt_at(
            &owner,
            &task_id,
            &first.attempt.attempt_id,
            &agent_a,
            &first.attempt_fence,
            first.attempt.attempt_controller_generation,
            AgentTaskState::Succeeded,
            Some("late"),
            None,
            "late-completion",
            extended_expiry,
        )
        .unwrap_err();
    assert_eq!(stale_completion.code(), "agent_task_attempt_stale");

    let wrong_agent = db
        .start_agent_task_attempt_at(
            &owner,
            &task_id,
            &agent_b,
            "wrong-agent-start",
            extended_expiry + 1,
        )
        .unwrap_err();
    assert_eq!(wrong_agent.code(), "agent_task_assignee_mismatch");

    let second = start(
        &db,
        &owner,
        &task_id,
        &agent_a,
        "lease-start-2",
        extended_expiry + 2,
    );
    assert_eq!(second.attempt.attempt_number, 2);
    assert_ne!(second.attempt_fence, first.attempt_fence);

    let permanently_stale = db
        .heartbeat_agent_task_attempt_at(
            &owner,
            &task_id,
            &first.attempt.attempt_id,
            &agent_a,
            &first.attempt_fence,
            first.attempt.attempt_controller_generation,
            extended_expiry + 3,
        )
        .unwrap_err();
    assert_eq!(permanently_stale.code(), "agent_task_attempt_stale");
}

#[test]
fn explicit_reassignment_after_expiry_changes_only_durable_assignee() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-reassign.db")).unwrap();
    let owner = principal('7');
    let agent_a = agent(&db, &owner, "reassign-a");
    let agent_b = agent(&db, &owner, "reassign-b");
    let task_id = create_assigned_task(&db, &owner, &agent_a, "reassign-task");
    let first = start(&db, &owner, &task_id, &agent_a, "reassign-start-1", T0 + 30);

    let active_reassign = db
        .assign_agent_task_at(
            &owner,
            &task_id,
            &agent_b,
            first.attempt.lease_expires_at_unix_ms - 1,
        )
        .unwrap_err();
    assert_eq!(active_reassign.code(), "agent_task_attempt_active");

    let reassigned = db
        .assign_agent_task_at(
            &owner,
            &task_id,
            &agent_b,
            first.attempt.lease_expires_at_unix_ms,
        )
        .unwrap();
    assert!(reassigned.state_changed);
    assert_eq!(
        reassigned.task.summary.assignee_agent_id.as_deref(),
        Some(agent_b.as_str())
    );
    let second = start(
        &db,
        &owner,
        &task_id,
        &agent_b,
        "reassign-start-2",
        first.attempt.lease_expires_at_unix_ms + 1,
    );
    assert_eq!(second.attempt.assignee_agent_id, agent_b);
    assert_eq!(second.attempt.attempt_number, 2);
}

#[test]
fn controller_generation_fences_replaced_carrier_without_creating_attempt() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-controller.db")).unwrap();
    let owner = principal('8');
    let assignee = agent(&db, &owner, "controller-agent");
    let task_id = create_assigned_task(&db, &owner, &assignee, "controller-task");
    let started = start(
        &db,
        &owner,
        &task_id,
        &assignee,
        "controller-start",
        T0 + 40,
    );
    assert_eq!(started.attempt.attempt_controller_generation, 1);

    let replaced = db
        .replace_agent_task_attempt_controller_at(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            1,
            T0 + 41,
        )
        .unwrap();
    assert_eq!(replaced.attempt_id, started.attempt.attempt_id);
    assert_eq!(replaced.attempt_number, 1);
    assert_eq!(replaced.attempt_controller_generation, 2);

    let stale_generation = db
        .heartbeat_agent_task_attempt_at(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            1,
            T0 + 42,
        )
        .unwrap_err();
    assert_eq!(stale_generation.code(), "agent_task_attempt_stale");
    let stale_completion = db
        .complete_agent_task_attempt_at(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            1,
            AgentTaskState::Succeeded,
            Some("stale controller must not complete"),
            None,
            "stale-controller-completion",
            T0 + 42,
        )
        .unwrap_err();
    assert_eq!(stale_completion.code(), "agent_task_attempt_stale");
    db.heartbeat_agent_task_attempt_at(
        &owner,
        &task_id,
        &started.attempt.attempt_id,
        &assignee,
        &started.attempt_fence,
        2,
        T0 + 42,
    )
    .unwrap();

    let count: i64 = db
        .conn_for_tests()
        .query_row(
            "SELECT COUNT(*) FROM wc_agent_task_attempts WHERE task_id = ?1",
            [task_id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 1);
}

#[test]
fn completion_is_fenced_terminal_and_exactly_replayable() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-completion.db")).unwrap();
    let owner = principal('9');
    let assignee = agent(&db, &owner, "completion-agent");
    let task_id = create_assigned_task(&db, &owner, &assignee, "completion-task");
    let started = start(
        &db,
        &owner,
        &task_id,
        &assignee,
        "completion-start",
        T0 + 50,
    );

    let completed = db
        .complete_agent_task_attempt_at(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            1,
            AgentTaskState::Succeeded,
            Some("done"),
            Some("bounded result"),
            "completion-key",
            T0 + 51,
        )
        .unwrap();
    assert_eq!(completed.task.state, AgentTaskState::Succeeded);
    assert_eq!(completed.attempt.state, AgentTaskAttemptState::Succeeded);
    assert_eq!(completed.attempt.terminal_result.as_deref(), Some("done"));
    assert!(completed.state_changed);

    let replay = db
        .complete_agent_task_attempt_at(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            1,
            AgentTaskState::Succeeded,
            Some("done"),
            Some("bounded result"),
            "completion-key",
            T0 + 99,
        )
        .unwrap();
    assert!(replay.replayed);
    assert!(!replay.state_changed);
    assert_eq!(replay.attempt.attempt_id, completed.attempt.attempt_id);

    let changed = db
        .complete_agent_task_attempt_at(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            1,
            AgentTaskState::Succeeded,
            Some("changed"),
            Some("bounded result"),
            "completion-key",
            T0 + 100,
        )
        .unwrap_err();
    assert_eq!(changed.code(), "communication_idempotency_conflict");

    let terminal_start = db
        .start_agent_task_attempt_at(&owner, &task_id, &assignee, "after-terminal", T0 + 101)
        .unwrap_err();
    assert_eq!(terminal_start.code(), "agent_task_terminal");
}

#[test]
fn restart_preserves_attempt_number_fence_generation_and_replay() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("agent-task-restart.db");
    let owner = principal('a');
    let (task_id, assignee, first_fence, second_attempt_id, second_fence) = {
        let db = Database::open(&path).unwrap();
        let assignee = agent(&db, &owner, "restart-agent");
        let task_id = create_assigned_task(&db, &owner, &assignee, "restart-task");
        let first = start(&db, &owner, &task_id, &assignee, "restart-start-1", T0 + 60);
        let second = start(
            &db,
            &owner,
            &task_id,
            &assignee,
            "restart-start-2",
            first.attempt.lease_expires_at_unix_ms,
        );
        let replaced = db
            .replace_agent_task_attempt_controller_at(
                &owner,
                &task_id,
                &second.attempt.attempt_id,
                &assignee,
                &second.attempt_fence,
                1,
                second.attempt.started_at_unix_ms + 1,
            )
            .unwrap();
        assert_eq!(replaced.attempt_controller_generation, 2);
        (
            task_id,
            assignee,
            first.attempt_fence,
            second.attempt.attempt_id,
            second.attempt_fence,
        )
    };

    let reopened = Database::open(&path).unwrap();
    let task = reopened.read_agent_task(&owner, &task_id).unwrap();
    let latest = task.summary.latest_attempt.unwrap();
    assert_eq!(latest.attempt_id, second_attempt_id);
    assert_eq!(latest.attempt_number, 2);
    assert_eq!(latest.attempt_controller_generation, 2);

    let replay = reopened
        .start_agent_task_attempt_at(&owner, &task_id, &assignee, "restart-start-2", T0 + 61)
        .unwrap();
    assert_eq!(replay.attempt.attempt_id, second_attempt_id);
    assert_eq!(replay.attempt_fence, second_fence);
    assert_eq!(replay.attempt.attempt_controller_generation, 2);
    assert_ne!(replay.attempt_fence, first_fence);
}

#[test]
fn restart_preserves_terminal_replay_and_never_revives_expired_attempts() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("agent-task-restart-terminal.db");
    let owner = principal('1');
    let (
        assignee,
        completed_task_id,
        completed_attempt_id,
        completed_fence,
        expiring_task_id,
        expiring_attempt_id,
        expiring_fence,
        expiring_lease,
    ) = {
        let db = Database::open(&path).unwrap();
        let assignee = agent(&db, &owner, "restart-terminal-agent");

        let completed_task_id =
            create_assigned_task(&db, &owner, &assignee, "restart-terminal-task");
        let completed = start(
            &db,
            &owner,
            &completed_task_id,
            &assignee,
            "restart-terminal-start",
            T0 + 70,
        );
        db.complete_agent_task_attempt_at(
            &owner,
            &completed_task_id,
            &completed.attempt.attempt_id,
            &assignee,
            &completed.attempt_fence,
            1,
            AgentTaskState::Succeeded,
            Some("persisted terminal result"),
            Some("persisted terminal reason"),
            "restart-terminal-completion",
            T0 + 71,
        )
        .unwrap();

        let expiring_task_id =
            create_assigned_task(&db, &owner, &assignee, "restart-expiring-task");
        let expiring = start(
            &db,
            &owner,
            &expiring_task_id,
            &assignee,
            "restart-expiring-start",
            T0 + 80,
        );
        (
            assignee,
            completed_task_id,
            completed.attempt.attempt_id,
            completed.attempt_fence,
            expiring_task_id,
            expiring.attempt.attempt_id,
            expiring.attempt_fence,
            expiring.attempt.lease_expires_at_unix_ms,
        )
    };

    let reopened = Database::open(&path).unwrap();
    let completed = reopened
        .read_agent_task_at(&owner, &completed_task_id, T0 + 100)
        .unwrap();
    let completed_attempt = completed.summary.latest_attempt.unwrap();
    assert_eq!(completed.summary.state, AgentTaskState::Succeeded);
    assert_eq!(completed_attempt.attempt_id, completed_attempt_id);
    assert_eq!(
        completed_attempt.terminal_result.as_deref(),
        Some("persisted terminal result")
    );
    assert_eq!(
        completed_attempt.terminal_reason.as_deref(),
        Some("persisted terminal reason")
    );

    let completion_replay = reopened
        .complete_agent_task_attempt_at(
            &owner,
            &completed_task_id,
            &completed_attempt_id,
            &assignee,
            &completed_fence,
            1,
            AgentTaskState::Succeeded,
            Some("persisted terminal result"),
            Some("persisted terminal reason"),
            "restart-terminal-completion",
            T0 + 101,
        )
        .unwrap();
    assert!(completion_replay.replayed);
    assert!(!completion_replay.state_changed);
    assert_eq!(
        completion_replay.attempt.terminal_result.as_deref(),
        Some("persisted terminal result")
    );

    let expired = reopened
        .read_agent_task_at(&owner, &expiring_task_id, expiring_lease)
        .unwrap();
    assert_eq!(expired.summary.state, AgentTaskState::Ready);
    let expired_attempt = expired.summary.latest_attempt.unwrap();
    assert_eq!(expired_attempt.attempt_id, expiring_attempt_id);
    assert_eq!(expired_attempt.state, AgentTaskAttemptState::Expired);
    assert!(!expired_attempt.lease_active);

    let stale_after_restart = reopened
        .heartbeat_agent_task_attempt_at(
            &owner,
            &expiring_task_id,
            &expiring_attempt_id,
            &assignee,
            &expiring_fence,
            1,
            expiring_lease,
        )
        .unwrap_err();
    assert_eq!(stale_after_restart.code(), "agent_task_attempt_stale");
    let start_replay = reopened
        .start_agent_task_attempt_at(
            &owner,
            &expiring_task_id,
            &assignee,
            "restart-expiring-start",
            expiring_lease + 1,
        )
        .unwrap();
    assert!(start_replay.replayed);
    assert_eq!(start_replay.attempt.attempt_id, expiring_attempt_id);
    assert_eq!(start_replay.attempt_fence, expiring_fence);
    assert_eq!(start_replay.attempt.state, AgentTaskAttemptState::Expired);
}

#[test]
fn endpoint_detach_never_deletes_or_controls_agent_task_attempt_truth() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-endpoint.db")).unwrap();
    let owner = principal('b');
    let assignee = agent(&db, &owner, "endpoint-independent-agent");
    let endpoint = db
        .attach_agent_endpoint(
            &owner,
            NewAgentEndpoint {
                agent_id: assignee.clone(),
                host: "test-host".to_string(),
                client_attachment_id: Some("browser-window".to_string()),
                wake_capable: false,
                idempotency_key: "task-endpoint".to_string(),
            },
        )
        .unwrap()
        .endpoint;
    let task_id = create_assigned_task(&db, &owner, &assignee, "endpoint-task");
    let started = start(&db, &owner, &task_id, &assignee, "endpoint-start", T0 + 70);
    db.detach_agent_endpoint(&owner, &endpoint.endpoint_id)
        .unwrap();

    let task = db.read_agent_task(&owner, &task_id).unwrap();
    let attempt = task.summary.latest_attempt.unwrap();
    assert_eq!(attempt.attempt_id, started.attempt.attempt_id);
    assert_eq!(attempt.attempt_number, 1);
    assert_eq!(attempt.assignee_agent_id, assignee);
}

#[test]
fn source_conversation_is_correlation_only_and_foreign_exact_ids_are_existence_hidden() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-privacy.db")).unwrap();
    let owner = principal('c');
    let foreign = principal('d');
    let assignee = agent(&db, &owner, "privacy-agent");
    let conversation = db
        .create_conversation(
            &owner,
            NewConversation {
                title: Some("source".to_string()),
                agent_ids: vec![assignee.clone()],
                idempotency_key: "source-conversation".to_string(),
            },
        )
        .unwrap();
    let conversation_id = conversation.conversation.conversation.conversation_id;
    let message = db
        .post_conversation_message(
            &owner,
            NewConversationMessage {
                conversation_id: conversation_id.clone(),
                body: "Explicit source message, not an implicit Task.".to_string(),
                author_agent_id: None,
                endpoint_id: None,
                expected_controller_generation: None,
                recipient_agent_ids: Some(Vec::new()),
                reply_to: None,
                idempotency_key: Some("source-message".to_string()),
                wake_reply_id: None,
                reply_operation_index: None,
            },
        )
        .unwrap();
    let message_id = message.message.message_id;
    let mut input = task_input(Some(assignee.clone()), "source-task");
    input.source_conversation_id = Some(conversation_id.clone());
    input.source_message_id = Some(message_id.clone());
    let created = db.create_agent_task_at(&owner, input, T0 + 80).unwrap();
    let task_id = created.task.summary.task_id.clone();
    assert_eq!(
        created.task.summary.source_conversation_id.as_deref(),
        Some(conversation_id.as_str())
    );
    assert_eq!(
        created.task.summary.source_message_id.as_deref(),
        Some(message_id.as_str())
    );
    assert_eq!(
        created.task.instruction,
        "Perform bounded durable work without assuming a window or Endpoint."
    );
    assert_ne!(
        created.task.instruction,
        "Explicit source message, not an implicit Task."
    );

    let owner_page = db.list_agent_tasks(&owner, None, 0, 10).unwrap();
    assert_eq!(owner_page.total_count, 1);
    assert_eq!(owner_page.tasks.len(), 1);
    let foreign_page = db.list_agent_tasks(&foreign, None, 0, 10).unwrap();
    assert_eq!(foreign_page.total_count, 0);
    assert!(foreign_page.tasks.is_empty());

    // Give the foreign principal Conversation participation directly. This is
    // test-only setup proving that communication membership does not become
    // AgentTask authority.
    db.conn_for_tests()
        .execute(
            "INSERT INTO wc_conversation_participants (
                participant_id, conversation_id, participant_kind, agent_id,
                principal_kind, principal_digest, joined_at_unix_ms
             ) VALUES (?1, ?2, 'human', NULL, ?3, ?4, ?5)",
            params![
                format!("wc_participant_{}", "e".repeat(32)),
                conversation_id,
                foreign.kind,
                foreign.digest,
                T0 + 81,
            ],
        )
        .unwrap();
    let foreign_error = db.read_agent_task(&foreign, &task_id).unwrap_err();
    let missing_id = format!("{AGENT_TASK_ID_PREFIX}{}", "f".repeat(16));
    let missing_error = db.read_agent_task(&foreign, &missing_id).unwrap_err();
    assert_eq!(foreign_error.code(), "agent_task_not_found");
    assert_eq!(foreign_error.code(), missing_error.code());
    assert_eq!(foreign_error.message(), missing_error.message());

    let started = start(&db, &owner, &task_id, &assignee, "privacy-start", T0 + 82);
    let foreign_attempt = db
        .heartbeat_agent_task_attempt_at(
            &foreign,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            1,
            T0 + 83,
        )
        .unwrap_err();
    assert_eq!(foreign_attempt.code(), "agent_task_not_found");
}

#[test]
fn random_fence_and_stale_controller_generation_fail_closed() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-fence.db")).unwrap();
    let owner = principal('e');
    let assignee = agent(&db, &owner, "fence-agent");
    let task_id = create_assigned_task(&db, &owner, &assignee, "fence-task");
    let started = start(&db, &owner, &task_id, &assignee, "fence-start", T0 + 90);
    let random_fence = format!(
        "{AGENT_TASK_ATTEMPT_FENCE_PREFIX}{}",
        webcodex_core::compact::encode([0x00; 16])
    );
    let fence_error = db
        .heartbeat_agent_task_attempt_at(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &random_fence,
            1,
            T0 + 91,
        )
        .unwrap_err();
    assert_eq!(fence_error.code(), "agent_task_attempt_stale");

    let generation_error = db
        .heartbeat_agent_task_attempt_at(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            2,
            T0 + 91,
        )
        .unwrap_err();
    assert_eq!(generation_error.code(), "agent_task_attempt_stale");
}

#[test]
fn replay_record_and_effect_commit_atomically_for_create_start_and_completion() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-atomicity.db")).unwrap();
    let owner = principal('f');
    let assignee = agent(&db, &owner, "atomic-agent");

    db.conn_for_tests()
        .execute_batch(
            "CREATE TRIGGER fail_task_create_replay
             BEFORE INSERT ON wc_communication_idempotency
             WHEN NEW.operation = 'create_agent_task'
             BEGIN SELECT RAISE(ABORT, 'forced task create replay failure'); END;",
        )
        .unwrap();
    let failed_create = db
        .create_agent_task_at(
            &owner,
            task_input(Some(assignee.clone()), "atomic-create"),
            T0 + 100,
        )
        .unwrap_err();
    assert_eq!(failed_create.code(), "communication_store_unavailable");
    assert_eq!(
        db.conn_for_tests()
            .query_row("SELECT COUNT(*) FROM wc_agent_tasks", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    db.conn_for_tests()
        .execute_batch("DROP TRIGGER fail_task_create_replay;")
        .unwrap();

    let task_id = create_assigned_task(&db, &owner, &assignee, "atomic-task");
    db.conn_for_tests()
        .execute_batch(
            "CREATE TRIGGER fail_task_start_replay
             BEFORE INSERT ON wc_communication_idempotency
             WHEN NEW.operation = 'start_agent_task_attempt'
             BEGIN SELECT RAISE(ABORT, 'forced task start replay failure'); END;",
        )
        .unwrap();
    let failed_start = db
        .start_agent_task_attempt_at(&owner, &task_id, &assignee, "atomic-start", T0 + 101)
        .unwrap_err();
    assert_eq!(failed_start.code(), "communication_store_unavailable");
    assert_eq!(
        db.conn_for_tests()
            .query_row(
                "SELECT COUNT(*) FROM wc_agent_task_attempts WHERE task_id = ?1",
                [task_id.as_str()],
                |row| row.get::<_, i64>(0),
            )
            .unwrap(),
        0
    );
    assert_eq!(
        db.read_agent_task(&owner, &task_id).unwrap().summary.state,
        AgentTaskState::Ready
    );
    db.conn_for_tests()
        .execute_batch("DROP TRIGGER fail_task_start_replay;")
        .unwrap();

    let started = start(&db, &owner, &task_id, &assignee, "atomic-start", T0 + 102);
    db.conn_for_tests()
        .execute_batch(
            "CREATE TRIGGER fail_task_completion_replay
             BEFORE INSERT ON wc_communication_idempotency
             WHEN NEW.operation = 'complete_agent_task_attempt'
             BEGIN SELECT RAISE(ABORT, 'forced task completion replay failure'); END;",
        )
        .unwrap();
    let failed_completion = db
        .complete_agent_task_attempt_at(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            1,
            AgentTaskState::Succeeded,
            Some("would have completed"),
            None,
            "atomic-completion",
            T0 + 103,
        )
        .unwrap_err();
    assert_eq!(failed_completion.code(), "communication_store_unavailable");
    let still_active = db.read_agent_task_at(&owner, &task_id, T0 + 103).unwrap();
    assert_eq!(still_active.summary.state, AgentTaskState::Active);
    assert_eq!(
        still_active.summary.latest_attempt.unwrap().state,
        AgentTaskAttemptState::Active
    );
    db.conn_for_tests()
        .execute_batch("DROP TRIGGER fail_task_completion_replay;")
        .unwrap();
    db.complete_agent_task_attempt_at(
        &owner,
        &task_id,
        &started.attempt.attempt_id,
        &assignee,
        &started.attempt_fence,
        1,
        AgentTaskState::Succeeded,
        Some("committed"),
        None,
        "atomic-completion",
        T0 + 104,
    )
    .unwrap();
}

#[test]
fn pinned_endpoint_schema_migration_preserves_generic_execution_and_replay() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("pre-pin-execution.db");
    let owner = principal('c');
    let db = Database::open(&path).unwrap();
    let assignee = agent(&db, &owner, "pre-pin-agent");
    let task_id = create_assigned_task(&db, &owner, &assignee, "pre-pin-task");
    let started = start(
        &db,
        &owner,
        &task_id,
        &assignee,
        "pre-pin-attempt",
        wall_now_ms(),
    );
    let execution = db
        .start_agent_task_endpoint_continuation(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            started.attempt.attempt_controller_generation,
        )
        .unwrap();
    // Reconstruct the previously published Endpoint execution table shape.
    db.conn_for_tests().execute_batch(
        "ALTER TABLE wc_agent_task_endpoint_executions DROP COLUMN pinned_endpoint_controller_generation;
         ALTER TABLE wc_agent_task_endpoint_executions DROP COLUMN pinned_endpoint_id;",
    ).unwrap();
    drop(db);
    for _ in 0..2 {
        let reopened = Database::open(&path).unwrap();
        let replay = reopened
            .start_agent_task_endpoint_continuation(
                &owner,
                &task_id,
                &started.attempt.attempt_id,
                &assignee,
                &started.attempt_fence,
                started.attempt.attempt_controller_generation,
            )
            .unwrap();
        assert!(replay.replayed);
        assert_eq!(replay.execution.wake_id, execution.execution.wake_id);
        let pin: (Option<String>, Option<i64>) = reopened
            .conn_for_tests()
            .query_row(
                "SELECT pinned_endpoint_id, pinned_endpoint_controller_generation
             FROM wc_agent_task_endpoint_executions WHERE wake_id = ?1",
                params![execution.execution.wake_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(pin, (None, None));
    }
}

#[test]
fn pinned_endpoint_continuation_survives_restart_and_never_retargets_after_carrier_loss() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("pinned-endpoint.db");
    let owner = principal('a');
    let db = Database::open(&path).unwrap();
    let assignee = agent(&db, &owner, "pinned-endpoint-agent");
    let endpoint = attach_wake_endpoint(
        &db,
        &owner,
        &assignee,
        "selected-chat",
        Some("selected-window"),
        "pinned-endpoint",
    );
    let task_id = create_assigned_task(&db, &owner, &assignee, "pinned-task");
    let started = start(
        &db,
        &owner,
        &task_id,
        &assignee,
        "pinned-attempt",
        wall_now_ms(),
    );
    let dispatch = |db: &Database, endpoint_id: &str, generation: i64| {
        db.start_agent_task_endpoint_continuation_pinned(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            started.attempt.attempt_controller_generation,
            endpoint_id,
            generation,
        )
    };
    let execution = dispatch(&db, &endpoint.endpoint_id, endpoint.controller_generation).unwrap();
    let wake_id = execution.execution.wake_id;
    assert!(!execution.replayed);
    assert!(
        dispatch(&db, &endpoint.endpoint_id, endpoint.controller_generation)
            .unwrap()
            .replayed
    );
    assert_eq!(
        dispatch(
            &db,
            &endpoint.endpoint_id,
            endpoint.controller_generation + 1
        )
        .unwrap_err()
        .code(),
        "agent_task_endpoint_execution_binding_conflict"
    );
    assert_eq!(
        db.start_agent_task_endpoint_continuation(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            started.attempt.attempt_controller_generation,
        )
        .unwrap_err()
        .code(),
        "agent_task_endpoint_execution_binding_conflict",
        "a generic replay cannot remove the selected execution target"
    );
    drop(db);

    let db = Database::open(&path).unwrap();
    assert!(
        dispatch(&db, &endpoint.endpoint_id, endpoint.controller_generation)
            .unwrap()
            .replayed
    );
    let claim = db
        .claim_next_agent_wake(
            &owner,
            &assignee,
            &endpoint.endpoint_id,
            endpoint.controller_generation,
            "pinned_test",
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        claim.wake.wake_id, wake_id,
        "the exact selected route remains usable after restart"
    );
    db.set_agent_endpoint_wake_capability(
        &owner,
        &assignee,
        &endpoint.endpoint_id,
        endpoint.controller_generation,
        false,
    )
    .unwrap();
    let replacement = attach_wake_endpoint(
        &db,
        &owner,
        &assignee,
        "another-chat",
        Some("another-window"),
        "replacement-endpoint",
    );
    drop(db);

    let db = Database::open(&path).unwrap();
    assert!(db
        .claim_next_agent_wake(
            &owner,
            &assignee,
            &replacement.endpoint_id,
            replacement.controller_generation,
            "pinned_test",
        )
        .unwrap()
        .is_none());
    assert_eq!(
        db.agent_wake(&wake_id).unwrap().unwrap().state,
        AgentWakeState::Retired
    );
    let pin: (String, i64) = db
        .conn_for_tests()
        .query_row(
            "SELECT pinned_endpoint_id, pinned_endpoint_controller_generation
         FROM wc_agent_task_endpoint_executions WHERE wake_id = ?1",
            params![wake_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        pin,
        (endpoint.endpoint_id.clone(), endpoint.controller_generation),
        "mutable carrier cleanup must preserve the immutable submission target"
    );
    assert_eq!(
        dispatch(&db, &endpoint.endpoint_id, endpoint.controller_generation)
            .unwrap()
            .execution
            .wake_state,
        AgentWakeState::Retired,
        "exact replay observes retirement without starting new work"
    );
}

#[test]
fn pinned_endpoint_pending_takeover_retires_and_stale_start_creates_no_wake() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("pinned-pending.db")).unwrap();
    let owner = principal('b');
    let assignee = agent(&db, &owner, "pinned-pending-agent");
    let endpoint = attach_wake_endpoint(
        &db,
        &owner,
        &assignee,
        "selected-chat",
        None,
        "selected-route",
    );
    let task_id = create_assigned_task(&db, &owner, &assignee, "pinned-pending-task");
    let started = start(
        &db,
        &owner,
        &task_id,
        &assignee,
        "pinned-pending-attempt",
        wall_now_ms(),
    );
    let execution = db
        .start_agent_task_endpoint_continuation_pinned(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            started.attempt.attempt_controller_generation,
            &endpoint.endpoint_id,
            endpoint.controller_generation,
        )
        .unwrap();
    let replacement = attach_wake_endpoint(
        &db,
        &owner,
        &assignee,
        "replacement-chat",
        None,
        "replaced-route",
    );
    assert!(db
        .claim_next_agent_wake(
            &owner,
            &assignee,
            &replacement.endpoint_id,
            replacement.controller_generation,
            "pinned_test",
        )
        .unwrap()
        .is_none());
    assert_eq!(
        db.agent_wake(&execution.execution.wake_id)
            .unwrap()
            .unwrap()
            .state,
        AgentWakeState::Retired
    );

    let stale_task = create_assigned_task(&db, &owner, &assignee, "pinned-stale-task");
    let stale_attempt = start(
        &db,
        &owner,
        &stale_task,
        &assignee,
        "pinned-stale-attempt",
        wall_now_ms(),
    );
    assert_eq!(
        db.start_agent_task_endpoint_continuation_pinned(
            &owner,
            &stale_task,
            &stale_attempt.attempt.attempt_id,
            &assignee,
            &stale_attempt.attempt_fence,
            stale_attempt.attempt.attempt_controller_generation,
            &endpoint.endpoint_id,
            endpoint.controller_generation,
        )
        .unwrap_err()
        .code(),
        "endpoint_expired"
    );
    assert!(
        !db.read_agent_task(&owner, &stale_task)
            .unwrap()
            .summary
            .execution_bound
    );
}

#[test]
fn endpoint_continuation_start_is_endpoint_independent_replay_safe_and_payload_free() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-endpoint-start.db")).unwrap();
    let owner = principal('e');
    let assignee = agent(&db, &owner, "endpoint-start-agent");
    let task_id = create_assigned_task(&db, &owner, &assignee, "endpoint-start-task");
    let now = wall_now_ms();
    let started = start(
        &db,
        &owner,
        &task_id,
        &assignee,
        "endpoint-start-attempt",
        now,
    );
    let before_messages: i64 = db
        .conn_for_tests()
        .query_row("SELECT COUNT(*) FROM wc_conversation_messages", [], |row| {
            row.get(0)
        })
        .unwrap();
    let before_deliveries: i64 = db
        .conn_for_tests()
        .query_row("SELECT COUNT(*) FROM wc_agent_deliveries", [], |row| {
            row.get(0)
        })
        .unwrap();

    let first = db
        .start_agent_task_endpoint_continuation_at(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            started.attempt.attempt_controller_generation,
            now + 1,
        )
        .unwrap();
    assert!(first.state_changed);
    assert!(!first.replayed);
    assert_eq!(first.execution.wake_state, AgentWakeState::Pending);
    assert_eq!(first.execution.endpoint_id, None);
    assert_eq!(first.execution.endpoint_controller_generation, None);
    let projected = db.read_agent_task(&owner, &task_id).unwrap();
    assert!(projected.summary.execution_bound);
    assert_eq!(
        projected.summary.execution_kind,
        Some(AgentTaskExecutionKind::AgentEndpoint)
    );
    assert_eq!(
        projected.summary.execution_status,
        Some(AgentTaskExecutionStatus::NotStarted)
    );
    assert_eq!(
        projected.summary.recovery_kind,
        AgentTaskExecutionRecoveryKind::None
    );
    assert_eq!(
        db.conn_for_tests()
            .query_row("SELECT COUNT(*) FROM wc_conversation_messages", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap(),
        before_messages,
        "Task-origin execution must not synthesize a Conversation Message",
    );
    assert_eq!(
        db.conn_for_tests()
            .query_row("SELECT COUNT(*) FROM wc_agent_deliveries", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        before_deliveries,
        "Task-origin execution must not synthesize an Inbox Delivery",
    );

    let replay = db
        .start_agent_task_endpoint_continuation_at(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            started.attempt.attempt_controller_generation,
            now + 2,
        )
        .unwrap();
    assert!(replay.replayed);
    assert!(!replay.state_changed);
    assert_eq!(replay.execution.wake_id, first.execution.wake_id);

    let endpoint = attach_wake_endpoint(
        &db,
        &owner,
        &assignee,
        "task-host",
        Some("task-host-view"),
        "task-host-endpoint",
    );
    let claim = db
        .claim_next_agent_wake(
            &owner,
            &assignee,
            &endpoint.endpoint_id,
            endpoint.controller_generation,
            "task_host_adapter",
        )
        .unwrap()
        .unwrap();
    assert_eq!(claim.wake.wake_id, first.execution.wake_id);
    assert_eq!(claim.wake.trigger_kind, "agent_task_attempt");
    assert_eq!(claim.wake.latest_conversation_id, None);
    assert_eq!(claim.wake.queued_delivery_count_snapshot, None);

    let task_after_claim = db.read_agent_task(&owner, &task_id).unwrap();
    let attempt_after_claim = task_after_claim.summary.latest_attempt.unwrap();
    assert_eq!(attempt_after_claim.attempt_controller_generation, 2);

    let replay_after_claim = db
        .start_agent_task_endpoint_continuation_at(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            1,
            now + 3,
        )
        .unwrap();
    assert!(replay_after_claim.replayed);
    assert_eq!(
        replay_after_claim.execution.wake_state,
        AgentWakeState::Claimed
    );
    assert_eq!(
        replay_after_claim.execution.endpoint_id.as_deref(),
        Some(endpoint.endpoint_id.as_str())
    );
    assert_eq!(
        db.conn_for_tests()
            .query_row(
                "SELECT COUNT(*) FROM wc_agent_wakes WHERE source_task_attempt_id = ?1",
                [started.attempt.attempt_id.as_str()],
                |row| row.get::<_, i64>(0),
            )
            .unwrap(),
        1,
        "exact start replay must never mint a second Task Wake",
    );
    let prepared = db
        .prepare_agent_wake_dispatch(
            &owner,
            &assignee,
            &endpoint.endpoint_id,
            endpoint.controller_generation,
            &claim.wake.wake_id,
            &claim.attempt.attempt_id,
            &claim.claim_fence,
            &claim.consume_token,
        )
        .unwrap();
    let hint = &prepared.envelope.resume_hint;
    for field in [
        "agent_id=",
        "endpoint_id=",
        "controller_generation=",
        "wake_id=",
        "consume_token=",
        "task_id=",
        "attempt_id=",
        "attempt_fence=",
        "attempt_controller_generation=",
    ] {
        assert!(
            hint.contains(field),
            "missing exact continuation field {field}"
        );
    }
    let bootstrap_pos = hint
        .find("bootstrap_agent_conversation")
        .expect("Task continuation must bootstrap the exact Wake");
    let consume_pos = hint
        .find("consume_agent_wake")
        .expect("Task continuation must consume the exact Wake promptly");
    let read_pos = hint
        .find("read_agent_task")
        .expect("Task continuation must read authoritative Task state after takeover");
    assert!(bootstrap_pos < consume_pos && consume_pos < read_pos);
    for required_semantic in [
        "5-minute protected Goal lease; unprotected 30 minutes",
        "still current",
        "same assignee/fence/generation",
        "complete_agent_task_attempt",
        "before final reply MUST",
        "checkpoint_goal(handoff_attempt_ref=attempt_ref from read_agent_task)",
        "Require successful atomic handoff",
        "No final reply instead of handoff",
        "reuse the existing Agent Continuation card for later Wakes",
        "never present per Wake",
        "Present only for initial setup or when no live View exists",
        "use current ref",
        "Never rotate blindly",
        "heartbeat_agent_task_attempt",
        "active-turn proof",
    ] {
        assert!(
            hint.contains(required_semantic),
            "missing required continuation semantic: {required_semantic}"
        );
    }
    for removed_prose in [
        "First call heartbeat_agent_task_attempt",
        "short stale/fence preflight",
        "Never infer or retarget",
        "Agent/Conversation authority grants",
        "Endpoint lease and TaskAttempt lease remain independent",
    ] {
        assert!(
            !hint.contains(removed_prose),
            "duplicated authority prose returned: {removed_prose}"
        );
    }
    assert!(
        hint.chars().count() <= 1_280,
        "Task resume hint too long: {}",
        hint.chars().count()
    );
    assert!(!hint.contains("Durable work"));
    assert!(!hint.contains("Perform bounded durable work without assuming a window or Endpoint."));
}

#[test]
fn endpoint_dispatch_outcomes_grant_bounded_one_shot_scheduling_grace() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-dispatch-grace.db")).unwrap();
    let owner = principal('7');
    let started_at = wall_now_ms();

    let accepted = prepared_endpoint_takeover_fixture(&db, &owner, "dispatch-accepted", started_at);
    let accepted_at = started_at + 10;
    db.complete_agent_wake_delivery_at(
        &owner,
        &accepted.assignee,
        &accepted.endpoint_id,
        accepted.endpoint_controller_generation,
        &accepted.wake_id,
        &accepted.wake_attempt_id,
        &accepted.wake_claim_fence,
        accepted_at,
    )
    .unwrap();
    let accepted_grace = accepted.dispatch_grace_expires_at_unix_ms;
    assert_eq!(
        attempt_lease_expires_at(&db, &accepted.task_attempt_id),
        accepted_grace,
        "accepted Host dispatch grants scheduling grace, not the 30-minute active-turn reservation"
    );
    db.complete_agent_wake_delivery_at(
        &owner,
        &accepted.assignee,
        &accepted.endpoint_id,
        accepted.endpoint_controller_generation,
        &accepted.wake_id,
        &accepted.wake_attempt_id,
        &accepted.wake_claim_fence,
        accepted_at + 120_000,
    )
    .unwrap();
    assert_eq!(
        attempt_lease_expires_at(&db, &accepted.task_attempt_id),
        accepted_grace,
        "dispatch ACK replay must not slide scheduling grace"
    );

    let unknown =
        prepared_endpoint_takeover_fixture(&db, &owner, "dispatch-unknown", started_at + 1_000);
    let unknown_at = started_at + 1_010;
    db.mark_agent_wake_delivery_unknown_at(
        &owner,
        &unknown.assignee,
        &unknown.endpoint_id,
        unknown.endpoint_controller_generation,
        &unknown.wake_id,
        &unknown.wake_attempt_id,
        &unknown.wake_claim_fence,
        unknown_at,
    )
    .unwrap();
    let unknown_grace = unknown.dispatch_grace_expires_at_unix_ms;
    assert_eq!(
        attempt_lease_expires_at(&db, &unknown.task_attempt_id),
        unknown_grace,
        "delivery_unknown receives the same bounded one-shot scheduling grace"
    );
    db.mark_agent_wake_delivery_unknown_at(
        &owner,
        &unknown.assignee,
        &unknown.endpoint_id,
        unknown.endpoint_controller_generation,
        &unknown.wake_id,
        &unknown.wake_attempt_id,
        &unknown.wake_claim_fence,
        unknown_at + 60_000,
    )
    .unwrap();
    db.complete_agent_wake_delivery_at(
        &owner,
        &unknown.assignee,
        &unknown.endpoint_id,
        unknown.endpoint_controller_generation,
        &unknown.wake_id,
        &unknown.wake_attempt_id,
        &unknown.wake_claim_fence,
        unknown_at + 120_000,
    )
    .unwrap();
    assert_eq!(
        attempt_lease_expires_at(&db, &unknown.task_attempt_id),
        unknown_grace,
        "delivery outcome replay/reconciliation must never slide the first scheduling reservation"
    );
}

#[test]
fn prepared_task_wake_host_binding_loss_gets_one_shot_dispatch_grace() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-binding-loss-grace.db")).unwrap();
    let owner = principal('6');
    let started_at = wall_now_ms();
    let fixture = prepared_endpoint_takeover_fixture(&db, &owner, "binding-loss", started_at);
    let recovery_at = started_at + 10;

    {
        let mut conn = db.conn_for_tests();
        let transaction = conn.transaction().unwrap();
        super::agent_wake::reconcile_wakes_for_endpoint_loss(
            &transaction,
            &fixture.assignee,
            &fixture.endpoint_id,
            fixture.endpoint_controller_generation,
            recovery_at,
            EndpointLossKind::BindingLost,
        )
        .unwrap();
        transaction.commit().unwrap();
    }
    assert_eq!(
        db.agent_wake(&fixture.wake_id).unwrap().unwrap().state,
        AgentWakeState::DeliveryUnknown
    );
    let grace_expiry = fixture.dispatch_grace_expires_at_unix_ms;
    assert_eq!(
        attempt_lease_expires_at(&db, &fixture.task_attempt_id),
        grace_expiry,
        "same-generation Host binding loss records dispatch uncertainty and the bounded scheduling grace"
    );
    assert_eq!(
        db.read_agent_task(&owner, &fixture.task_id)
            .unwrap()
            .summary
            .latest_attempt
            .unwrap()
            .attempt_controller_generation,
        fixture.task_attempt_controller_generation,
        "process-local Host binding loss must not fabricate a controller-generation replacement"
    );

    {
        let mut conn = db.conn_for_tests();
        let transaction = conn.transaction().unwrap();
        super::agent_wake::reconcile_wakes_for_endpoint_loss(
            &transaction,
            &fixture.assignee,
            &fixture.endpoint_id,
            fixture.endpoint_controller_generation,
            recovery_at + 60_000,
            EndpointLossKind::BindingLost,
        )
        .unwrap();
        transaction.commit().unwrap();
    }
    assert_eq!(
        attempt_lease_expires_at(&db, &fixture.task_attempt_id),
        grace_expiry,
        "recovery replay must not slide scheduling grace"
    );
    let consume_at = recovery_at + 60_001;
    let consumed = db
        .consume_agent_wake_at(
            &owner,
            &fixture.assignee,
            &fixture.endpoint_id,
            fixture.endpoint_controller_generation,
            &fixture.wake_id,
            &fixture.consume_token,
            consume_at,
        )
        .unwrap();
    assert!(consumed.state_changed);
    assert_eq!(
        attempt_lease_expires_at(&db, &fixture.task_attempt_id),
        consume_at + AGENT_TASK_ENDPOINT_TAKEOVER_LEASE_MS,
        "exact consume after same-generation Host binding loss remains the active-turn takeover boundary"
    );
}

#[test]
fn server_takeover_preserves_prepared_task_dispatch_uncertainty_with_bounded_grace() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-server-takeover-grace.db")).unwrap();
    let owner = principal('5');
    let started_at = wall_now_ms();
    let fixture = prepared_endpoint_takeover_fixture(&db, &owner, "server-takeover", started_at);
    let recovery_at = started_at + 10;
    let ownership = ServerInstanceGuard::acquire(&db).unwrap();

    db.recover_agent_wakes_for_server_takeover(&ownership, recovery_at)
        .unwrap();
    assert_eq!(
        db.agent_wake(&fixture.wake_id).unwrap().unwrap().state,
        AgentWakeState::DeliveryUnknown
    );
    let grace_expiry = fixture.dispatch_grace_expires_at_unix_ms;
    assert_eq!(
        attempt_lease_expires_at(&db, &fixture.task_attempt_id),
        grace_expiry,
        "Server takeover restores durable dispatch uncertainty without inventing active-turn liveness"
    );
    assert_eq!(
        db.read_agent_task(&owner, &fixture.task_id)
            .unwrap()
            .summary
            .latest_attempt
            .unwrap()
            .attempt_controller_generation,
        fixture.task_attempt_controller_generation
    );

    db.recover_agent_wakes_for_server_takeover(&ownership, recovery_at + 60_000)
        .unwrap();
    assert_eq!(
        attempt_lease_expires_at(&db, &fixture.task_attempt_id),
        grace_expiry,
        "Server takeover replay must not slide scheduling grace"
    );
    let consume_at = recovery_at + 60_001;
    let consumed = db
        .consume_agent_wake_at(
            &owner,
            &fixture.assignee,
            &fixture.endpoint_id,
            fixture.endpoint_controller_generation,
            &fixture.wake_id,
            &fixture.consume_token,
            consume_at,
        )
        .unwrap();
    assert!(consumed.state_changed);
    assert_eq!(
        attempt_lease_expires_at(&db, &fixture.task_attempt_id),
        consume_at + AGENT_TASK_ENDPOINT_TAKEOVER_LEASE_MS,
        "exact consume after Server takeover uses durable post-fence binding truth, not reconstructed liveness"
    );
}

#[test]
fn endpoint_dispatch_grace_fails_closed_for_expired_or_wrong_exact_binding() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-dispatch-grace-fences.db")).unwrap();
    let owner = principal('8');
    let started_at = wall_now_ms();
    let fixture = prepared_endpoint_takeover_fixture(&db, &owner, "dispatch-fence", started_at);
    let pre_dispatch_lease = fixture.dispatch_grace_expires_at_unix_ms;

    for (endpoint_id, generation, wake_id) in [
        (
            "wc_endpoint_0000000000000000",
            fixture.endpoint_controller_generation,
            fixture.wake_id.as_str(),
        ),
        (
            fixture.endpoint_id.as_str(),
            fixture.endpoint_controller_generation + 1,
            fixture.wake_id.as_str(),
        ),
        (
            fixture.endpoint_id.as_str(),
            fixture.endpoint_controller_generation,
            "wc_wake_0000000000000000",
        ),
    ] {
        assert!(db
            .complete_agent_wake_delivery_at(
                &owner,
                &fixture.assignee,
                endpoint_id,
                generation,
                wake_id,
                &fixture.wake_attempt_id,
                &fixture.wake_claim_fence,
                started_at + 20,
            )
            .is_err());
        assert_eq!(
            attempt_lease_expires_at(&db, &fixture.task_attempt_id),
            pre_dispatch_lease,
            "wrong Endpoint/generation/Wake must fail closed without extending the Attempt"
        );
    }

    let successor = start(
        &db,
        &owner,
        &fixture.task_id,
        &fixture.assignee,
        "dispatch-fence-successor",
        pre_dispatch_lease + 1,
    );
    assert_eq!(successor.attempt.attempt_number, 2);
    db.complete_agent_wake_delivery_at(
        &owner,
        &fixture.assignee,
        &fixture.endpoint_id,
        fixture.endpoint_controller_generation,
        &fixture.wake_id,
        &fixture.wake_attempt_id,
        &fixture.wake_claim_fence,
        pre_dispatch_lease + 2,
    )
    .unwrap();
    assert_eq!(
        attempt_lease_expires_at(&db, &fixture.task_attempt_id),
        pre_dispatch_lease,
        "expired and superseded Attempt must not be revived when a post-fence dispatch outcome arrives"
    );
}

#[test]
fn endpoint_dispatch_grace_expiry_requires_explicit_new_attempt() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-dispatch-grace-expiry.db")).unwrap();
    let owner = principal('9');
    let started_at = wall_now_ms();
    let fixture = dispatched_endpoint_takeover_fixture(&db, &owner, "dispatch-expiry", started_at);
    let grace_expiry = fixture.dispatch_grace_expires_at_unix_ms;

    let consumed = db
        .consume_agent_wake_at(
            &owner,
            &fixture.assignee,
            &fixture.endpoint_id,
            fixture.endpoint_controller_generation,
            &fixture.wake_id,
            &fixture.consume_token,
            grace_expiry,
        )
        .unwrap();
    assert!(consumed.state_changed);
    assert_eq!(
        attempt_lease_expires_at(&db, &fixture.task_attempt_id),
        grace_expiry,
        "consume at/after grace expiry may ACK the Wake but cannot revive or promote the Attempt"
    );
    let successor = start(
        &db,
        &owner,
        &fixture.task_id,
        &fixture.assignee,
        "dispatch-expiry-successor",
        grace_expiry + 1,
    );
    assert_eq!(successor.attempt.attempt_number, 2);
}

#[test]
fn final_goal_checkpoint_atomically_yields_and_replays_after_reopen() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("goal-final-checkpoint.db");
    let db = Database::open(&path).unwrap();
    let owner = principal('3');
    let fixture = dispatched_endpoint_takeover_fixture(&db, &owner, "final-checkpoint", wall_now_ms());
    let goal = db.create_goal(&owner, NewGoal {
        title: "Continue Goal".into(), objective: "Resume after checkpoint".into(),
        controller_agent_id: Some(fixture.assignee.clone()),
        completion_conditions: vec![], steps: vec![],
        idempotency_key: "final-goal".into(),
    }).unwrap().goal.summary.goal_id;
    let linked = db.associate_goal_agent_task(&owner, &goal, &fixture.task_id, "final-link").unwrap();
    let revision = linked.goal.summary.revision;
    let reference = db.get_or_create_agent_task_attempt_reference(&owner, &fixture.task_id,
        &fixture.task_attempt_id, &fixture.assignee, &fixture.task_attempt_fence,
        fixture.task_attempt_controller_generation, wall_now_ms()).unwrap();
    let checkpoint = crate::GoalCheckpoint { completed_step_ids: vec![], current_step_id: None,
        summary: "Durable recovery point".into() };
    let close = |db: &Database, rev, key| db.checkpoint_goal_and_handoff(
        &owner, &goal, rev, checkpoint.clone(), key, &reference, true);

    // A delivered but not consumed Wake cannot yield.
    assert_eq!(close(&db, revision, "close").unwrap_err().code(), "agent_task_handoff_not_consumed");
    assert_eq!(db.read_goal(&owner, &goal).unwrap().summary.revision, revision);
    db.consume_agent_wake(&owner, &fixture.assignee, &fixture.endpoint_id,
        fixture.endpoint_controller_generation, &fixture.wake_id, &fixture.consume_token).unwrap();
    // A controller cannot yield separately and bypass the mandatory atomic
    // checkpoint, even with a valid consumed Attempt and live fence.
    let bypass = db.handoff_agent_task_endpoint_continuation(
        &owner, &fixture.task_id, &fixture.task_attempt_id, &fixture.assignee,
        &fixture.task_attempt_fence, fixture.task_attempt_controller_generation,
    ).unwrap_err();
    assert_eq!(bypass.code(), "goal_handoff_checkpoint_required");
    assert_eq!(db.read_goal(&owner, &goal).unwrap().summary.revision, revision);
    assert_eq!(db.read_agent_task(&owner, &fixture.task_id).unwrap().summary.latest_attempt.unwrap().attempt_id,
        fixture.task_attempt_id);
    assert_eq!(db.conn_for_tests().query_row("SELECT count(*) FROM wc_agent_task_attempts WHERE task_id=?1",
        [&fixture.task_id], |r| r.get::<_, i64>(0)).unwrap(), 1);
    let foreign_goal = db.create_goal(&owner, NewGoal {
        title: "Unrelated".into(), objective: "Not this task".into(),
        controller_agent_id: Some(fixture.assignee.clone()), completion_conditions: vec![], steps: vec![],
        idempotency_key: "unrelated-final-goal".into(),
    }).unwrap().goal;
    assert_eq!(db.checkpoint_goal_and_handoff(&owner, &foreign_goal.summary.goal_id,
        foreign_goal.summary.revision, checkpoint.clone(), "foreign-close", &reference, true)
        .unwrap_err().code(), "goal_handoff_mismatch");
    assert_eq!(close(&db, revision + 1, "wrong-revision").unwrap_err().code(), "goal_revision_changed");

    assert_eq!(db.checkpoint_goal_and_handoff(&owner, &goal, revision,
        checkpoint.clone(), "busy-close", &reference, false).unwrap_err().code(), "goal_handoff_jobs_active");
    assert_eq!(db.read_goal(&owner, &goal).unwrap().summary.revision, revision);
    // A failure AFTER successor insertion must roll back both the checkpoint
    // and successor, including the predecessor fence and keyed replay row.
    db.conn_for_tests().execute_batch("CREATE TRIGGER reject_goal_checkpoint BEFORE UPDATE OF plan_json ON wc_goals
        BEGIN SELECT RAISE(ABORT, 'injected checkpoint commit failure'); END;").unwrap();
    assert!(close(&db, revision, "close").is_err());
    assert_eq!(db.read_goal(&owner, &goal).unwrap().summary.revision, revision);
    assert_eq!(db.read_agent_task(&owner, &fixture.task_id).unwrap().summary.latest_attempt.unwrap().attempt_id,
        fixture.task_attempt_id);
    assert_eq!(db.conn_for_tests().query_row("SELECT count(*) FROM wc_agent_task_attempts WHERE task_id=?1",
        [&fixture.task_id], |r| r.get::<_, i64>(0)).unwrap(), 1);
    db.conn_for_tests().execute_batch("DROP TRIGGER reject_goal_checkpoint").unwrap();

    // Ordinary progress remains ordinary; the final checkpoint is the one
    // intentional yield. Both use the existing Goal revision contract.
    let ordinary = db.checkpoint_goal(&owner, &goal, revision, checkpoint.clone(), "progress").unwrap();
    let revision = ordinary.goal.summary.revision;
    assert_eq!(db.read_agent_task(&owner, &fixture.task_id).unwrap().summary.latest_attempt.unwrap().attempt_id,
        fixture.task_attempt_id);
    let final_checkpoint = close(&db, revision, "close").unwrap();
    assert_eq!(final_checkpoint.goal.summary.revision, revision + 1);
    let successor = db.read_agent_task(&owner, &fixture.task_id).unwrap().summary.latest_attempt.unwrap();
    assert_eq!(successor.attempt_number, 2);
    assert_ne!(successor.attempt_id, fixture.task_attempt_id);
    let next = db.execution_progress_page(wall_now_ms(), None).unwrap().observations
        .into_iter().find(|o| o.goal_id == goal).unwrap();
    assert_eq!(next.attempt_id, successor.attempt_id);
    assert_eq!(next.state, crate::ExecutionProgressState::AwaitingHost);
    assert_eq!(db.agent_wake(&fixture.wake_id).unwrap().unwrap().state, AgentWakeState::Consumed);
    drop(db);
    let db = Database::open(&path).unwrap();
    let replay = close(&db, revision, "close").unwrap();
    assert!(replay.replayed && !replay.state_changed);
    assert_eq!(replay.goal.summary.revision, revision + 1);
    let busy_replay = db.checkpoint_goal_and_handoff(&owner, &goal, revision,
        checkpoint.clone(), "close", &reference, false).unwrap();
    assert!(busy_replay.replayed && !busy_replay.state_changed);
    assert_eq!(close(&db, revision + 1, "stale-predecessor").unwrap_err().code(), "goal_handoff_stale");
    assert_eq!(db.read_goal(&owner, &goal).unwrap().summary.revision, revision + 1);
    assert_eq!(db.read_agent_task(&owner, &fixture.task_id).unwrap().summary.latest_attempt.unwrap().attempt_id,
        successor.attempt_id);
    assert_eq!(db.conn_for_tests().query_row("SELECT count(*) FROM wc_agent_task_attempts WHERE task_id=?1",
        [&fixture.task_id], |r| r.get::<_, i64>(0)).unwrap(), 2);
}

#[test]
fn external_dependency_parking_persists_and_never_allocates_automatic_successor() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("goal-external-dependency.db");
    let db = Database::open(&path).unwrap();
    let owner = principal('3');
    let fixture = dispatched_endpoint_takeover_fixture(&db, &owner, "park", wall_now_ms());
    let goal = db.create_goal(&owner, NewGoal {
        title: "Blocked Goal".into(), objective: "Wait for an external approval".into(),
        controller_agent_id: Some(fixture.assignee.clone()),
        completion_conditions: vec![], steps: vec![], idempotency_key: "park-goal".into(),
    }).unwrap().goal.summary.goal_id;
    let rev = db.associate_goal_agent_task(&owner, &goal, &fixture.task_id, "park-link")
        .unwrap().goal.summary.revision;
    let reference = db.get_or_create_agent_task_attempt_reference(&owner, &fixture.task_id,
        &fixture.task_attempt_id, &fixture.assignee, &fixture.task_attempt_fence,
        fixture.task_attempt_controller_generation, wall_now_ms()).unwrap();
    let checkpoint = crate::GoalCheckpoint { completed_step_ids: vec![], current_step_id: None,
        summary: "Approval absent; verify approval before resumption".into() };
    let park = |db: &Database, quiet| db.checkpoint_goal_and_park(
        &owner, &goal, rev, checkpoint.clone(), "park", &reference, quiet);
    assert_eq!(park(&db, true).unwrap_err().code(), "agent_task_handoff_not_consumed");
    db.consume_agent_wake(&owner, &fixture.assignee, &fixture.endpoint_id,
        fixture.endpoint_controller_generation, &fixture.wake_id, &fixture.consume_token).unwrap();
    assert_eq!(park(&db, false).unwrap_err().code(), "goal_handoff_jobs_active");
    assert_eq!(db.read_goal(&owner, &goal).unwrap().summary.revision, rev);
    let result = park(&db, true).unwrap();
    assert_eq!(result.goal.summary.revision, rev + 1);
    assert_eq!(result.goal.plan.progress_summary.as_deref(), Some(checkpoint.summary.as_str()));
    assert_eq!(result.goal.summary.lifecycle, crate::GoalLifecycle::Active);
    drop(db);
    let db = Database::open(&path).unwrap();
    assert!(park(&db, false).unwrap().replayed);
    let now = wall_now_ms();
    let blocked = db.execution_progress_page(now, None).unwrap().observations.into_iter()
        .find(|row| row.goal_id == goal).unwrap();
    assert_eq!(blocked.state, crate::ExecutionProgressState::ExternalDependencyBlocked);
    let mut stale = blocked.clone();
    stale.state = crate::ExecutionProgressState::ConsumedAttemptExpired;
    assert!(db.recover_fenced_consumed_goal_attempt(&stale, now).unwrap().is_none());
    assert!(db.recover_unconsumed_goal_attempt(&stale, now).unwrap().is_none());
    let total: i64 = db.conn_for_tests().query_row(
        "SELECT COUNT(*) FROM wc_agent_task_attempts WHERE task_id=?1",
        [&fixture.task_id], |row| row.get(0)).unwrap();
    assert_eq!(total, 1);
    let latest = db.read_agent_task(&owner, &fixture.task_id).unwrap().summary.latest_attempt.unwrap();
    assert_eq!(latest.attempt_id, fixture.task_attempt_id);
    assert_eq!(latest.terminal_reason.as_deref(), Some("external_dependency_blocked"));
}

#[test]
fn consumed_unpinned_turn_survives_expired_carrier_recovery_and_handoffs_once() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("consumed-turn-carrier-recovery.db");
    let db = Database::open(&path).unwrap();
    let owner = principal('0');
    let fixture = dispatched_endpoint_takeover_fixture(&db, &owner, "carrier-recovery", wall_now_ms());
    db.consume_agent_wake(
        &owner, &fixture.assignee, &fixture.endpoint_id, fixture.endpoint_controller_generation,
        &fixture.wake_id, &fixture.consume_token,
    ).unwrap();
    let original_lease = attempt_lease_expires_at(&db, &fixture.task_attempt_id);
    let window_key = "a".repeat(64);
    db.conn_for_tests().execute(
        "UPDATE wc_agent_endpoints SET mcp_app_client_window_key=?2, lease_expires_at_unix_ms=0
         WHERE endpoint_id=?1",
        params![fixture.endpoint_id, window_key],
    ).unwrap();

    // Exercise the independent Server-takeover expiry path before the
    // exact same-window carrier recovery.
    let ownership = ServerInstanceGuard::acquire(&db).unwrap();
    db.recover_agent_wakes_for_server_takeover(&ownership, wall_now_ms())
        .unwrap();
    let recovered = db.recover_expired_mcp_app_endpoint(
        &owner, &fixture.assignee, &fixture.endpoint_id,
        fixture.endpoint_controller_generation, &window_key,
    ).unwrap();
    let super::communication::McpAppEndpointRecovery::Replaced { endpoint, .. } = recovered else {
        panic!("expired carrier must have one successor");
    };
    assert_eq!(endpoint.controller_generation, fixture.endpoint_controller_generation + 1);
    assert_eq!(attempt_lease_expires_at(&db, &fixture.task_attempt_id), original_lease);
    assert_eq!(
        db.read_agent_task(&owner, &fixture.task_id).unwrap().summary.latest_attempt.unwrap().attempt_controller_generation,
        fixture.task_attempt_controller_generation,
        "automatic carrier recovery must not revoke a consumed unpinned turn"
    );

    db.heartbeat_agent_task_attempt_with_active_turn_proof_at(
        &owner, &fixture.task_id, &fixture.task_attempt_id, &fixture.assignee,
        &fixture.task_attempt_fence, fixture.task_attempt_controller_generation,
        Some(&fixture.wake_id), Some(&fixture.consume_token), wall_now_ms(),
    ).unwrap();
    // The exact old turn remains the only active Attempt. Carrier recovery
    // neither consumes another Wake nor starts another TaskAttempt.
    assert_eq!(db.read_agent_task(&owner, &fixture.task_id).unwrap().summary.latest_attempt.unwrap().attempt_number, 1);
    let handoff = || db.handoff_agent_task_endpoint_continuation(
        &owner, &fixture.task_id, &fixture.task_attempt_id, &fixture.assignee,
        &fixture.task_attempt_fence, fixture.task_attempt_controller_generation,
    );
    let next = handoff().unwrap();
    assert!(next.state_changed);
    assert_eq!(next.execution.wake_state, AgentWakeState::Pending);
    let replay = handoff().unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.execution.wake_id, next.execution.wake_id);
    assert_eq!(db.read_agent_task(&owner, &fixture.task_id).unwrap().summary.latest_attempt.unwrap().attempt_number, 2);
}

#[test]
fn explicit_replacement_revokes_consumed_turn_preserved_across_natural_expiry() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("consumed-turn-explicit-revocation.db")).unwrap();
    let owner = principal('0');
    let fixture = dispatched_endpoint_takeover_fixture(&db, &owner, "carrier-revoke", wall_now_ms());
    db.consume_agent_wake(
        &owner, &fixture.assignee, &fixture.endpoint_id, fixture.endpoint_controller_generation,
        &fixture.wake_id, &fixture.consume_token,
    ).unwrap();
    let window_key = "a".repeat(64);
    db.conn_for_tests().execute(
        "UPDATE wc_agent_endpoints SET mcp_app_client_window_key=?2, lease_expires_at_unix_ms=0
         WHERE endpoint_id=?1",
        params![fixture.endpoint_id, window_key],
    ).unwrap();
    db.recover_expired_mcp_app_endpoint(
        &owner, &fixture.assignee, &fixture.endpoint_id,
        fixture.endpoint_controller_generation, &window_key,
    ).unwrap();
    // Explicit replacement must revoke even a preserved turn whose historical
    // carrier is already expired, rather than only the currently attached card.
    attach_wake_endpoint(&db, &owner, &fixture.assignee, "ChatGPT", None, "explicit-replacement");
    assert_eq!(
        db.handoff_agent_task_endpoint_continuation(
            &owner, &fixture.task_id, &fixture.task_attempt_id, &fixture.assignee,
            &fixture.task_attempt_fence, fixture.task_attempt_controller_generation,
        ).unwrap_err().code(),
        "agent_task_attempt_stale"
    );
    assert_eq!(db.read_agent_task(&owner, &fixture.task_id).unwrap().summary.latest_attempt.unwrap().attempt_number, 1);
}

#[test]
fn consumed_endpoint_attempt_handoff_is_atomic_replayable_and_repeatable_after_reopen() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("agent-task-voluntary-handoff.db");
    let db = Database::open(&path).unwrap();
    let owner = principal('0');
    let fixture = dispatched_endpoint_takeover_fixture(&db, &owner, "handoff", wall_now_ms());
    let handoff = |db: &Database| {
        db.handoff_agent_task_endpoint_continuation(
            &owner,
            &fixture.task_id,
            &fixture.task_attempt_id,
            &fixture.assignee,
            &fixture.task_attempt_fence,
            fixture.task_attempt_controller_generation,
        )
    };
    assert_eq!(
        handoff(&db).unwrap_err().code(),
        "agent_task_handoff_not_consumed"
    );
    db.consume_agent_wake(
        &owner,
        &fixture.assignee,
        &fixture.endpoint_id,
        fixture.endpoint_controller_generation,
        &fixture.wake_id,
        &fixture.consume_token,
    )
    .unwrap();

    let next = handoff(&db).unwrap();
    assert!(next.state_changed);
    assert_ne!(next.execution.attempt_id, fixture.task_attempt_id);
    assert_ne!(next.execution.wake_id, fixture.wake_id);
    assert_eq!(next.execution.wake_state, AgentWakeState::Pending);
    let task = db
        .read_agent_task(&owner, &fixture.task_id)
        .unwrap()
        .summary;
    assert_eq!(task.state, AgentTaskState::Active);
    let attempt = task.latest_attempt.unwrap();
    assert_eq!(attempt.attempt_number, 2);
    assert_eq!(attempt.attempt_id, next.execution.attempt_id);
    assert_eq!(
        attempt.lease_expires_at_unix_ms,
        attempt.created_at_unix_ms + AGENT_TASK_ENDPOINT_QUEUED_WAKE_LEASE_MS,
    );
    let old: (String, String) = db
        .conn_for_tests()
        .query_row(
            "SELECT state, terminal_reason FROM wc_agent_task_attempts WHERE attempt_id = ?1",
            [&fixture.task_attempt_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(old, ("expired".into(), "voluntary_handoff".into()));
    assert_eq!(
        db.agent_wake(&fixture.wake_id).unwrap().unwrap().state,
        AgentWakeState::Consumed
    );
    assert_eq!(
        db.heartbeat_agent_task_attempt(
            &owner,
            &fixture.task_id,
            &fixture.task_attempt_id,
            &fixture.assignee,
            &fixture.task_attempt_fence,
            fixture.task_attempt_controller_generation,
        )
        .unwrap_err()
        .code(),
        "agent_task_attempt_stale"
    );

    drop(db);
    let db = Database::open(&path).unwrap();
    let replay = handoff(&db).unwrap();
    assert!(replay.replayed);
    assert!(!replay.state_changed);
    assert_eq!(replay.execution.wake_id, next.execution.wake_id);
    assert_eq!(
        attempt_lease_expires_at(&db, &next.execution.attempt_id),
        attempt.lease_expires_at_unix_ms
    );

    // Reopened store still preserves the grace; repeated polling cannot claim
    // the successor while the predecessor may be finishing its model turn.
    for _ in 0..3 {
        assert!(db.claim_next_agent_wake(
            &owner,
            &fixture.assignee,
            &fixture.endpoint_id,
            fixture.endpoint_controller_generation,
            "handoff_grace_test",
        ).unwrap().is_none());
    }
    assert_eq!(
        attempt_lease_expires_at(&db, &next.execution.attempt_id),
        attempt.lease_expires_at_unix_ms,
    );
    // Advance only the test predecessor's authoritative termination clock.
    db.conn_for_tests().execute(
        "UPDATE wc_agent_task_attempts SET terminal_at_unix_ms = ?2 WHERE attempt_id = ?1",
        rusqlite::params![
            fixture.task_attempt_id,
            wall_now_ms() - super::agent_wake::VOLUNTARY_HANDOFF_DISPATCH_GRACE_MS - 1
        ],
    ).unwrap();
    let (_, consumed_wake_id, _) = dispatch_and_consume_next_wake(
        &db,
        &owner,
        &fixture.assignee,
        &fixture.endpoint_id,
        fixture.endpoint_controller_generation,
    );
    assert_eq!(consumed_wake_id, next.execution.wake_id);
    let attempt = db
        .read_agent_task(&owner, &fixture.task_id)
        .unwrap()
        .summary
        .latest_attempt
        .unwrap();
    let fence: String = db
        .conn_for_tests()
        .query_row(
            "SELECT attempt_fence FROM wc_agent_task_attempts WHERE attempt_id = ?1",
            [&attempt.attempt_id],
            |row| row.get(0),
        )
        .unwrap();
    let third = db
        .handoff_agent_task_endpoint_continuation(
            &owner,
            &fixture.task_id,
            &attempt.attempt_id,
            &fixture.assignee,
            &fence,
            attempt.attempt_controller_generation,
        )
        .unwrap();
    assert_ne!(third.execution.wake_id, next.execution.wake_id);
    assert_eq!(
        db.read_agent_task(&owner, &fixture.task_id)
            .unwrap()
            .summary
            .latest_attempt
            .unwrap()
            .attempt_number,
        3
    );
    assert_eq!(
        handoff(&db).unwrap().execution.wake_id,
        next.execution.wake_id
    );
}

#[test]
fn prepared_task_wake_can_consume_after_short_lease_before_host_ack() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("prepared-slow-host.db")).unwrap();
    let owner = principal('0');
    let started_at = wall_now_ms();
    let fixture = prepared_endpoint_takeover_fixture(&db, &owner, "slow-host", started_at);
    let consume_at = fixture.pre_dispatch_lease_expires_at_unix_ms + 15_000;
    assert!(consume_at < fixture.dispatch_grace_expires_at_unix_ms);
    let consumed = db.consume_agent_wake_at(
        &owner, &fixture.assignee, &fixture.endpoint_id,
        fixture.endpoint_controller_generation, &fixture.wake_id,
        &fixture.consume_token, consume_at,
    ).unwrap();
    assert!(consumed.state_changed);
    let active_lease = consume_at + AGENT_TASK_ENDPOINT_TAKEOVER_LEASE_MS;
    assert_eq!(attempt_lease_expires_at(&db, &fixture.task_attempt_id), active_lease);
    db.complete_agent_wake_delivery_at(
        &owner, &fixture.assignee, &fixture.endpoint_id,
        fixture.endpoint_controller_generation, &fixture.wake_id,
        &fixture.wake_attempt_id, &fixture.wake_claim_fence, consume_at + 1,
    ).unwrap();
    assert_eq!(attempt_lease_expires_at(&db, &fixture.task_attempt_id), active_lease,
        "late Host ACK cannot modify the consumed turn reservation");
}

#[test]
fn endpoint_exact_consume_promotes_takeover_lease_once_and_survives_reopen() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("agent-task-endpoint-takeover.db");
    let db = Database::open(&path).unwrap();
    let owner = principal('0');
    let started_at = wall_now_ms();
    let fixture = dispatched_endpoint_takeover_fixture(&db, &owner, "takeover", started_at);
    assert_eq!(
        fixture.pre_dispatch_lease_expires_at_unix_ms,
        started_at + DEFAULT_AGENT_TASK_ATTEMPT_LEASE_MS
    );
    assert_eq!(
        fixture.dispatch_grace_expires_at_unix_ms,
        started_at + 2 + AGENT_TASK_ENDPOINT_DISPATCH_GRACE_MS
    );

    let takeover_at = wall_now_ms();
    assert!(takeover_at < fixture.dispatch_grace_expires_at_unix_ms);
    let consumed = db
        .consume_agent_wake_at(
            &owner,
            &fixture.assignee,
            &fixture.endpoint_id,
            fixture.endpoint_controller_generation,
            &fixture.wake_id,
            &fixture.consume_token,
            takeover_at,
        )
        .unwrap();
    assert!(!consumed.already_consumed);
    assert!(consumed.state_changed);
    let promoted_lease = takeover_at + AGENT_TASK_ENDPOINT_TAKEOVER_LEASE_MS;
    assert_eq!(
        attempt_lease_expires_at(&db, &fixture.task_attempt_id),
        promoted_lease
    );

    let replay = db
        .consume_agent_wake_at(
            &owner,
            &fixture.assignee,
            &fixture.endpoint_id,
            fixture.endpoint_controller_generation,
            &fixture.wake_id,
            &fixture.consume_token,
            takeover_at + 120_000,
        )
        .unwrap();
    assert!(replay.already_consumed);
    assert!(!replay.state_changed);
    assert_eq!(
        attempt_lease_expires_at(&db, &fixture.task_attempt_id),
        promoted_lease,
        "consume replay must not slide the active-turn lease"
    );

    drop(db);
    let reopened = Database::open(&path).unwrap();
    assert_eq!(
        attempt_lease_expires_at(&reopened, &fixture.task_attempt_id),
        promoted_lease,
        "promoted lease must remain ordinary durable Attempt state after reopen"
    );
    let completion_at = fixture.dispatch_grace_expires_at_unix_ms + 1;
    assert!(completion_at < promoted_lease);
    let completed = reopened
        .complete_agent_task_attempt_at(
            &owner,
            &fixture.task_id,
            &fixture.task_attempt_id,
            &fixture.assignee,
            &fixture.task_attempt_fence,
            fixture.task_attempt_controller_generation,
            AgentTaskState::Succeeded,
            Some("completed after original short lease"),
            None,
            "takeover-complete",
            completion_at,
        )
        .unwrap();
    assert_eq!(completed.task.state, AgentTaskState::Succeeded);
}

#[test]
fn ordinary_heartbeat_stays_short_and_non_a4b_proof_cannot_upgrade() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-ordinary-heartbeat.db")).unwrap();
    let owner = principal('a');
    let assignee = agent(&db, &owner, "ordinary-heartbeat-agent");
    let task_id = create_assigned_task(&db, &owner, &assignee, "ordinary-heartbeat-task");
    let started_at = T0 + 20_000;
    let started = start(
        &db,
        &owner,
        &task_id,
        &assignee,
        "ordinary-heartbeat-start",
        started_at,
    );
    assert_eq!(
        started.attempt.lease_expires_at_unix_ms,
        started_at + DEFAULT_AGENT_TASK_ATTEMPT_LEASE_MS
    );

    let heartbeat_at = started_at + 1_000;
    let heartbeat = db
        .heartbeat_agent_task_attempt_at(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            started.attempt.attempt_controller_generation,
            heartbeat_at,
        )
        .unwrap();
    assert!(heartbeat.state_changed);
    assert_eq!(
        heartbeat.attempt.lease_expires_at_unix_ms,
        heartbeat_at + DEFAULT_AGENT_TASK_ATTEMPT_LEASE_MS,
        "ordinary/pre-takeover heartbeat must retain the short Server-owned window"
    );
    let repeated = db
        .heartbeat_agent_task_attempt_at(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            started.attempt.attempt_controller_generation,
            heartbeat_at,
        )
        .unwrap();
    assert!(!repeated.state_changed);
    assert_eq!(
        repeated.attempt.lease_expires_at_unix_ms,
        heartbeat.attempt.lease_expires_at_unix_ms
    );

    let fake_wake = "wc_wake_3d3d3d3d3d3d3d3d".to_string();
    let fake_token = format!(
        "{AGENT_WAKE_CONSUME_TOKEN_PREFIX}{}",
        webcodex_core::compact::encode([0xee; 16])
    );
    let before_invalid_proof = attempt_lease_expires_at(&db, &started.attempt.attempt_id);
    assert_eq!(
        db.heartbeat_agent_task_attempt_with_active_turn_proof_at(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            started.attempt.attempt_controller_generation,
            Some(&fake_wake),
            Some(&fake_token),
            heartbeat_at + 1,
        )
        .unwrap_err()
        .code(),
        "agent_task_active_turn_proof_invalid"
    );
    assert_eq!(
        attempt_lease_expires_at(&db, &started.attempt.attempt_id),
        before_invalid_proof,
        "a non-A4b Attempt cannot upgrade merely by presenting shaped proof values"
    );
}

#[test]
fn consumed_endpoint_active_turn_proof_renews_repeated_bounded_windows() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-active-turn-renewal.db")).unwrap();
    let owner = principal('b');
    let started_at = wall_now_ms();
    let fixture = dispatched_endpoint_takeover_fixture(&db, &owner, "renew", started_at);
    let takeover_at = wall_now_ms();
    assert!(takeover_at < fixture.dispatch_grace_expires_at_unix_ms);
    db.consume_agent_wake_at(
        &owner,
        &fixture.assignee,
        &fixture.endpoint_id,
        fixture.endpoint_controller_generation,
        &fixture.wake_id,
        &fixture.consume_token,
        takeover_at,
    )
    .unwrap();
    let first_reservation = takeover_at + AGENT_TASK_ENDPOINT_TAKEOVER_LEASE_MS;
    assert_eq!(
        attempt_lease_expires_at(&db, &fixture.task_attempt_id),
        first_reservation
    );

    let early = db
        .heartbeat_agent_task_attempt_with_active_turn_proof_at(
            &owner,
            &fixture.task_id,
            &fixture.task_attempt_id,
            &fixture.assignee,
            &fixture.task_attempt_fence,
            fixture.task_attempt_controller_generation,
            Some(&fixture.wake_id),
            Some(&fixture.consume_token),
            takeover_at,
        )
        .unwrap();
    assert!(!early.state_changed);
    assert_eq!(early.attempt.lease_expires_at_unix_ms, first_reservation);

    let short_heartbeat = db
        .heartbeat_agent_task_attempt_at(
            &owner,
            &fixture.task_id,
            &fixture.task_attempt_id,
            &fixture.assignee,
            &fixture.task_attempt_fence,
            fixture.task_attempt_controller_generation,
            takeover_at + 1_000,
        )
        .unwrap();
    assert!(!short_heartbeat.state_changed);
    assert_eq!(
        short_heartbeat.attempt.lease_expires_at_unix_ms,
        first_reservation
    );

    let mut previous = first_reservation;
    for minutes_after_takeover in [29_i64, 58, 87, 116] {
        let renewal_at = takeover_at + minutes_after_takeover * 60_000;
        assert!(
            renewal_at < previous,
            "renew before the current reservation expires"
        );
        let renewed = db
            .heartbeat_agent_task_attempt_with_active_turn_proof_at(
                &owner,
                &fixture.task_id,
                &fixture.task_attempt_id,
                &fixture.assignee,
                &fixture.task_attempt_fence,
                fixture.task_attempt_controller_generation,
                Some(&fixture.wake_id),
                Some(&fixture.consume_token),
                renewal_at,
            )
            .unwrap();
        assert!(renewed.state_changed);
        assert_eq!(
            renewed.attempt.lease_expires_at_unix_ms,
            renewal_at + AGENT_TASK_ENDPOINT_TAKEOVER_LEASE_MS,
            "each renewal grants exactly one bounded Server-owned 30-minute reservation"
        );
        assert!(renewed.attempt.lease_expires_at_unix_ms > previous);
        previous = renewed.attempt.lease_expires_at_unix_ms;
    }
    assert!(previous > takeover_at + 2 * 60 * 60_000);
}

#[test]
fn active_turn_proof_rejects_every_unconsumed_task_wake_state() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-active-turn-unconsumed.db")).unwrap();
    let owner = principal('c');
    let pending_assignee = agent(&db, &owner, "proof-pending-agent");
    let pending_task = create_assigned_task(&db, &owner, &pending_assignee, "proof-pending-task");
    let now = wall_now_ms();
    let pending_attempt = start(
        &db,
        &owner,
        &pending_task,
        &pending_assignee,
        "proof-pending-start",
        now,
    );
    let pending_execution = db
        .start_agent_task_endpoint_continuation_at(
            &owner,
            &pending_task,
            &pending_attempt.attempt.attempt_id,
            &pending_assignee,
            &pending_attempt.attempt_fence,
            pending_attempt.attempt.attempt_controller_generation,
            now + 1,
        )
        .unwrap();
    let fake_token = format!(
        "{AGENT_WAKE_CONSUME_TOKEN_PREFIX}{}",
        webcodex_core::compact::encode([0xaa; 16])
    );
    assert_eq!(
        db.heartbeat_agent_task_attempt_with_active_turn_proof_at(
            &owner,
            &pending_task,
            &pending_attempt.attempt.attempt_id,
            &pending_assignee,
            &pending_attempt.attempt_fence,
            pending_attempt.attempt.attempt_controller_generation,
            Some(&pending_execution.execution.wake_id),
            Some(&fake_token),
            now + 2,
        )
        .unwrap_err()
        .code(),
        "agent_task_active_turn_proof_invalid",
        "pending Wake is not model-turn takeover proof"
    );

    let fixture = dispatched_endpoint_takeover_fixture(&db, &owner, "proof-states", now + 10);
    let wake_attempt_id: String = db
        .conn_for_tests()
        .query_row(
            "SELECT claimed_attempt_id FROM wc_agent_wakes WHERE wake_id = ?1",
            [&fixture.wake_id],
            |row| row.get(0),
        )
        .unwrap();
    let lease_before = attempt_lease_expires_at(&db, &fixture.task_attempt_id);
    for state in ["claimed", "prepared", "delivered", "delivery_unknown"] {
        db.conn_for_tests()
            .execute(
                "UPDATE wc_agent_wakes SET state = ?2 WHERE wake_id = ?1",
                params![fixture.wake_id, state],
            )
            .unwrap();
        db.conn_for_tests()
            .execute(
                "UPDATE wc_agent_wake_attempts SET state = ?2 WHERE attempt_id = ?1",
                params![wake_attempt_id, state],
            )
            .unwrap();
        assert_eq!(
            db.heartbeat_agent_task_attempt_with_active_turn_proof_at(
                &owner,
                &fixture.task_id,
                &fixture.task_attempt_id,
                &fixture.assignee,
                &fixture.task_attempt_fence,
                fixture.task_attempt_controller_generation,
                Some(&fixture.wake_id),
                Some(&fixture.consume_token),
                now + 20,
            )
            .unwrap_err()
            .code(),
            "agent_task_active_turn_proof_invalid",
            "{state} Wake must not renew an active turn"
        );
        assert_eq!(
            attempt_lease_expires_at(&db, &fixture.task_attempt_id),
            lease_before
        );
    }
}

#[test]
fn active_turn_proof_fails_closed_for_wrong_identity_authority_and_controller_loss() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-active-turn-fencing.db")).unwrap();
    let owner = principal('d');
    let foreign = principal('e');
    let started_at = wall_now_ms();
    let fixture = dispatched_endpoint_takeover_fixture(&db, &owner, "renew-fence", started_at);
    let takeover_at = wall_now_ms();
    db.consume_agent_wake_at(
        &owner,
        &fixture.assignee,
        &fixture.endpoint_id,
        fixture.endpoint_controller_generation,
        &fixture.wake_id,
        &fixture.consume_token,
        takeover_at,
    )
    .unwrap();
    let lease_before = attempt_lease_expires_at(&db, &fixture.task_attempt_id);
    let wrong_wake = "wc_wake_________________".to_string();
    let wrong_token = format!(
        "{AGENT_WAKE_CONSUME_TOKEN_PREFIX}{}",
        webcodex_core::compact::encode([0xff; 16])
    );
    for (wake_id, token) in [
        (wrong_wake.as_str(), fixture.consume_token.as_str()),
        (fixture.wake_id.as_str(), wrong_token.as_str()),
    ] {
        assert_eq!(
            db.heartbeat_agent_task_attempt_with_active_turn_proof_at(
                &owner,
                &fixture.task_id,
                &fixture.task_attempt_id,
                &fixture.assignee,
                &fixture.task_attempt_fence,
                fixture.task_attempt_controller_generation,
                Some(wake_id),
                Some(token),
                takeover_at + 1,
            )
            .unwrap_err()
            .code(),
            "agent_task_active_turn_proof_invalid"
        );
    }
    assert_eq!(
        db.heartbeat_agent_task_attempt_with_active_turn_proof_at(
            &foreign,
            &fixture.task_id,
            &fixture.task_attempt_id,
            &fixture.assignee,
            &fixture.task_attempt_fence,
            fixture.task_attempt_controller_generation,
            Some(&fixture.wake_id),
            Some(&fixture.consume_token),
            takeover_at + 1,
        )
        .unwrap_err()
        .code(),
        "agent_task_not_found"
    );
    let wrong_fence = format!(
        "{AGENT_TASK_ATTEMPT_FENCE_PREFIX}{}",
        webcodex_core::compact::encode([0x00; 16])
    );
    assert_eq!(
        db.heartbeat_agent_task_attempt_with_active_turn_proof_at(
            &owner,
            &fixture.task_id,
            &fixture.task_attempt_id,
            &fixture.assignee,
            &wrong_fence,
            fixture.task_attempt_controller_generation,
            Some(&fixture.wake_id),
            Some(&fixture.consume_token),
            takeover_at + 1,
        )
        .unwrap_err()
        .code(),
        "agent_task_attempt_stale"
    );
    assert_eq!(
        db.heartbeat_agent_task_attempt_with_active_turn_proof_at(
            &owner,
            &fixture.task_id,
            &fixture.task_attempt_id,
            &fixture.assignee,
            &fixture.task_attempt_fence,
            fixture.task_attempt_controller_generation + 1,
            Some(&fixture.wake_id),
            Some(&fixture.consume_token),
            takeover_at + 1,
        )
        .unwrap_err()
        .code(),
        "agent_task_attempt_stale"
    );
    assert_eq!(
        attempt_lease_expires_at(&db, &fixture.task_attempt_id),
        lease_before
    );

    db.detach_agent_endpoint(&owner, &fixture.endpoint_id)
        .unwrap();
    let current_generation = db
        .read_agent_task(&owner, &fixture.task_id)
        .unwrap()
        .summary
        .latest_attempt
        .unwrap()
        .attempt_controller_generation;
    assert!(current_generation > fixture.task_attempt_controller_generation);
    assert_eq!(
        db.heartbeat_agent_task_attempt_with_active_turn_proof_at(
            &owner,
            &fixture.task_id,
            &fixture.task_attempt_id,
            &fixture.assignee,
            &fixture.task_attempt_fence,
            fixture.task_attempt_controller_generation,
            Some(&fixture.wake_id),
            Some(&fixture.consume_token),
            takeover_at + 2,
        )
        .unwrap_err()
        .code(),
        "agent_task_attempt_stale",
        "old online turn is fenced by Attempt-local controller generation"
    );
    assert_eq!(
        db.heartbeat_agent_task_attempt_with_active_turn_proof_at(
            &owner,
            &fixture.task_id,
            &fixture.task_attempt_id,
            &fixture.assignee,
            &fixture.task_attempt_fence,
            current_generation,
            Some(&fixture.wake_id),
            Some(&fixture.consume_token),
            takeover_at + 2,
        )
        .unwrap_err()
        .code(),
        "agent_task_active_turn_proof_invalid",
        "advancing the Attempt generation does not let the old consumed Wake regain carrier authority"
    );
    assert_eq!(
        attempt_lease_expires_at(&db, &fixture.task_attempt_id),
        lease_before
    );
}

#[test]
fn active_turn_proof_never_revives_expired_terminal_or_superseded_attempt() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-active-turn-terminal.db")).unwrap();
    let owner = principal('f');

    let expired = dispatched_endpoint_takeover_fixture(&db, &owner, "renew-expired", wall_now_ms());
    let expired_takeover = wall_now_ms();
    db.consume_agent_wake_at(
        &owner,
        &expired.assignee,
        &expired.endpoint_id,
        expired.endpoint_controller_generation,
        &expired.wake_id,
        &expired.consume_token,
        expired_takeover,
    )
    .unwrap();
    let expired_lease = attempt_lease_expires_at(&db, &expired.task_attempt_id);
    assert_eq!(
        db.heartbeat_agent_task_attempt_with_active_turn_proof_at(
            &owner,
            &expired.task_id,
            &expired.task_attempt_id,
            &expired.assignee,
            &expired.task_attempt_fence,
            expired.task_attempt_controller_generation,
            Some(&expired.wake_id),
            Some(&expired.consume_token),
            expired_lease,
        )
        .unwrap_err()
        .code(),
        "agent_task_attempt_stale"
    );
    let successor = start(
        &db,
        &owner,
        &expired.task_id,
        &expired.assignee,
        "renew-expired-successor",
        expired_lease + 1,
    );
    assert_eq!(successor.attempt.attempt_number, 2);
    assert_eq!(
        db.heartbeat_agent_task_attempt_with_active_turn_proof_at(
            &owner,
            &expired.task_id,
            &expired.task_attempt_id,
            &expired.assignee,
            &expired.task_attempt_fence,
            expired.task_attempt_controller_generation,
            Some(&expired.wake_id),
            Some(&expired.consume_token),
            expired_lease + 2,
        )
        .unwrap_err()
        .code(),
        "agent_task_attempt_stale"
    );

    let terminal =
        dispatched_endpoint_takeover_fixture(&db, &owner, "renew-terminal", wall_now_ms());
    let terminal_takeover = wall_now_ms();
    db.consume_agent_wake_at(
        &owner,
        &terminal.assignee,
        &terminal.endpoint_id,
        terminal.endpoint_controller_generation,
        &terminal.wake_id,
        &terminal.consume_token,
        terminal_takeover,
    )
    .unwrap();
    let terminal_lease = attempt_lease_expires_at(&db, &terminal.task_attempt_id);
    db.complete_agent_task_attempt_at(
        &owner,
        &terminal.task_id,
        &terminal.task_attempt_id,
        &terminal.assignee,
        &terminal.task_attempt_fence,
        terminal.task_attempt_controller_generation,
        AgentTaskState::Succeeded,
        Some("done"),
        None,
        "renew-terminal-complete",
        terminal_takeover + 1,
    )
    .unwrap();
    assert!(db
        .heartbeat_agent_task_attempt_with_active_turn_proof_at(
            &owner,
            &terminal.task_id,
            &terminal.task_attempt_id,
            &terminal.assignee,
            &terminal.task_attempt_fence,
            terminal.task_attempt_controller_generation,
            Some(&terminal.wake_id),
            Some(&terminal.consume_token),
            terminal_takeover + 2,
        )
        .is_err());
    assert_eq!(
        attempt_lease_expires_at(&db, &terminal.task_attempt_id),
        terminal_lease
    );
}

#[test]
fn active_turn_proof_survives_restart_but_expiry_remains_authoritative() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("agent-task-active-turn-restart.db");
    let owner = principal('9');
    let started_at = wall_now_ms();
    let (fixture, takeover_at, first_reservation) = {
        let db = Database::open(&path).unwrap();
        let fixture =
            dispatched_endpoint_takeover_fixture(&db, &owner, "renew-restart", started_at);
        let takeover_at = wall_now_ms();
        db.consume_agent_wake_at(
            &owner,
            &fixture.assignee,
            &fixture.endpoint_id,
            fixture.endpoint_controller_generation,
            &fixture.wake_id,
            &fixture.consume_token,
            takeover_at,
        )
        .unwrap();
        let first_reservation = takeover_at + AGENT_TASK_ENDPOINT_TAKEOVER_LEASE_MS;
        (fixture, takeover_at, first_reservation)
    };

    let renewal_at = takeover_at + 29 * 60_000;
    assert!(renewal_at < first_reservation);
    let renewed_expiry = {
        let reopened = Database::open(&path).unwrap();
        let renewed = reopened
            .heartbeat_agent_task_attempt_with_active_turn_proof_at(
                &owner,
                &fixture.task_id,
                &fixture.task_attempt_id,
                &fixture.assignee,
                &fixture.task_attempt_fence,
                fixture.task_attempt_controller_generation,
                Some(&fixture.wake_id),
                Some(&fixture.consume_token),
                renewal_at,
            )
            .unwrap();
        assert!(renewed.state_changed);
        assert_eq!(
            renewed.attempt.lease_expires_at_unix_ms,
            renewal_at + AGENT_TASK_ENDPOINT_TAKEOVER_LEASE_MS
        );
        renewed.attempt.lease_expires_at_unix_ms
    };
    let reopened = Database::open(&path).unwrap();
    assert_eq!(
        attempt_lease_expires_at(&reopened, &fixture.task_attempt_id),
        renewed_expiry,
        "renewal proof and resulting reservation are durable across Server restart"
    );
    assert_eq!(
        reopened
            .heartbeat_agent_task_attempt_with_active_turn_proof_at(
                &owner,
                &fixture.task_id,
                &fixture.task_attempt_id,
                &fixture.assignee,
                &fixture.task_attempt_fence,
                fixture.task_attempt_controller_generation,
                Some(&fixture.wake_id),
                Some(&fixture.consume_token),
                renewed_expiry,
            )
            .unwrap_err()
            .code(),
        "agent_task_attempt_stale"
    );
    assert_eq!(
        attempt_lease_expires_at(&reopened, &fixture.task_attempt_id),
        renewed_expiry
    );
}

#[test]
fn inbox_and_attention_wake_consumes_never_become_active_turn_proof() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-active-turn-nontask-wake.db")).unwrap();
    let owner = principal('7');
    let main = dispatched_endpoint_takeover_fixture(&db, &owner, "renew-nontask", wall_now_ms());
    let takeover_at = wall_now_ms();
    db.consume_agent_wake_at(
        &owner,
        &main.assignee,
        &main.endpoint_id,
        main.endpoint_controller_generation,
        &main.wake_id,
        &main.consume_token,
        takeover_at,
    )
    .unwrap();
    let main_lease = attempt_lease_expires_at(&db, &main.task_attempt_id);

    let conversation_id = db
        .create_conversation(
            &owner,
            NewConversation {
                title: Some("active-turn inbox negative proof".to_string()),
                agent_ids: vec![main.assignee.clone()],
                idempotency_key: "active-turn-inbox-conversation".to_string(),
            },
        )
        .unwrap()
        .conversation
        .conversation
        .conversation_id;
    db.post_conversation_message(
        &owner,
        NewConversationMessage {
            conversation_id,
            body: "wake the Agent inbox".to_string(),
            author_agent_id: None,
            endpoint_id: None,
            expected_controller_generation: None,
            recipient_agent_ids: Some(vec![main.assignee.clone()]),
            reply_to: None,
            idempotency_key: Some("active-turn-inbox-message".to_string()),
            wake_reply_id: None,
            reply_operation_index: None,
        },
    )
    .unwrap();
    let (inbox_trigger, inbox_wake, inbox_token) = dispatch_and_consume_next_wake(
        &db,
        &owner,
        &main.assignee,
        &main.endpoint_id,
        main.endpoint_controller_generation,
    );
    assert_eq!(inbox_trigger, "inbox_changed");
    assert_eq!(
        db.heartbeat_agent_task_attempt_with_active_turn_proof_at(
            &owner,
            &main.task_id,
            &main.task_attempt_id,
            &main.assignee,
            &main.task_attempt_fence,
            main.task_attempt_controller_generation,
            Some(&inbox_wake),
            Some(&inbox_token),
            takeover_at + 1,
        )
        .unwrap_err()
        .code(),
        "agent_task_active_turn_proof_invalid"
    );

    let attention_task = create_assigned_task(
        &db,
        &owner,
        &main.assignee,
        "active-turn-attention-source-task",
    );
    let goal_id = db
        .create_goal_at(
            &owner,
            NewGoal {
                completion_conditions: Vec::new(),
                steps: Vec::new(),
                title: "Active-turn negative attention Goal".to_string(),
                objective:
                    "Generate an attention_event Wake that must never renew another TaskAttempt."
                        .to_string(),
                controller_agent_id: None,
                idempotency_key: "active-turn-attention-goal".to_string(),
            },
            takeover_at + 2,
        )
        .unwrap()
        .goal
        .summary
        .goal_id;
    db.associate_goal_reference_at(
        &owner,
        &goal_id,
        GoalCorrelationKind::AgentTask,
        &attention_task,
        "active-turn-attention-link",
        takeover_at + 3,
    )
    .unwrap();
    let attention_attempt = start(
        &db,
        &owner,
        &attention_task,
        &main.assignee,
        "active-turn-attention-start",
        takeover_at + 4,
    );
    db.complete_agent_task_attempt_at(
        &owner,
        &attention_task,
        &attention_attempt.attempt.attempt_id,
        &main.assignee,
        &attention_attempt.attempt_fence,
        attention_attempt.attempt.attempt_controller_generation,
        AgentTaskState::Succeeded,
        Some("terminal source"),
        None,
        "active-turn-attention-complete",
        takeover_at + 5,
    )
    .unwrap();
    let (attention_trigger, attention_wake, attention_token) = dispatch_and_consume_next_wake(
        &db,
        &owner,
        &main.assignee,
        &main.endpoint_id,
        main.endpoint_controller_generation,
    );
    assert_eq!(attention_trigger, "attention_event");
    assert_eq!(
        db.heartbeat_agent_task_attempt_with_active_turn_proof_at(
            &owner,
            &main.task_id,
            &main.task_attempt_id,
            &main.assignee,
            &main.task_attempt_fence,
            main.task_attempt_controller_generation,
            Some(&attention_wake),
            Some(&attention_token),
            takeover_at + 6,
        )
        .unwrap_err()
        .code(),
        "agent_task_active_turn_proof_invalid"
    );
    assert_eq!(
        attempt_lease_expires_at(&db, &main.task_attempt_id),
        main_lease,
        "non-Task Wake consumption cannot renew the active-turn reservation"
    );
}

#[test]
fn endpoint_consume_failures_and_expired_source_never_promote_or_revive_attempt() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-endpoint-stale-takeover.db")).unwrap();
    let owner = principal('1');
    let started_at = wall_now_ms();
    let fixture = dispatched_endpoint_takeover_fixture(&db, &owner, "stale-takeover", started_at);
    let initial_lease = fixture.dispatch_grace_expires_at_unix_ms;

    let wrong_endpoint = "wc_endpoint_________________".to_string();
    assert!(db
        .consume_agent_wake_at(
            &owner,
            &fixture.assignee,
            &wrong_endpoint,
            fixture.endpoint_controller_generation,
            &fixture.wake_id,
            &fixture.consume_token,
            started_at + 10,
        )
        .is_err());
    assert_eq!(
        attempt_lease_expires_at(&db, &fixture.task_attempt_id),
        initial_lease
    );

    assert!(db
        .consume_agent_wake_at(
            &owner,
            &fixture.assignee,
            &fixture.endpoint_id,
            fixture.endpoint_controller_generation + 1,
            &fixture.wake_id,
            &fixture.consume_token,
            started_at + 20,
        )
        .is_err());
    assert_eq!(
        attempt_lease_expires_at(&db, &fixture.task_attempt_id),
        initial_lease
    );

    let wrong_token = "wc_wake_consume_7u7u7u7u7u7u7u7u7u7u7g".to_string();
    assert_eq!(
        db.consume_agent_wake_at(
            &owner,
            &fixture.assignee,
            &fixture.endpoint_id,
            fixture.endpoint_controller_generation,
            &fixture.wake_id,
            &wrong_token,
            started_at + 30,
        )
        .unwrap_err()
        .code(),
        "wake_consume_token_mismatch"
    );
    assert_eq!(
        attempt_lease_expires_at(&db, &fixture.task_attempt_id),
        initial_lease
    );

    let consumed = db
        .consume_agent_wake_at(
            &owner,
            &fixture.assignee,
            &fixture.endpoint_id,
            fixture.endpoint_controller_generation,
            &fixture.wake_id,
            &fixture.consume_token,
            initial_lease,
        )
        .unwrap();
    assert!(!consumed.already_consumed);
    assert_eq!(consumed.state, AgentWakeState::Consumed);
    assert_eq!(
        attempt_lease_expires_at(&db, &fixture.task_attempt_id),
        initial_lease,
        "consume after Attempt expiry must ACK the dispatched Wake without reviving work"
    );

    assert_eq!(
        db.heartbeat_agent_task_attempt_at(
            &owner,
            &fixture.task_id,
            &fixture.task_attempt_id,
            &fixture.assignee,
            &fixture.task_attempt_fence,
            fixture.task_attempt_controller_generation,
            initial_lease,
        )
        .unwrap_err()
        .code(),
        "agent_task_attempt_stale"
    );
    assert_eq!(
        db.complete_agent_task_attempt_at(
            &owner,
            &fixture.task_id,
            &fixture.task_attempt_id,
            &fixture.assignee,
            &fixture.task_attempt_fence,
            fixture.task_attempt_controller_generation,
            AgentTaskState::Succeeded,
            Some("late completion must fail"),
            None,
            "late-stale-completion",
            initial_lease,
        )
        .unwrap_err()
        .code(),
        "agent_task_attempt_stale"
    );

    let successor = start(
        &db,
        &owner,
        &fixture.task_id,
        &fixture.assignee,
        "stale-takeover-successor",
        initial_lease + 1,
    );
    assert_eq!(successor.attempt.attempt_number, 2);
    assert_ne!(successor.attempt.attempt_id, fixture.task_attempt_id);
    assert_eq!(
        db.heartbeat_agent_task_attempt_at(
            &owner,
            &fixture.task_id,
            &fixture.task_attempt_id,
            &fixture.assignee,
            &fixture.task_attempt_fence,
            fixture.task_attempt_controller_generation,
            initial_lease + 2,
        )
        .unwrap_err()
        .code(),
        "agent_task_attempt_stale",
        "a later Attempt permanently fences the old owner"
    );
}

#[test]
fn endpoint_continuation_pre_dispatch_carrier_replacement_advances_attempt_generation() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-endpoint-carrier.db")).unwrap();
    let owner = principal('f');
    let assignee = agent(&db, &owner, "endpoint-carrier-agent");
    let task_id = create_assigned_task(&db, &owner, &assignee, "endpoint-carrier-task");
    let now = wall_now_ms();
    let started = start(
        &db,
        &owner,
        &task_id,
        &assignee,
        "endpoint-carrier-attempt",
        now,
    );
    let execution = db
        .start_agent_task_endpoint_continuation_at(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            1,
            now + 1,
        )
        .unwrap();
    let endpoint_one = attach_wake_endpoint(
        &db,
        &owner,
        &assignee,
        "task-host-one",
        None,
        "task-endpoint-one",
    );
    let first_claim = db
        .claim_next_agent_wake(
            &owner,
            &assignee,
            &endpoint_one.endpoint_id,
            endpoint_one.controller_generation,
            "task_host_adapter",
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        db.read_agent_task(&owner, &task_id)
            .unwrap()
            .summary
            .latest_attempt
            .unwrap()
            .attempt_controller_generation,
        2
    );

    db.set_agent_endpoint_wake_capability(
        &owner,
        &assignee,
        &endpoint_one.endpoint_id,
        endpoint_one.controller_generation,
        false,
    )
    .unwrap();
    let released = db
        .agent_wake(&execution.execution.wake_id)
        .unwrap()
        .unwrap();
    assert_eq!(released.state, AgentWakeState::Pending);
    let replay_after_loss = db
        .start_agent_task_endpoint_continuation_at(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            1,
            now + 2,
        )
        .unwrap();
    assert_eq!(replay_after_loss.execution.endpoint_id, None);

    let endpoint_two = attach_wake_endpoint(
        &db,
        &owner,
        &assignee,
        "task-host-two",
        None,
        "task-endpoint-two",
    );
    let second_claim = db
        .claim_next_agent_wake(
            &owner,
            &assignee,
            &endpoint_two.endpoint_id,
            endpoint_two.controller_generation,
            "task_host_adapter",
        )
        .unwrap()
        .unwrap();
    assert_eq!(second_claim.wake.wake_id, first_claim.wake.wake_id);
    assert_eq!(
        db.read_agent_task(&owner, &task_id)
            .unwrap()
            .summary
            .latest_attempt
            .unwrap()
            .attempt_controller_generation,
        3,
        "each new pre-dispatch carrier claim must fence the previous Attempt carrier generation",
    );
}

#[test]
fn endpoint_continuation_post_fence_endpoint_loss_fences_old_attempt_controller() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-endpoint-post-fence-loss.db")).unwrap();
    let owner = principal('8');
    let assignee = agent(&db, &owner, "endpoint-post-fence-agent");
    let task_id = create_assigned_task(&db, &owner, &assignee, "endpoint-post-fence-task");
    let now = wall_now_ms();
    let started = start(
        &db,
        &owner,
        &task_id,
        &assignee,
        "endpoint-post-fence-attempt",
        now,
    );
    let execution = db
        .start_agent_task_endpoint_continuation_at(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            1,
            now + 1,
        )
        .unwrap();
    let endpoint = attach_wake_endpoint(
        &db,
        &owner,
        &assignee,
        "post-fence-host",
        None,
        "post-fence-endpoint",
    );
    let claim = db
        .claim_next_agent_wake(
            &owner,
            &assignee,
            &endpoint.endpoint_id,
            endpoint.controller_generation,
            "task_host_adapter",
        )
        .unwrap()
        .unwrap();
    db.prepare_agent_wake_dispatch(
        &owner,
        &assignee,
        &endpoint.endpoint_id,
        endpoint.controller_generation,
        &claim.wake.wake_id,
        &claim.attempt.attempt_id,
        &claim.claim_fence,
        &claim.consume_token,
    )
    .unwrap();
    let before_loss = db
        .read_agent_task(&owner, &task_id)
        .unwrap()
        .summary
        .latest_attempt
        .unwrap()
        .attempt_controller_generation;

    db.detach_agent_endpoint(&owner, &endpoint.endpoint_id)
        .unwrap();

    let wake = db
        .agent_wake(&execution.execution.wake_id)
        .unwrap()
        .unwrap();
    assert_eq!(wake.state, AgentWakeState::DeliveryUnknown);
    let task = db.read_agent_task(&owner, &task_id).unwrap();
    let after_loss = task
        .summary
        .latest_attempt
        .unwrap()
        .attempt_controller_generation;
    assert_eq!(after_loss, before_loss + 1);
    let stale = db
        .heartbeat_agent_task_attempt_at(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            before_loss,
            now + 2,
        )
        .unwrap_err();
    assert_eq!(stale.code(), "agent_task_attempt_stale");
}

#[test]
fn endpoint_continuation_retires_when_attempt_expires_before_host_dispatch() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-endpoint-expiry.db")).unwrap();
    let owner = principal('9');
    let assignee = agent(&db, &owner, "endpoint-expiry-agent");
    let task_id = create_assigned_task(&db, &owner, &assignee, "endpoint-expiry-task");
    let started = start(
        &db,
        &owner,
        &task_id,
        &assignee,
        "endpoint-expiry-attempt",
        T0 + 10,
    );
    let execution = db
        .start_agent_task_endpoint_continuation_at(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            1,
            T0 + 11,
        )
        .unwrap();
    let endpoint = attach_wake_endpoint(
        &db,
        &owner,
        &assignee,
        "late-task-host",
        None,
        "late-task-endpoint",
    );
    assert!(
        db.claim_next_agent_wake(
            &owner,
            &assignee,
            &endpoint.endpoint_id,
            endpoint.controller_generation,
            "task_host_adapter",
        )
        .unwrap()
        .is_none(),
        "expired Task Wake must retire before any Host carrier can claim it",
    );
    assert_eq!(
        db.agent_wake(&execution.execution.wake_id)
            .unwrap()
            .unwrap()
            .state,
        AgentWakeState::Retired
    );
    let task = db.read_agent_task(&owner, &task_id).unwrap();
    assert_eq!(task.summary.state, AgentTaskState::Ready);
    assert_eq!(
        task.summary.latest_attempt.as_ref().unwrap().state,
        AgentTaskAttemptState::Expired
    );

    let replay = db
        .start_agent_task_endpoint_continuation_at(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            1,
            wall_now_ms(),
        )
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.execution.wake_state, AgentWakeState::Retired);

    let second = db
        .start_agent_task_attempt(
            &owner,
            &task_id,
            &assignee,
            "endpoint-expiry-second-attempt",
        )
        .unwrap();
    assert_eq!(second.attempt.attempt_number, 2);
    assert_ne!(second.attempt.attempt_id, started.attempt.attempt_id);
}

#[test]
fn endpoint_continuation_and_coding_run_backends_are_mutually_exclusive() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-backend-exclusion.db")).unwrap();
    let owner = principal('a');
    let assignee = agent(&db, &owner, "backend-exclusion-agent");
    let now = wall_now_ms();

    let endpoint_task = create_assigned_task(&db, &owner, &assignee, "endpoint-first-task");
    let endpoint_attempt = start(
        &db,
        &owner,
        &endpoint_task,
        &assignee,
        "endpoint-first-attempt",
        now,
    );
    db.start_agent_task_endpoint_continuation_at(
        &owner,
        &endpoint_task,
        &endpoint_attempt.attempt.attempt_id,
        &assignee,
        &endpoint_attempt.attempt_fence,
        1,
        now + 1,
    )
    .unwrap();
    let coding_after_endpoint = db
        .agent_task_coding_run_start_context_at(
            &owner,
            "agent:special:reference-only",
            &endpoint_task,
            &endpoint_attempt.attempt.attempt_id,
            &assignee,
            &endpoint_attempt.attempt_fence,
            1,
            now + 2,
        )
        .unwrap_err();
    assert_eq!(
        coding_after_endpoint.code(),
        "agent_task_execution_backend_conflict"
    );

    let coding_task = create_assigned_task(&db, &owner, &assignee, "coding-first-task");
    let coding_attempt = start(
        &db,
        &owner,
        &coding_task,
        &assignee,
        "coding-first-attempt",
        now + 3,
    );
    let intent = coding_binding_intent("backend-exclusion-coding");
    prepare_coding_binding(
        &db,
        &owner,
        &coding_task,
        &assignee,
        &coding_attempt,
        &intent,
        now + 4,
    );
    let endpoint_after_coding = db
        .start_agent_task_endpoint_continuation_at(
            &owner,
            &coding_task,
            &coding_attempt.attempt.attempt_id,
            &assignee,
            &coding_attempt.attempt_fence,
            1,
            now + 5,
        )
        .unwrap_err();
    assert_eq!(
        endpoint_after_coding.code(),
        "agent_task_execution_backend_conflict"
    );
}

#[test]
fn endpoint_continuation_terminal_completion_retires_pre_dispatch_wake() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-endpoint-terminal.db")).unwrap();
    let owner = principal('b');
    let assignee = agent(&db, &owner, "endpoint-terminal-agent");
    let task_id = create_assigned_task(&db, &owner, &assignee, "endpoint-terminal-task");
    let now = wall_now_ms();
    let started = start(
        &db,
        &owner,
        &task_id,
        &assignee,
        "endpoint-terminal-attempt",
        now,
    );
    let execution = db
        .start_agent_task_endpoint_continuation_at(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            1,
            now + 1,
        )
        .unwrap();

    let completed = db
        .complete_agent_task_attempt_at(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            1,
            AgentTaskState::Succeeded,
            Some("completed without Host dispatch"),
            None,
            "endpoint-terminal-completion",
            now + 2,
        )
        .unwrap();
    assert_eq!(completed.task.state, AgentTaskState::Succeeded);
    assert_eq!(completed.attempt.state, AgentTaskAttemptState::Succeeded);
    assert_eq!(
        db.agent_wake(&execution.execution.wake_id)
            .unwrap()
            .unwrap()
            .state,
        AgentWakeState::Retired
    );
    let replay = db
        .start_agent_task_endpoint_continuation_at(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            1,
            now + 3,
        )
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.execution.wake_state, AgentWakeState::Retired);
}

#[test]
fn endpoint_continuation_consumed_wake_stays_consumed_after_task_completion_but_execution_is_terminal(
) {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("agent-task-endpoint-consumed-terminal.db")).unwrap();
    let owner = principal('c');
    let assignee = agent(&db, &owner, "endpoint-consumed-terminal-agent");
    let task_id = create_assigned_task(&db, &owner, &assignee, "endpoint-consumed-terminal-task");
    let now = wall_now_ms();
    let started = start(
        &db,
        &owner,
        &task_id,
        &assignee,
        "endpoint-consumed-terminal-attempt",
        now,
    );
    let execution = db
        .start_agent_task_endpoint_continuation_at(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            1,
            now + 1,
        )
        .unwrap();
    let endpoint = attach_wake_endpoint(
        &db,
        &owner,
        &assignee,
        "consumed-task-host",
        None,
        "consumed-task-endpoint",
    );
    let claim = db
        .claim_next_agent_wake(
            &owner,
            &assignee,
            &endpoint.endpoint_id,
            endpoint.controller_generation,
            "task_host_adapter",
        )
        .unwrap()
        .unwrap();
    db.prepare_agent_wake_dispatch(
        &owner,
        &assignee,
        &endpoint.endpoint_id,
        endpoint.controller_generation,
        &claim.wake.wake_id,
        &claim.attempt.attempt_id,
        &claim.claim_fence,
        &claim.consume_token,
    )
    .unwrap();
    db.complete_agent_wake_delivery(
        &owner,
        &assignee,
        &endpoint.endpoint_id,
        endpoint.controller_generation,
        &claim.wake.wake_id,
        &claim.attempt.attempt_id,
        &claim.claim_fence,
    )
    .unwrap();
    db.consume_agent_wake(
        &owner,
        &assignee,
        &endpoint.endpoint_id,
        endpoint.controller_generation,
        &claim.wake.wake_id,
        &claim.consume_token,
    )
    .unwrap();

    let completed = db
        .complete_agent_task_attempt_at(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &assignee,
            &started.attempt_fence,
            2,
            AgentTaskState::Succeeded,
            Some("completed after consumed Host continuation"),
            None,
            "endpoint-consumed-terminal-completion",
            now + 2,
        )
        .unwrap();
    assert_eq!(
        completed.task.execution_status,
        Some(AgentTaskExecutionStatus::Terminal)
    );
    assert_eq!(completed.attempt.state, AgentTaskAttemptState::Succeeded);
    assert_eq!(
        db.agent_wake(&execution.execution.wake_id)
            .unwrap()
            .unwrap()
            .state,
        AgentWakeState::Consumed,
        "Task completion must not rewrite a post-dispatch consumed Wake into pre-dispatch retirement"
    );
    let read = db.read_agent_task(&owner, &task_id).unwrap();
    assert_eq!(read.summary.state, AgentTaskState::Succeeded);
    assert_eq!(
        read.summary.execution_status,
        Some(AgentTaskExecutionStatus::Terminal)
    );
}

#[test]
fn expired_uncertain_task_wake_fences_old_token_and_allows_new_host_takeover() {
    assert_expired_unconsumed_task_wake_recovery(false, false);
}

#[test]
fn expired_accepted_task_wake_without_turn_receipt_allows_new_host_takeover() {
    assert_expired_unconsumed_task_wake_recovery(true, false);
}

#[test]
fn watchdog_recovers_expired_unknown_task_wake_without_host_acquire() {
    assert_expired_unconsumed_task_wake_recovery(false, true);
}

#[test]
fn watchdog_recovers_expired_accepted_task_wake_without_host_acquire() {
    assert_expired_unconsumed_task_wake_recovery(true, true);
}

fn assert_expired_unconsumed_task_wake_recovery(accepted: bool, watchdog: bool) {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("expired-unconsumed-task-wake.db");
    let db = Database::open(&path).unwrap();
    let owner = principal('b');
    let start_at = wall_now_ms();
    let fixture =
        prepared_endpoint_takeover_fixture(&db, &owner, "unconsumed-task-recovery", start_at);
    let finish = if accepted {
        Database::complete_agent_wake_delivery_at
    } else {
        Database::mark_agent_wake_delivery_unknown_at
    };
    finish(
        &db,
        &owner,
        &fixture.assignee,
        &fixture.endpoint_id,
        fixture.endpoint_controller_generation,
        &fixture.wake_id,
        &fixture.wake_attempt_id,
        &fixture.wake_claim_fence,
        start_at + 2,
    )
    .unwrap();
    let unconsumed_state = if accepted {
        AgentWakeState::Delivered
    } else {
        AgentWakeState::DeliveryUnknown
    };
    assert_eq!(
        db.agent_wake(&fixture.wake_id).unwrap().unwrap().state,
        unconsumed_state,
    );

    // Even if an uncertain Host dispatch looks old, the source execution
    // remains authoritative until its own Attempt lease actually expires.
    let stale_at = wall_now_ms() - super::agent_wake::STALE_TASK_DELIVERY_UNKNOWN_MS - 1_000;
    db.conn_for_tests()
        .execute(
            "UPDATE wc_agent_wakes SET updated_at_unix_ms = ?2 WHERE wake_id = ?1",
            rusqlite::params![fixture.wake_id, stale_at],
        )
        .unwrap();
    assert!(db
        .bootstrap_agent_conversation(
            &owner,
            &fixture.assignee,
            &fixture.endpoint_id,
            fixture.endpoint_controller_generation,
            None,
            Some(&fixture.wake_id),
        )
        .unwrap()
        .wake
        .is_some());
    assert!(db
        .claim_next_agent_wake(
            &owner,
            &fixture.assignee,
            &fixture.endpoint_id,
            fixture.endpoint_controller_generation,
            "mcp_app",
        )
        .unwrap()
        .is_none());
    assert_eq!(
        db.agent_wake(&fixture.wake_id).unwrap().unwrap().state,
        unconsumed_state,
    );

    // Model a lost Host turn whose 5-minute one-shot dispatch grace has
    // expired. This does not assert that an unknown dispatch was delivered.
    db.conn_for_tests()
        .execute(
            "UPDATE wc_agent_task_attempts
             SET lease_expires_at_unix_ms = ?2
             WHERE attempt_id = ?1 AND state = 'active'",
            rusqlite::params![fixture.task_attempt_id, wall_now_ms() - 1],
        )
        .unwrap();
    let goal=db.create_goal(&owner,NewGoal{
        title:"Recover unconsumed Goal".into(),objective:"Resume the original task".into(),
        controller_agent_id:Some(fixture.assignee.clone()),completion_conditions:vec![],steps:vec![],
        idempotency_key:"unknown-task-recovery-goal".into(),
    }).unwrap().goal.summary.goal_id;
    db.associate_goal_agent_task(&owner,&goal,&fixture.task_id,"unknown-task-recovery-goal-link").unwrap();
    let observed=db.reconnect_goal_recovery_candidates(&owner,&fixture.assignee,wall_now_ms()).unwrap().observations.pop().unwrap();
    // Even an expired source lease cannot bypass the Host grace window.
    db.conn_for_tests().execute("UPDATE wc_agent_wakes SET updated_at_unix_ms=?2 WHERE wake_id=?1",
        rusqlite::params![fixture.wake_id,wall_now_ms()]).unwrap();
    assert!(db.recover_unconsumed_goal_attempt(&observed,wall_now_ms()).unwrap().is_none());
    db.conn_for_tests().execute("UPDATE wc_agent_wakes SET updated_at_unix_ms=?2 WHERE wake_id=?1",
        rusqlite::params![fixture.wake_id,stale_at]).unwrap();
    // The read-only Host bootstrap must stop showing the obsolete Wake even
    // before the canonical claim path performs transactional retirement.
    assert!(db
        .bootstrap_agent_conversation(
            &owner,
            &fixture.assignee,
            &fixture.endpoint_id,
            fixture.endpoint_controller_generation,
            None,
            Some(&fixture.wake_id),
        )
        .unwrap()
        .wake
        .is_none());
    assert!(db
        .bootstrap_agent_conversation(
            &owner,
            &fixture.assignee,
            &fixture.endpoint_id,
            fixture.endpoint_controller_generation,
            None,
            None,
        )
        .unwrap()
        .wake
        .is_none());
    if watchdog {
        let recovered=db.recover_unconsumed_goal_attempt(&observed,wall_now_ms()).unwrap();
        assert_eq!(recovered,Some(fixture.assignee.clone()));
        assert_eq!(db.agent_wake(&fixture.wake_id).unwrap().unwrap().state,AgentWakeState::Retired);
        assert!(db.consume_agent_wake(&owner,&fixture.assignee,&fixture.endpoint_id,
            fixture.endpoint_controller_generation,&fixture.wake_id,&fixture.consume_token).is_err());
        assert!(db.recover_unconsumed_goal_attempt(&observed,wall_now_ms()).unwrap().is_none());
        let task=db.read_agent_task(&owner,&fixture.task_id).unwrap();
        assert_eq!(task.summary.latest_attempt.unwrap().attempt_number,2);
        let claim=db.claim_next_agent_wake(&owner,&fixture.assignee,&fixture.endpoint_id,
            fixture.endpoint_controller_generation,"mcp_app").unwrap().expect("successor Wake");
        assert_ne!(claim.wake.wake_id,fixture.wake_id);
        return;
    }
    assert!(db
        .claim_next_agent_wake(
            &owner,
            &fixture.assignee,
            &fixture.endpoint_id,
            fixture.endpoint_controller_generation,
            "mcp_app",
        )
        .unwrap()
        .is_none());

    assert_eq!(
        db.agent_wake(&fixture.wake_id).unwrap().unwrap().state,
        AgentWakeState::Retired,
    );
    assert_eq!(
        db.agent_wake_attempts(&fixture.wake_id).unwrap()[0].state,
        super::agent_wake::AgentWakeAttemptState::Revoked,
    );
    assert!(
        !db.has_consumed_agent_wake(
            &owner,
            &fixture.assignee,
            &fixture.endpoint_id,
            fixture.endpoint_controller_generation,
            &fixture.wake_id,
        )
        .unwrap(),
        "retirement must never be reported as model takeover"
    );
    assert_eq!(
        db.read_agent_task(&owner, &fixture.task_id)
            .unwrap()
            .summary
            .state,
        AgentTaskState::Ready,
    );
    // Retired exact Host tokens must never ACK or revive an expired Attempt.
    assert!(db
        .consume_agent_wake(
            &owner,
            &fixture.assignee,
            &fixture.endpoint_id,
            fixture.endpoint_controller_generation,
            &fixture.wake_id,
            &fixture.consume_token,
        )
        .is_err());

    // A new, separately fenced Attempt can now be delivered and exactly
    // consumed; this is not a replay of the old outcome-unknown Host message.
    let next = start(
        &db,
        &owner,
        &fixture.task_id,
        &fixture.assignee,
        "unknown-task-recovery-successor",
        wall_now_ms(),
    );
    assert_eq!(next.attempt.attempt_number, 2);
    let execution = db
        .start_agent_task_endpoint_continuation_at(
            &owner,
            &fixture.task_id,
            &next.attempt.attempt_id,
            &fixture.assignee,
            &next.attempt_fence,
            next.attempt.attempt_controller_generation,
            wall_now_ms(),
        )
        .unwrap();
    let claim = db
        .claim_next_agent_wake(
            &owner,
            &fixture.assignee,
            &fixture.endpoint_id,
            fixture.endpoint_controller_generation,
            "mcp_app",
        )
        .unwrap()
        .expect("new Task Wake must no longer be starved");
    assert_eq!(claim.wake.wake_id, execution.execution.wake_id);
    db.prepare_agent_wake_dispatch(
        &owner,
        &fixture.assignee,
        &fixture.endpoint_id,
        fixture.endpoint_controller_generation,
        &claim.wake.wake_id,
        &claim.attempt.attempt_id,
        &claim.claim_fence,
        &claim.consume_token,
    )
    .unwrap();
    db.consume_agent_wake(
        &owner,
        &fixture.assignee,
        &fixture.endpoint_id,
        fixture.endpoint_controller_generation,
        &claim.wake.wake_id,
        &claim.consume_token,
    )
    .unwrap();
    assert_eq!(
        db.agent_wake(&claim.wake.wake_id).unwrap().unwrap().state,
        AgentWakeState::Consumed,
    );
    assert!(db
        .has_consumed_agent_wake(
            &owner,
            &fixture.assignee,
            &fixture.endpoint_id,
            fixture.endpoint_controller_generation,
            &claim.wake.wake_id,
        )
        .unwrap());
    assert_eq!(
        db.agent_wake(&fixture.wake_id).unwrap().unwrap().state,
        AgentWakeState::Retired,
    );
}

/// A stale uncertain Task dispatch cannot consume the next Attempt's 60s
/// lease while it owns the single-flight Host slot. Exact old consume is
/// revoked after its source Attempt expires and the safety window elapses.
#[test]
fn queued_task_attempt_survives_older_uncertain_task_wake_then_consumes_once() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("queued-behind-task-unknown.db")).unwrap();
    let owner = principal('f');
    let now = wall_now_ms();
    let old = prepared_endpoint_takeover_fixture(&db, &owner, "old-task-slot", now);
    db.mark_agent_wake_delivery_unknown_at(
        &owner,
        &old.assignee,
        &old.endpoint_id,
        old.endpoint_controller_generation,
        &old.wake_id,
        &old.wake_attempt_id,
        &old.wake_claim_fence,
        now + 2,
    )
    .unwrap();

    let task_id = create_assigned_task(&db, &owner, &old.assignee, "next-task-after-unknown");
    let started = start(
        &db,
        &owner,
        &task_id,
        &old.assignee,
        "next-task-queued",
        now + 3,
    );
    let next = db
        .start_agent_task_endpoint_continuation_at(
            &owner,
            &task_id,
            &started.attempt.attempt_id,
            &old.assignee,
            &started.attempt_fence,
            started.attempt.attempt_controller_generation,
            now + 4,
        )
        .unwrap();
    let queued_lease = attempt_lease_expires_at(&db, &started.attempt.attempt_id);
    assert!(queued_lease > now + 20 * 60_000);
    assert!(db
        .claim_next_agent_wake(
            &owner,
            &old.assignee,
            &old.endpoint_id,
            old.endpoint_controller_generation,
            "mcp_app"
        )
        .unwrap()
        .is_none());
    assert_eq!(
        db.agent_wake(&next.execution.wake_id)
            .unwrap()
            .unwrap()
            .state,
        AgentWakeState::Pending
    );

    // Existing execution is terminal before safety retirement, not
    // silently promoted by this successor or a fabricated Host ACK.
    db.conn_for_tests()
        .execute(
            "UPDATE wc_agent_task_attempts SET lease_expires_at_unix_ms = ?2
         WHERE attempt_id = ?1 AND state = 'active'",
            params![old.task_attempt_id, now - 1],
        )
        .unwrap();
    db.conn_for_tests()
        .execute(
            "UPDATE wc_agent_wakes SET updated_at_unix_ms = ?2 WHERE wake_id = ?1",
            params![
                old.wake_id,
                now - super::agent_wake::STALE_TASK_DELIVERY_UNKNOWN_MS - 1_000
            ],
        )
        .unwrap();
    let claimed = db
        .claim_next_agent_wake(
            &owner,
            &old.assignee,
            &old.endpoint_id,
            old.endpoint_controller_generation,
            "mcp_app",
        )
        .unwrap()
        .expect("new valid Task Wake must take over after safe retirement");
    assert_eq!(claimed.wake.wake_id, next.execution.wake_id);
    assert_eq!(
        db.agent_wake(&old.wake_id).unwrap().unwrap().state,
        AgentWakeState::Retired
    );
    assert!(
        db.consume_agent_wake(
            &owner,
            &old.assignee,
            &old.endpoint_id,
            old.endpoint_controller_generation,
            &old.wake_id,
            &old.consume_token
        )
        .is_err(),
        "late old uncertain Host turn cannot consume the revoked fence"
    );
    let dispatch_lease = attempt_lease_expires_at(&db, &started.attempt.attempt_id);
    assert!(dispatch_lease < queued_lease);
    assert!(dispatch_lease > wall_now_ms() + 4 * 60_000);
    db.prepare_agent_wake_dispatch(
        &owner,
        &old.assignee,
        &old.endpoint_id,
        old.endpoint_controller_generation,
        &claimed.wake.wake_id,
        &claimed.attempt.attempt_id,
        &claimed.claim_fence,
        &claimed.consume_token,
    )
    .unwrap();
    db.consume_agent_wake(
        &owner,
        &old.assignee,
        &old.endpoint_id,
        old.endpoint_controller_generation,
        &claimed.wake.wake_id,
        &claimed.consume_token,
    )
    .unwrap();
    assert_eq!(
        db.agent_wake(&claimed.wake.wake_id).unwrap().unwrap().state,
        AgentWakeState::Consumed
    );
    assert!(
        attempt_lease_expires_at(&db, &started.attempt.attempt_id) > wall_now_ms() + 29 * 60_000
    );
}

#[test]
fn execution_progress_real_consumed_wake_and_diagnostics() {
    use crate::ExecutionProgressState::*;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("execution-progress.db");
    let db = Database::open(&path).unwrap();
    let owner = principal('1');
    let fixture = dispatched_endpoint_takeover_fixture(&db, &owner, "progress-watchdog", wall_now_ms());
    let goal_id = db.create_goal(
        &owner,
        NewGoal {
            completion_conditions: vec![],
            steps: vec![],
            title: "Execution progress".into(),
            objective: "Observe a real consumed attempt without changing execution authority.".into(),
            controller_agent_id: Some(fixture.assignee.clone()),
            idempotency_key: "progress-goal".into(),
        },
    ).unwrap().goal.summary.goal_id;
    db.associate_goal_agent_task(&owner, &goal_id, &fixture.task_id, "progress-task").unwrap();
    let session = "wc_sess_1234567890abcdef";
    db.associate_goal_workflow_session(&owner, &goal_id, session, "progress-session").unwrap();
    let before = wall_now_ms();
    let unconsumed = db.execution_progress_page(before, None).unwrap().observations.pop().unwrap();
    assert_eq!(unconsumed.state, AwaitingHost);
    assert!(unconsumed.wake_consumed_at_ms.is_none());
    assert_eq!(db.execution_progress_page(before + 90_000, None).unwrap().observations[0].state, WakeUnconsumed);
    db.consume_agent_wake(
        &owner, &fixture.assignee, &fixture.endpoint_id,
        fixture.endpoint_controller_generation, &fixture.wake_id, &fixture.consume_token,
    ).unwrap();
    let now = wall_now_ms();
    let initial = db.execution_progress_page(now, None).unwrap().observations.pop().unwrap();
    assert_eq!(initial.state, AwaitingEvidence);
    assert_eq!(initial.attempt_id, fixture.task_attempt_id);
    assert!(db.goal_execution_progress(&principal('2'), &goal_id, now).unwrap().is_none());
    assert_eq!(db.goal_execution_progress(&owner, &goal_id, now).unwrap(), Some(initial.clone()));
    assert_eq!(initial.state_with_active_project_jobs(1), ActiveProjectJobs);
    let consumed = initial.wake_consumed_at_ms.unwrap();
    assert_eq!(db.execution_progress_page(consumed + 90_000, None).unwrap().observations[0].state, NoObservedStart);
    {
        let conn = db.lock_connection(crate::StoreDomain::Audit);
        conn.execute("INSERT INTO action_sessions (session_id,status,created_at,updated_at) VALUES ('progress-audit','active',0,0)", []).unwrap();
        for (id, op, at) in [
            ("status", "get_runtime_status", consumed + 90_000),
            ("heartbeat", "heartbeat_agent_task_attempt", consumed + 91_000),
        ] {
            conn.execute("INSERT INTO action_events (event_id,session_id,started_at,ended_at,duration_ms,endpoint,operation,action_name,project,status,changed_files_json,ids_json,summary_json,window_ended_at_ms,window_meaningful)
                VALUES (?1,'progress-audit',0,0,0,'/mcp',?2,'toolsCall','agent:special:reference-only','success','[]','{}','{}',?3,1)", params![id,op,at]).unwrap();
            conn.execute("INSERT INTO action_event_workflow_links (event_id,workflow_session_id,workflow_session_relation,project,linked_at_ms)
                VALUES (?1,?2,'recording','agent:special:reference-only',?3)", params![id,session,at]).unwrap();
        }
    }
    assert_eq!(db.execution_progress_page(consumed + 92_000, None).unwrap().observations[0].state, NoObservedStart);
    // A resumed Goal keeps its earlier Session correlations for audit history.
    let resumed_session = "wc_sess_fedcba0987654321";
    db.associate_goal_workflow_session(&owner, &goal_id, resumed_session, "progress-resumed-session").unwrap();
    assert_eq!(db.execution_progress_page(consumed + 92_000, None).unwrap().observations[0].state, NoObservedStart);
    {
        let conn = db.lock_connection(crate::StoreDomain::Audit);
        let at = consumed + 93_000;
        conn.execute("INSERT INTO action_events (event_id,session_id,started_at,ended_at,duration_ms,endpoint,operation,action_name,project,status,changed_files_json,ids_json,summary_json,window_ended_at_ms,window_meaningful)
            VALUES ('work','progress-audit',0,0,0,'/mcp','edit_project_files','toolsCall','agent:special:reference-only','success','[]','{}','{}',?1,1)", params![at]).unwrap();
        conn.execute("INSERT INTO action_event_workflow_links (event_id,workflow_session_id,workflow_session_relation,project,linked_at_ms)
            VALUES ('work',?1,'recording','agent:special:reference-only',?2)", params![resumed_session,at]).unwrap();
    }
    let recent = db.execution_progress_page(consumed + 94_000, None).unwrap().observations.pop().unwrap();
    assert_eq!(recent.state, RecentExecutionEvidence);
    assert_eq!(recent.last_correlated_execution_at_ms, Some(consumed + 93_000));
    assert_eq!(db.execution_progress_page(consumed + 273_000, None).unwrap().observations[0].state, NoRecentExecutionEvidence);
    assert_eq!(db.execution_progress_page(consumed + 600_000, None).unwrap().observations[0].state, CheckpointOverdue);
    assert_eq!(attempt_lease_expires_at(&db, &fixture.task_attempt_id), initial.lease_expires_at_ms);
    drop(db);
    let db = Database::open(&path).unwrap();
    assert_eq!(db.execution_progress_page(consumed + 94_000, None).unwrap().observations[0], recent);
    let expired = db.execution_progress_page(initial.lease_expires_at_ms, None).unwrap().observations.pop().unwrap();
    assert_eq!(expired.state, ConsumedAttemptExpired);
    assert!(db.recover_unconsumed_goal_attempt(&expired,initial.lease_expires_at_ms).unwrap().is_none());
    assert!(db.recover_fenced_consumed_goal_attempt(&expired,initial.lease_expires_at_ms).unwrap().is_none(),
        "legacy consumed Wake must not be retroactively declared protected");
    assert!(db.reconnect_goal_recovery_candidates(&owner,&fixture.assignee,initial.lease_expires_at_ms).unwrap().observations.is_empty());
    assert_eq!(expired.state_with_active_project_jobs(1), ActiveProjectJobs);
    // The canonical expiry transition persists Ready, not Active. The
    // watchdog must still report the latest expired Endpoint Attempt.
    {
        let conn = db.lock_connection(crate::StoreDomain::AgentTask);
        conn.execute("UPDATE wc_agent_task_attempts SET state='expired',terminal_at_unix_ms=?1 WHERE attempt_id=?2",
            params![initial.lease_expires_at_ms, fixture.task_attempt_id]).unwrap();
        conn.execute("UPDATE wc_agent_tasks SET state='ready' WHERE task_id=?1",[&fixture.task_id]).unwrap();
    }
    assert_eq!(db.execution_progress_page(initial.lease_expires_at_ms, None).unwrap().observations[0].state, ConsumedAttemptExpired);
    assert_eq!(attempt_lease_expires_at(&db, &fixture.task_attempt_id), initial.lease_expires_at_ms);
}

#[test]
fn watchdog_bounds_repeated_delivered_unconsumed_wakes_across_restart() {
    use crate::ExecutionProgressState::*;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("watchdog-delivered-retry-budget.db");
    let db = Database::open(&path).unwrap();
    let owner = principal('b');
    let fixture = prepared_endpoint_takeover_fixture(
        &db, &owner, "delivered-retry-budget", wall_now_ms(),
    );
    let goal = db.create_goal(&owner, NewGoal {
        title: "Recover delivered Goal".into(),
        objective: "Resume the original task".into(),
        controller_agent_id: Some(fixture.assignee.clone()),
        completion_conditions: vec![],
        steps: vec![],
        idempotency_key: "delivered-retry-budget-goal".into(),
    }).unwrap().goal.summary.goal_id;
    db.associate_goal_agent_task(&owner, &goal, &fixture.task_id,
        "delivered-retry-budget-link").unwrap();

    let mut wake = fixture.wake_id.clone();
    let mut wake_attempt = fixture.wake_attempt_id.clone();
    let mut claim_fence = fixture.wake_claim_fence.clone();
    let mut token = fixture.consume_token.clone();
    let mut attempt = fixture.task_attempt_id.clone();

    for round in 1..=3 {
        let now = wall_now_ms();
        db.complete_agent_wake_delivery_at(&owner, &fixture.assignee, &fixture.endpoint_id,
            fixture.endpoint_controller_generation, &wake, &wake_attempt, &claim_fence, now).unwrap();
        let live = db.execution_progress_page(now, None).unwrap().observations.pop().unwrap();
        assert!(db.recover_unconsumed_goal_attempt(&live, now).unwrap().is_none(),
            "a delivered Wake must retain its live dispatch lease");

        let stale_at = now - super::agent_wake::STALE_TASK_DELIVERY_UNKNOWN_MS - 1;
        {
            let conn = db.conn_for_tests();
            conn.execute("UPDATE wc_agent_wakes SET updated_at_unix_ms=?2 WHERE wake_id=?1",
                params![wake, stale_at]).unwrap();
            conn.execute("UPDATE wc_agent_task_attempts SET lease_expires_at_unix_ms=?2 WHERE attempt_id=?1",
                params![attempt, now - 1]).unwrap();
        }
        let observed = db.execution_progress_page(now, None).unwrap().observations.pop().unwrap();
        assert_eq!(observed.attempt_id, attempt);
        assert!(db.consume_agent_wake(&owner, &fixture.assignee, &fixture.endpoint_id,
            fixture.endpoint_controller_generation, &wake, &token).is_err(),
            "a late Goal receipt cannot acknowledge an expired execution");
        if round == 3 {
            assert_eq!(observed.state, UnconsumedRecoveryExhausted);
            assert!(db.recover_unconsumed_goal_attempt(&observed, now).unwrap().is_none());
            assert_eq!(db.agent_wake(&wake).unwrap().unwrap().state, AgentWakeState::Retired);
            assert!(db.consume_agent_wake(&owner, &fixture.assignee, &fixture.endpoint_id,
                fixture.endpoint_controller_generation, &wake, &token).is_err());
            drop(db);
            let reopened = Database::open(&path).unwrap();
            let after = reopened.execution_progress_page(wall_now_ms(), None).unwrap().observations.pop().unwrap();
            assert_eq!(after.state, UnconsumedRecoveryExhausted);
            assert!(reopened.recover_unconsumed_goal_attempt(&after, wall_now_ms()).unwrap().is_none());
            let total: i64 = reopened.conn_for_tests().query_row(
                "SELECT COUNT(*) FROM wc_agent_task_attempts WHERE task_id=?1",
                [&fixture.task_id], |r| r.get(0)).unwrap();
            assert_eq!(total, 3, "restart and repeated scans cannot allocate another Attempt");
            return;
        }

        assert_eq!(observed.state, AttemptExpired);
        assert_eq!(db.recover_unconsumed_goal_attempt(&observed, now).unwrap(),
            Some(fixture.assignee.clone()));
        assert!(db.recover_unconsumed_goal_attempt(&observed, now).unwrap().is_none(),
            "a stale observation cannot allocate a second successor");
        assert_eq!(db.agent_wake(&wake).unwrap().unwrap().state, AgentWakeState::Retired);
        assert!(db.consume_agent_wake(&owner, &fixture.assignee, &fixture.endpoint_id,
            fixture.endpoint_controller_generation, &wake, &token).is_err(),
            "a delayed predecessor must not consume after replacement");
        let next = db.read_agent_task(&owner, &fixture.task_id).unwrap().summary.latest_attempt.unwrap();
        assert_ne!(next.attempt_id, attempt);
        attempt = next.attempt_id;
        let claim = db.claim_next_agent_wake(&owner, &fixture.assignee, &fixture.endpoint_id,
            fixture.endpoint_controller_generation, "mcp_app").unwrap().unwrap();
        assert_ne!(claim.wake.wake_id, wake);
        wake = claim.wake.wake_id;
        wake_attempt = claim.attempt.attempt_id;
        claim_fence = claim.claim_fence;
        token = claim.consume_token;
        db.prepare_agent_wake_dispatch_at(&owner, &fixture.assignee, &fixture.endpoint_id,
            fixture.endpoint_controller_generation, &wake, &wake_attempt, &claim_fence, &token,
            wall_now_ms()).unwrap();
    }
}

#[test]
fn watchdog_requeues_expired_unconsumed_goal_wake_once() {
    assert_watchdog_requeue(true);
}

#[test]
fn watchdog_recovers_expired_unbound_goal_attempt_once() {
    assert_watchdog_requeue(false);
}

fn assert_watchdog_requeue(bind_wake: bool) {
    use crate::ExecutionProgressState::*;
    let temp=tempfile::tempdir().unwrap();
    let path=temp.path().join("watchdog-requeue.db");
    let db=Database::open(&path).unwrap();
    let owner=principal('4');
    let agent=agent(&db,&owner,"watchdog-requeue-agent");
    let task=create_assigned_task(&db,&owner,&agent,"watchdog-requeue-task");
    let started_at=wall_now_ms();
    let started=start(&db,&owner,&task,&agent,"watchdog-requeue-first",started_at);
    let execution=bind_wake.then(||db.start_agent_task_endpoint_continuation_at(
        &owner,&task,&started.attempt.attempt_id,&agent,&started.attempt_fence,
        started.attempt.attempt_controller_generation,started_at).unwrap().execution);
    let goal=db.create_goal(&owner,NewGoal{
        title:"Recover Goal".into(),objective:"Resume the same Goal".into(),
        controller_agent_id:Some(agent.clone()),completion_conditions:vec![],steps:vec![],
        idempotency_key:"watchdog-requeue-goal".into(),
    }).unwrap().goal.summary.goal_id;
    db.associate_goal_agent_task(&owner,&goal,&task,"watchdog-requeue-link").unwrap();
    let expiry=started.attempt.lease_expires_at_unix_ms;
    if !bind_wake {
        assert!(db.execution_progress_page(expiry-1,None).unwrap().observations.is_empty());
    }
    assert!(db.reconnect_goal_recovery_candidates(&owner,&agent,expiry-1).unwrap().observations.is_empty());
    assert!(db.reconnect_goal_recovery_candidates(&principal('5'),&agent,expiry).unwrap().observations.is_empty());
    assert!(db.reconnect_goal_recovery_candidates(&owner,"wrong-agent",expiry).unwrap().observations.is_empty());
    let observation=db.reconnect_goal_recovery_candidates(&owner,&agent,expiry).unwrap().observations.pop().unwrap();
    assert_eq!(observation,db.execution_progress_page(expiry,None).unwrap().observations.pop().unwrap());
    assert_eq!(observation.state,AttemptExpired);
    assert!(db.recover_unconsumed_goal_attempt(&observation,expiry).unwrap().is_none(),"Host offline");
    let endpoint=attach_wake_endpoint(&db,&owner,&agent,"ChatGPT",Some("watchdog-requeue-view"),"watchdog-requeue-endpoint");
    assert!(endpoint.lease_expires_at_unix_ms>expiry);
    assert!(db.recover_unconsumed_goal_attempt(&observation,expiry-1).unwrap().is_none(),"old lease still valid");
    let mut stale=observation.clone();stale.attempt_controller_generation+=1;
    assert!(db.recover_unconsumed_goal_attempt(&stale,expiry).unwrap().is_none());
    assert_eq!(db.recover_unconsumed_goal_attempt(&observation,expiry).unwrap(),Some(agent.clone()));
    if let Some(execution)=execution {
        assert_eq!(db.agent_wake(&execution.wake_id).unwrap().unwrap().state,AgentWakeState::Retired);
    }
    drop(db);
    let db=Database::open(&path).unwrap();
    assert!(db.recover_unconsumed_goal_attempt(&observation,expiry+1).unwrap().is_none());
    let next=db.execution_progress_page(expiry+1,None).unwrap().observations.pop().unwrap();
    assert_ne!(next.attempt_id,observation.attempt_id);
    assert_eq!(next.state,AwaitingHost);
    assert_eq!(next.task_id,task);
    assert!(db.reconnect_goal_recovery_candidates(&owner,&agent,expiry+1).unwrap().observations.is_empty());
    let conn=db.conn_for_tests();
    let total:i64=conn.query_row("SELECT COUNT(*) FROM wc_agent_task_attempts WHERE task_id=?1",[&task],|r|r.get(0)).unwrap();
    assert_eq!(total,2);
}
