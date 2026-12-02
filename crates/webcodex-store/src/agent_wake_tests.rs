use super::agent_task::NewAgentTask;
use super::agent_wake::{AgentWakeAttemptState, AgentWakeState};
const STALE_INBOX_DELIVERY_UNKNOWN_MS: i64 = 15 * 60_000;
use super::communication::{
    ConversationAccess, NewAgentEndpoint, NewAgentIdentity, NewConversation, NewConversationMessage,
};
use super::store_primitives::now_unix_ms;
use super::store_primitives::CommunicationPrincipal;
use super::Database;
use rusqlite::params;

#[test]
fn latest_wake_lookup_avoids_history_sort_after_open_and_upgrade() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("latest-wake-index.db");
    let db = Database::open(&path).unwrap();

    let check_plan = |db: &Database| {
        let conn = db.conn_for_tests();
        // These are the two latest-Wake projections used by Agent inventory.
        for column in ["wake_id", "state"] {
            let sql = format!(
                "EXPLAIN QUERY PLAN SELECT {column} FROM wc_agent_wakes
                 WHERE target_agent_id = ?1
                 ORDER BY created_at_unix_ms DESC, wake_id DESC LIMIT 1"
            );
            let plan = conn
                .prepare(&sql)
                .unwrap()
                .query_map(["agent"], |row| row.get::<_, String>(3))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap();
            assert!(
                plan.iter().any(|line| line.contains("SEARCH"))
                    && !plan.iter().any(|line| line.contains("TEMP B-TREE")),
                "latest {column} must seek without sorting history: {plan:?}"
            );
        }
    };
    check_plan(&db);
    // Simulate a database created before the additional index existed.
    db.conn_for_tests()
        .execute_batch("DROP INDEX idx_wc_agent_wakes_target_created")
        .unwrap();
    drop(db);
    let reopened = Database::open(&path).unwrap();
    check_plan(&reopened);
}

#[derive(Clone)]
struct Fixture {
    owner: CommunicationPrincipal,
    #[allow(dead_code)]
    sender_agent_id: String,
    receiver_agent_id: String,
    conversation_id: String,
}

fn principal(hex: char) -> CommunicationPrincipal {
    CommunicationPrincipal {
        kind: "user".to_string(),
        digest: format!("wc_commprincipal_{}", hex.to_string().repeat(64)),
    }
}

fn create_fixture(db: &Database, hex: char) -> Fixture {
    let owner = principal(hex);
    let sender = db
        .create_agent_identity(
            &owner,
            NewAgentIdentity {
                handle: "wake-sender".to_string(),
                display_name: "Wake Sender".to_string(),
                description: "sender durable description".to_string(),
                specialty_labels: vec!["sender-specialty".to_string()],
                idempotency_key: "wake-sender-agent".to_string(),
            },
        )
        .unwrap()
        .agent;
    let receiver = db
        .create_agent_identity(
            &owner,
            NewAgentIdentity {
                handle: "wake-receiver".to_string(),
                display_name: "Wake Receiver".to_string(),
                description: "receiver durable description".to_string(),
                specialty_labels: vec!["receiver-specialty".to_string()],
                idempotency_key: "wake-receiver-agent".to_string(),
            },
        )
        .unwrap()
        .agent;
    let conversation_id = db
        .create_conversation(
            &owner,
            NewConversation {
                title: Some("Wake architecture room".to_string()),
                agent_ids: vec![sender.agent_id.clone(), receiver.agent_id.clone()],
                idempotency_key: "wake-conversation".to_string(),
            },
        )
        .unwrap()
        .conversation
        .conversation
        .conversation_id;
    Fixture {
        owner,
        sender_agent_id: sender.agent_id,
        receiver_agent_id: receiver.agent_id,
        conversation_id,
    }
}

fn post_to_receiver(db: &Database, fixture: &Fixture, body: &str, key: &str) -> String {
    db.post_conversation_message(
        &fixture.owner,
        NewConversationMessage {
            conversation_id: fixture.conversation_id.clone(),
            body: body.to_string(),
            author_agent_id: None,
            endpoint_id: None,
            expected_controller_generation: None,
            recipient_agent_ids: Some(vec![fixture.receiver_agent_id.clone()]),
            reply_to: None,
            idempotency_key: Some(key.to_string()),
            wake_reply_id: None,
            reply_operation_index: None,
        },
    )
    .unwrap()
    .message
    .message_id
}

fn attach_wake_endpoint(
    db: &Database,
    fixture: &Fixture,
    host: &str,
    key: &str,
) -> super::communication::AgentEndpointRecord {
    db.attach_agent_endpoint(
        &fixture.owner,
        NewAgentEndpoint {
            agent_id: fixture.receiver_agent_id.clone(),
            host: host.to_string(),
            client_attachment_id: Some(format!("attachment-{key}")),
            wake_capable: true,
            idempotency_key: key.to_string(),
        },
    )
    .unwrap()
    .endpoint
}

fn wake_id_for(db: &Database, agent_id: &str) -> String {
    db.conn_for_tests()
        .query_row(
            "SELECT wake_id FROM wc_agent_wakes
             WHERE target_agent_id = ?1
             ORDER BY created_at_unix_ms, wake_id LIMIT 1",
            [agent_id],
            |row| row.get(0),
        )
        .unwrap()
}

fn queued_delivery_ids(db: &Database, agent_id: &str) -> Vec<String> {
    let conn = db.conn_for_tests();
    let mut statement = conn
        .prepare(
            "SELECT delivery_id FROM wc_agent_deliveries
             WHERE recipient_agent_id = ?1 AND state = 'queued'
             ORDER BY delivery_order",
        )
        .unwrap();
    statement
        .query_map([agent_id], |row| row.get(0))
        .unwrap()
        .collect::<Result<Vec<String>, _>>()
        .unwrap()
}

#[test]
fn inbox_wake_consume_does_not_modify_task_attempt_lease() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("inbox-consume-task-lease.db")).unwrap();
    let fixture = create_fixture(&db, 'b');
    let task_id = db
        .create_agent_task(
            &fixture.owner,
            NewAgentTask {
                title: "Unrelated active work".to_string(),
                instruction: "Keep the ordinary Attempt lease unchanged.".to_string(),
                assignee_agent_id: Some(fixture.receiver_agent_id.clone()),
                source_conversation_id: None,
                source_message_id: None,
                referenced_project_id: None,
                idempotency_key: "inbox-lease-task".to_string(),
            },
        )
        .unwrap()
        .task
        .summary
        .task_id;
    let started = db
        .start_agent_task_attempt(
            &fixture.owner,
            &task_id,
            &fixture.receiver_agent_id,
            "inbox-lease-attempt",
        )
        .unwrap();
    let initial_lease = started.attempt.lease_expires_at_unix_ms;

    post_to_receiver(&db, &fixture, "ordinary inbox wake", "inbox-lease-message");
    let endpoint = attach_wake_endpoint(&db, &fixture, "ChatGPT", "inbox-lease-endpoint");
    let claim = db
        .claim_next_agent_wake(
            &fixture.owner,
            &fixture.receiver_agent_id,
            &endpoint.endpoint_id,
            endpoint.controller_generation,
            "mcp_app",
        )
        .unwrap()
        .unwrap();
    assert_eq!(claim.wake.trigger_kind, "inbox_changed");
    db.prepare_agent_wake_dispatch(
        &fixture.owner,
        &fixture.receiver_agent_id,
        &endpoint.endpoint_id,
        endpoint.controller_generation,
        &claim.wake.wake_id,
        &claim.attempt.attempt_id,
        &claim.claim_fence,
        &claim.consume_token,
    )
    .unwrap();
    db.complete_agent_wake_delivery(
        &fixture.owner,
        &fixture.receiver_agent_id,
        &endpoint.endpoint_id,
        endpoint.controller_generation,
        &claim.wake.wake_id,
        &claim.attempt.attempt_id,
        &claim.claim_fence,
    )
    .unwrap();
    db.consume_agent_wake(
        &fixture.owner,
        &fixture.receiver_agent_id,
        &endpoint.endpoint_id,
        endpoint.controller_generation,
        &claim.wake.wake_id,
        &claim.consume_token,
    )
    .unwrap();

    assert_eq!(
        db.read_agent_task(&fixture.owner, &task_id)
            .unwrap()
            .summary
            .latest_attempt
            .unwrap()
            .lease_expires_at_unix_ms,
        initial_lease,
        "inbox_changed takeover must never promote an AgentTask lease"
    );
}

#[test]
fn stale_unknown_inbox_wake_yields_to_new_durable_work_without_resending_old_host_message() {
    assert_stale_unconsumed_inbox_yields(false);
}

#[test]
fn stale_accepted_inbox_wake_yields_to_new_durable_work_without_resending_old_host_message() {
    assert_stale_unconsumed_inbox_yields(true);
}

fn assert_stale_unconsumed_inbox_yields(accepted: bool) {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("inbox-host-wake-recovery.db")).unwrap();
    let fixture = create_fixture(&db, '8');
    post_to_receiver(
        &db,
        &fixture,
        "first durable request",
        "inbox-unknown-first",
    );
    let endpoint = attach_wake_endpoint(&db, &fixture, "ChatGPT", "inbox-unknown-endpoint");
    let old = db
        .claim_next_agent_wake(
            &fixture.owner,
            &fixture.receiver_agent_id,
            &endpoint.endpoint_id,
            endpoint.controller_generation,
            "mcp_app",
        )
        .unwrap()
        .unwrap();
    db.prepare_agent_wake_dispatch(
        &fixture.owner,
        &fixture.receiver_agent_id,
        &endpoint.endpoint_id,
        endpoint.controller_generation,
        &old.wake.wake_id,
        &old.attempt.attempt_id,
        &old.claim_fence,
        &old.consume_token,
    )
    .unwrap();
    let finish = if accepted {
        Database::complete_agent_wake_delivery
    } else {
        Database::mark_agent_wake_delivery_unknown
    };
    finish(
        &db,
        &fixture.owner,
        &fixture.receiver_agent_id,
        &endpoint.endpoint_id,
        endpoint.controller_generation,
        &old.wake.wake_id,
        &old.attempt.attempt_id,
        &old.claim_fence,
    )
    .unwrap();

    // A fresh human request is a separate pending Wake, not an implicit retry.
    post_to_receiver(&db, &fixture, "new durable request", "inbox-unknown-second");
    assert_eq!(
        queued_delivery_ids(&db, &fixture.receiver_agent_id).len(),
        2
    );
    assert_eq!(
        db.agent_wake(&old.wake.wake_id).unwrap().unwrap().state,
        if accepted { AgentWakeState::Delivered } else { AgentWakeState::DeliveryUnknown }
    );

    let current = now_unix_ms();
    db.conn_for_tests()
        .execute(
            "UPDATE wc_agent_wakes SET updated_at_unix_ms = ?2 WHERE wake_id = ?1",
            params![
                old.wake.wake_id,
                current - STALE_INBOX_DELIVERY_UNKNOWN_MS + 10_000
            ],
        )
        .unwrap();
    assert!(
        db.claim_next_agent_wake(
            &fixture.owner,
            &fixture.receiver_agent_id,
            &endpoint.endpoint_id,
            endpoint.controller_generation,
            "mcp_app",
        )
        .unwrap()
        .is_none(),
        "uncertain Host delivery must retain its grace and never be resent"
    );

    db.conn_for_tests()
        .execute(
            "UPDATE wc_agent_wakes SET updated_at_unix_ms = ?2 WHERE wake_id = ?1",
            params![
                old.wake.wake_id,
                current - STALE_INBOX_DELIVERY_UNKNOWN_MS - 10_000
            ],
        )
        .unwrap();
    let bootstrap = db
        .bootstrap_agent_conversation(
            &fixture.owner,
            &fixture.receiver_agent_id,
            &endpoint.endpoint_id,
            endpoint.controller_generation,
            None,
            None,
        )
        .unwrap();
    assert_ne!(bootstrap.wake.unwrap().wake_id, old.wake.wake_id);
    let stale_explicit = db
        .bootstrap_agent_conversation(
            &fixture.owner,
            &fixture.receiver_agent_id,
            &endpoint.endpoint_id,
            endpoint.controller_generation,
            None,
            Some(&old.wake.wake_id),
        )
        .unwrap();
    assert!(
        stale_explicit.wake.is_none(),
        "expired old Host projection must not take priority"
    );

    let successor = db
        .claim_next_agent_wake(
            &fixture.owner,
            &fixture.receiver_agent_id,
            &endpoint.endpoint_id,
            endpoint.controller_generation,
            "mcp_app",
        )
        .unwrap()
        .expect("new pending work must be able to proceed after bounded grace");
    assert_eq!(successor.wake.trigger_kind, "inbox_changed");
    assert_ne!(successor.wake.wake_id, old.wake.wake_id);
    assert_eq!(
        db.agent_wake(&old.wake.wake_id).unwrap().unwrap().state,
        AgentWakeState::Retired
    );
    assert_eq!(
        db.agent_wake_attempts(&old.wake.wake_id).unwrap()[0].state,
        AgentWakeAttemptState::Revoked
    );
    assert!(
        db.consume_agent_wake(
            &fixture.owner,
            &fixture.receiver_agent_id,
            &endpoint.endpoint_id,
            endpoint.controller_generation,
            &old.wake.wake_id,
            &old.consume_token,
        )
        .is_err(),
        "late old Host turn cannot consume a retired Wake"
    );
    assert_eq!(
        queued_delivery_ids(&db, &fixture.receiver_agent_id).len(),
        2,
        "no Inbox message may be dropped or silently consumed"
    );
}

#[test]
fn stale_unknown_inbox_wake_without_successor_keeps_old_host_token_and_queued_delivery() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("inbox-host-unknown-no-successor.db")).unwrap();
    let fixture = create_fixture(&db, '9');
    post_to_receiver(&db, &fixture, "no duplicate message", "inbox-only-first");
    let endpoint = attach_wake_endpoint(&db, &fixture, "ChatGPT", "inbox-only-endpoint");
    let old = db
        .claim_next_agent_wake(
            &fixture.owner,
            &fixture.receiver_agent_id,
            &endpoint.endpoint_id,
            endpoint.controller_generation,
            "mcp_app",
        )
        .unwrap()
        .unwrap();
    db.prepare_agent_wake_dispatch(
        &fixture.owner,
        &fixture.receiver_agent_id,
        &endpoint.endpoint_id,
        endpoint.controller_generation,
        &old.wake.wake_id,
        &old.attempt.attempt_id,
        &old.claim_fence,
        &old.consume_token,
    )
    .unwrap();
    db.mark_agent_wake_delivery_unknown(
        &fixture.owner,
        &fixture.receiver_agent_id,
        &endpoint.endpoint_id,
        endpoint.controller_generation,
        &old.wake.wake_id,
        &old.attempt.attempt_id,
        &old.claim_fence,
    )
    .unwrap();
    db.conn_for_tests()
        .execute(
            "UPDATE wc_agent_wakes SET updated_at_unix_ms = ?2 WHERE wake_id = ?1",
            params![
                old.wake.wake_id,
                now_unix_ms() - STALE_INBOX_DELIVERY_UNKNOWN_MS - 10_000
            ],
        )
        .unwrap();
    assert!(
        db.claim_next_agent_wake(
            &fixture.owner,
            &fixture.receiver_agent_id,
            &endpoint.endpoint_id,
            endpoint.controller_generation,
            "mcp_app",
        )
        .unwrap()
        .is_none(),
        "no successor means the uncertain Host dispatch cannot be retried"
    );
    assert_eq!(
        db.agent_wake(&old.wake.wake_id).unwrap().unwrap().state,
        AgentWakeState::DeliveryUnknown
    );
    assert_eq!(
        queued_delivery_ids(&db, &fixture.receiver_agent_id).len(),
        1
    );
    db.consume_agent_wake(
        &fixture.owner,
        &fixture.receiver_agent_id,
        &endpoint.endpoint_id,
        endpoint.controller_generation,
        &old.wake.wake_id,
        &old.consume_token,
    )
    .expect("a valid late exact Host turn retains its consume authority");
}

#[test]
fn old_unknown_inbox_dispatch_cannot_starve_new_endpoint_agent_task_after_grace() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("inbox-blocks-task.db")).unwrap();
    let fixture = create_fixture(&db, 'a');
    post_to_receiver(
        &db,
        &fixture,
        "original unknown host turn",
        "inbox-before-task",
    );
    let endpoint = attach_wake_endpoint(&db, &fixture, "ChatGPT", "inbox-before-task-endpoint");
    let old = db
        .claim_next_agent_wake(
            &fixture.owner,
            &fixture.receiver_agent_id,
            &endpoint.endpoint_id,
            endpoint.controller_generation,
            "mcp_app",
        )
        .unwrap()
        .unwrap();
    db.prepare_agent_wake_dispatch(
        &fixture.owner,
        &fixture.receiver_agent_id,
        &endpoint.endpoint_id,
        endpoint.controller_generation,
        &old.wake.wake_id,
        &old.attempt.attempt_id,
        &old.claim_fence,
        &old.consume_token,
    )
    .unwrap();
    db.mark_agent_wake_delivery_unknown(
        &fixture.owner,
        &fixture.receiver_agent_id,
        &endpoint.endpoint_id,
        endpoint.controller_generation,
        &old.wake.wake_id,
        &old.attempt.attempt_id,
        &old.claim_fence,
    )
    .unwrap();

    let task = db
        .create_agent_task(
            &fixture.owner,
            NewAgentTask {
                title: "Unblocked endpoint work".to_string(),
                instruction: "Execute a real pending agent task".to_string(),
                assignee_agent_id: Some(fixture.receiver_agent_id.clone()),
                source_conversation_id: None,
                source_message_id: None,
                referenced_project_id: None,
                idempotency_key: "after-unknown-inbox-task".to_string(),
            },
        )
        .unwrap()
        .task
        .summary
        .task_id;
    let started = db
        .start_agent_task_attempt(
            &fixture.owner,
            &task,
            &fixture.receiver_agent_id,
            "after-unknown-inbox-attempt",
        )
        .unwrap();
    let execution = db
        .start_agent_task_endpoint_continuation_at(
            &fixture.owner,
            &task,
            &started.attempt.attempt_id,
            &fixture.receiver_agent_id,
            &started.attempt_fence,
            1,
            now_unix_ms(),
        )
        .unwrap();
    // The old Host dispatch is outcome-unknown: no successor model turn may
    // start, but the successor must survive its 60-second default lease.
    let queued_lease: i64 = db
        .conn_for_tests()
        .query_row(
            "SELECT lease_expires_at_unix_ms FROM wc_agent_task_attempts WHERE attempt_id = ?1",
            [&started.attempt.attempt_id],
            |row| row.get(0),
        )
        .unwrap();
    assert!(
        queued_lease >= now_unix_ms() + STALE_INBOX_DELIVERY_UNKNOWN_MS + 5 * 60_000,
        "queued Task Wake must outlive the predecessor's Host uncertainty window"
    );
    assert!(
        db.claim_next_agent_wake(
            &fixture.owner,
            &fixture.receiver_agent_id,
            &endpoint.endpoint_id,
            endpoint.controller_generation,
            "mcp_app"
        )
        .unwrap()
        .is_none(),
        "the predecessor still owns exclusive Host dispatch"
    );
    assert_eq!(
        db.agent_wake(&execution.execution.wake_id)
            .unwrap()
            .unwrap()
            .state,
        AgentWakeState::Pending
    );
    let replay = db
        .start_agent_task_endpoint_continuation_at(
            &fixture.owner,
            &task,
            &started.attempt.attempt_id,
            &fixture.receiver_agent_id,
            &started.attempt_fence,
            1,
            now_unix_ms() + 90_000,
        )
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(
        queued_lease,
        db.conn_for_tests()
            .query_row(
                "SELECT lease_expires_at_unix_ms FROM wc_agent_task_attempts WHERE attempt_id = ?1",
                [&started.attempt.attempt_id],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        "exact queue replay must never slide its one-shot deadline"
    );

    db.conn_for_tests()
        .execute(
            "UPDATE wc_agent_wakes SET updated_at_unix_ms = ?2 WHERE wake_id = ?1",
            params![
                old.wake.wake_id,
                now_unix_ms() - STALE_INBOX_DELIVERY_UNKNOWN_MS - 10_000
            ],
        )
        .unwrap();
    let recovered = db
        .claim_next_agent_wake(
            &fixture.owner,
            &fixture.receiver_agent_id,
            &endpoint.endpoint_id,
            endpoint.controller_generation,
            "mcp_app",
        )
        .unwrap()
        .expect("new executable Task Wake must outrank abandoned Inbox delivery");
    assert_eq!(recovered.wake.wake_id, execution.execution.wake_id);
    assert_eq!(recovered.wake.trigger_kind, "agent_task_attempt");
    let dispatch_lease: i64 = db
        .conn_for_tests()
        .query_row(
            "SELECT lease_expires_at_unix_ms FROM wc_agent_task_attempts WHERE attempt_id = ?1",
            [&started.attempt.attempt_id],
            |row| row.get(0),
        )
        .unwrap();
    assert!(
        dispatch_lease < queued_lease,
        "claim must drop the long queue-only lease"
    );
    assert!(
        dispatch_lease >= now_unix_ms() + 4 * 60_000,
        "claim retains the ordinary bounded Host dispatch window"
    );
    assert_eq!(
        db.agent_wake(&old.wake.wake_id).unwrap().unwrap().state,
        AgentWakeState::Retired,
    );
    assert_eq!(
        queued_delivery_ids(&db, &fixture.receiver_agent_id).len(),
        1
    );
    db.prepare_agent_wake_dispatch(
        &fixture.owner,
        &fixture.receiver_agent_id,
        &endpoint.endpoint_id,
        endpoint.controller_generation,
        &recovered.wake.wake_id,
        &recovered.attempt.attempt_id,
        &recovered.claim_fence,
        &recovered.consume_token,
    )
    .unwrap();
    db.consume_agent_wake(
        &fixture.owner,
        &fixture.receiver_agent_id,
        &endpoint.endpoint_id,
        endpoint.controller_generation,
        &recovered.wake.wake_id,
        &recovered.consume_token,
    )
    .expect("new Task's Host continuation can consume its own exact Wake");
    assert!(
        db.conn_for_tests()
            .query_row(
                "SELECT lease_expires_at_unix_ms FROM wc_agent_task_attempts WHERE attempt_id = ?1",
                [&started.attempt.attempt_id],
                |row| row.get::<_, i64>(0),
            )
            .unwrap()
            > now_unix_ms() + 29 * 60_000,
        "only exact consume promotes the Attempt to the active model-turn lease"
    );
    assert!(
        db.consume_agent_wake(
            &fixture.owner,
            &fixture.receiver_agent_id,
            &endpoint.endpoint_id,
            endpoint.controller_generation,
            &old.wake.wake_id,
            &old.consume_token
        )
        .is_err(),
        "retired old Host token must never execute again"
    );
}

#[test]
fn withdrawing_wake_capability_reconciles_exact_endpoint_attempts() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("wake-capability-withdrawal.db")).unwrap();
    let fixture = create_fixture(&db, 'c');
    post_to_receiver(&db, &fixture, "withdraw capability", "withdraw-message");
    let endpoint = attach_wake_endpoint(&db, &fixture, "host", "withdraw-endpoint");
    let wake_id = wake_id_for(&db, &fixture.receiver_agent_id);

    let first_claimed = db
        .claim_next_agent_wake(
            &fixture.owner,
            &fixture.receiver_agent_id,
            &endpoint.endpoint_id,
            endpoint.controller_generation,
            "host_adapter",
        )
        .unwrap()
        .unwrap();
    let withdrawn = db
        .set_agent_endpoint_wake_capability(
            &fixture.owner,
            &fixture.receiver_agent_id,
            &endpoint.endpoint_id,
            endpoint.controller_generation,
            false,
        )
        .unwrap();
    assert!(!withdrawn.wake_capable);
    assert_eq!(
        db.agent_wake(&wake_id).unwrap().unwrap().state,
        AgentWakeState::Pending
    );
    assert_eq!(
        db.agent_wake_attempts(&wake_id)
            .unwrap()
            .into_iter()
            .find(|attempt| attempt.attempt_id == first_claimed.attempt.attempt_id)
            .unwrap()
            .state,
        AgentWakeAttemptState::Revoked
    );

    db.set_agent_endpoint_wake_capability(
        &fixture.owner,
        &fixture.receiver_agent_id,
        &endpoint.endpoint_id,
        endpoint.controller_generation,
        true,
    )
    .unwrap();
    let claimed = db
        .claim_next_agent_wake(
            &fixture.owner,
            &fixture.receiver_agent_id,
            &endpoint.endpoint_id,
            endpoint.controller_generation,
            "host_adapter",
        )
        .unwrap()
        .unwrap();
    db.prepare_agent_wake_dispatch(
        &fixture.owner,
        &fixture.receiver_agent_id,
        &endpoint.endpoint_id,
        endpoint.controller_generation,
        &wake_id,
        &claimed.attempt.attempt_id,
        &claimed.claim_fence,
        &claimed.consume_token,
    )
    .unwrap();
    db.set_agent_endpoint_wake_capability(
        &fixture.owner,
        &fixture.receiver_agent_id,
        &endpoint.endpoint_id,
        endpoint.controller_generation,
        false,
    )
    .unwrap();
    assert_eq!(
        db.agent_wake(&wake_id).unwrap().unwrap().state,
        AgentWakeState::DeliveryUnknown
    );
    assert_eq!(
        db.agent_wake_attempts(&wake_id)
            .unwrap()
            .into_iter()
            .find(|attempt| attempt.attempt_id == claimed.attempt.attempt_id)
            .unwrap()
            .state,
        AgentWakeAttemptState::DeliveryUnknown
    );
}

#[test]
fn offline_fifty_message_burst_preserves_facts_and_coalesces_wake() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("coalescing.db")).unwrap();
    let fixture = create_fixture(&db, '1');

    for index in 0..50 {
        post_to_receiver(
            &db,
            &fixture,
            &format!("offline durable message {index}"),
            &format!("burst-message-{index}"),
        );
    }

    let (message_count, delivery_count, wake_count): (i64, i64, i64) = {
        let conn = db.conn_for_tests();
        (
            conn.query_row("SELECT COUNT(*) FROM wc_conversation_messages", [], |row| {
                row.get(0)
            })
            .unwrap(),
            conn.query_row("SELECT COUNT(*) FROM wc_agent_deliveries", [], |row| {
                row.get(0)
            })
            .unwrap(),
            conn.query_row("SELECT COUNT(*) FROM wc_agent_wakes", [], |row| row.get(0))
                .unwrap(),
        )
    };
    assert_eq!((message_count, delivery_count, wake_count), (50, 50, 1));

    let wake_id = wake_id_for(&db, &fixture.receiver_agent_id);
    let wake = db.agent_wake(&wake_id).unwrap().unwrap();
    assert_eq!(wake.state, AgentWakeState::Pending);
    assert_eq!(wake.queued_delivery_count_snapshot, Some(50));
    assert!(wake.inbox_high_watermark.is_some_and(|value| value >= 50));
    assert_ne!(
        wake.first_triggering_delivery_id,
        wake.latest_triggering_delivery_id
    );

    let agent = db
        .list_agent_identities(&fixture.owner, Some(&fixture.receiver_agent_id), 0, 10)
        .unwrap()
        .agents
        .pop()
        .unwrap();
    assert_eq!(agent.active_endpoint_count, 0);
    assert_eq!(agent.queued_delivery_count, 50);
    assert_eq!(agent.unresolved_wake_count, 1);
    assert_eq!(agent.latest_wake_id.as_deref(), Some(wake_id.as_str()));
    assert_eq!(agent.latest_wake_state.as_deref(), Some("pending"));

    let endpoint = attach_wake_endpoint(&db, &fixture, "fake-host", "burst-endpoint");
    let inbox = db
        .list_agent_inbox(
            &fixture.owner,
            &fixture.receiver_agent_id,
            &endpoint.endpoint_id,
            endpoint.controller_generation,
            0,
            100,
        )
        .unwrap();
    assert_eq!(inbox.total_queued_count, 50);
    assert_eq!(inbox.deliveries.len(), 50);

    let first_delivery_id = inbox.deliveries[0].delivery_id.clone();
    db.consume_agent_deliveries(
        &fixture.owner,
        &fixture.receiver_agent_id,
        &endpoint.endpoint_id,
        endpoint.controller_generation,
        vec![first_delivery_id],
    )
    .unwrap();
    assert_eq!(
        db.agent_wake(&wake_id).unwrap().unwrap().state,
        AgentWakeState::Pending,
        "Delivery consume must not consume or rewrite the logical Wake"
    );
    let transcript = db
        .read_conversation(
            &fixture.owner,
            &ConversationAccess::Human,
            &fixture.conversation_id,
            0,
            100,
        )
        .unwrap();
    assert_eq!(transcript.messages.len(), 50);
    assert_eq!(transcript.conversation.message_count, 50);
}

#[test]
fn replacement_generation_fences_old_claim_dispatch_wake_consume_and_inbox_consume() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("generation.db")).unwrap();
    let fixture = create_fixture(&db, '2');
    post_to_receiver(
        &db,
        &fixture,
        "generation-fenced work",
        "generation-message",
    );
    let delivery_id = queued_delivery_ids(&db, &fixture.receiver_agent_id)
        .pop()
        .unwrap();

    let generation_one = attach_wake_endpoint(&db, &fixture, "host-one", "endpoint-one");
    assert_eq!(generation_one.controller_generation, 1);
    let claim_one = db
        .claim_next_agent_wake(
            &fixture.owner,
            &fixture.receiver_agent_id,
            &generation_one.endpoint_id,
            generation_one.controller_generation,
            "deterministic_fake",
        )
        .unwrap()
        .unwrap();

    let generation_two = attach_wake_endpoint(&db, &fixture, "host-two", "endpoint-two");
    assert_eq!(generation_two.controller_generation, 2);
    let lifecycle: String = db
        .conn_for_tests()
        .query_row(
            "SELECT lifecycle FROM wc_agent_endpoints WHERE endpoint_id = ?1",
            [&generation_one.endpoint_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(lifecycle, "expired");
    assert_eq!(
        db.agent_wake(&claim_one.wake.wake_id)
            .unwrap()
            .unwrap()
            .state,
        AgentWakeState::Pending
    );
    assert_eq!(
        db.agent_wake_attempts(&claim_one.wake.wake_id).unwrap()[0].state,
        AgentWakeAttemptState::Revoked
    );

    let stale_claim = db
        .claim_next_agent_wake(
            &fixture.owner,
            &fixture.receiver_agent_id,
            &generation_one.endpoint_id,
            generation_one.controller_generation,
            "deterministic_fake",
        )
        .unwrap_err();
    assert_eq!(stale_claim.code(), "endpoint_expired");
    assert_eq!(
        db.prepare_agent_wake_dispatch(
            &fixture.owner,
            &fixture.receiver_agent_id,
            &generation_one.endpoint_id,
            generation_one.controller_generation,
            &claim_one.wake.wake_id,
            &claim_one.attempt.attempt_id,
            &claim_one.claim_fence,
            &claim_one.consume_token,
        )
        .unwrap_err()
        .code(),
        "endpoint_expired"
    );
    assert_eq!(
        db.consume_agent_wake(
            &fixture.owner,
            &fixture.receiver_agent_id,
            &generation_one.endpoint_id,
            generation_one.controller_generation,
            &claim_one.wake.wake_id,
            &claim_one.consume_token,
        )
        .unwrap_err()
        .code(),
        "endpoint_expired"
    );
    assert_eq!(
        db.consume_agent_deliveries(
            &fixture.owner,
            &fixture.receiver_agent_id,
            &generation_one.endpoint_id,
            generation_one.controller_generation,
            vec![delivery_id],
        )
        .unwrap_err()
        .code(),
        "endpoint_expired"
    );

    let claim_two = db
        .claim_next_agent_wake(
            &fixture.owner,
            &fixture.receiver_agent_id,
            &generation_two.endpoint_id,
            generation_two.controller_generation,
            "deterministic_fake",
        )
        .unwrap()
        .unwrap();
    assert_eq!(claim_two.wake.wake_id, claim_one.wake.wake_id);
    db.prepare_agent_wake_dispatch(
        &fixture.owner,
        &fixture.receiver_agent_id,
        &generation_two.endpoint_id,
        generation_two.controller_generation,
        &claim_two.wake.wake_id,
        &claim_two.attempt.attempt_id,
        &claim_two.claim_fence,
        &claim_two.consume_token,
    )
    .unwrap();
    let generation_three = attach_wake_endpoint(&db, &fixture, "host-three", "endpoint-three");
    assert_eq!(generation_three.controller_generation, 3);
    assert_eq!(
        db.verify_agent_wake_dispatch_binding(
            &fixture.owner,
            &fixture.receiver_agent_id,
            &generation_two.endpoint_id,
            generation_two.controller_generation,
            &claim_two.wake.wake_id,
            &claim_two.attempt.attempt_id,
            &claim_two.claim_fence,
        )
        .unwrap_err()
        .code(),
        "endpoint_expired",
        "a callback reaching the controller after replacement is fenced before Host invocation"
    );
    assert_eq!(
        db.agent_wake(&claim_two.wake.wake_id)
            .unwrap()
            .unwrap()
            .state,
        AgentWakeState::DeliveryUnknown
    );
}

#[test]
fn generic_reopen_preserves_live_pre_dispatch_claim_without_takeover() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("offline-restart.db");
    let db = Database::open(&path).unwrap();
    let fixture = create_fixture(&db, '5');
    post_to_receiver(
        &db,
        &fixture,
        "offline before attachment",
        "offline-message",
    );
    let wake_id = wake_id_for(&db, &fixture.receiver_agent_id);
    let endpoint = attach_wake_endpoint(&db, &fixture, "restart-host", "restart-endpoint");
    let first_claim = db
        .claim_next_agent_wake(
            &fixture.owner,
            &fixture.receiver_agent_id,
            &endpoint.endpoint_id,
            endpoint.controller_generation,
            "deterministic_fake",
        )
        .unwrap()
        .unwrap();
    assert_eq!(first_claim.wake.wake_id, wake_id);

    let reopened = Database::open(&path).unwrap();
    assert_eq!(
        queued_delivery_ids(&reopened, &fixture.receiver_agent_id).len(),
        1
    );
    assert_eq!(
        reopened.agent_wake(&wake_id).unwrap().unwrap().state,
        AgentWakeState::Claimed,
        "opening the database must not assert that a live Wake owner died"
    );
    let attempts = reopened.agent_wake_attempts(&wake_id).unwrap();
    assert_eq!(attempts.len(), 1);
    assert_eq!(attempts[0].state, AgentWakeAttemptState::Claimed);
    assert_eq!(attempts[0].attempt_id, first_claim.attempt.attempt_id);
}

#[test]
fn generic_reopen_preserves_prepared_dispatch_without_inventing_takeover() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("prepared-restart.db");
    let db = Database::open(&path).unwrap();
    let fixture = create_fixture(&db, '6');
    post_to_receiver(&db, &fixture, "prepared before restart", "prepared-message");
    let endpoint = attach_wake_endpoint(&db, &fixture, "prepared-host", "prepared-endpoint");
    let claim = db
        .claim_next_agent_wake(
            &fixture.owner,
            &fixture.receiver_agent_id,
            &endpoint.endpoint_id,
            endpoint.controller_generation,
            "deterministic_fake",
        )
        .unwrap()
        .unwrap();
    db.prepare_agent_wake_dispatch(
        &fixture.owner,
        &fixture.receiver_agent_id,
        &endpoint.endpoint_id,
        endpoint.controller_generation,
        &claim.wake.wake_id,
        &claim.attempt.attempt_id,
        &claim.claim_fence,
        &claim.consume_token,
    )
    .unwrap();

    let reopened = Database::open(&path).unwrap();
    assert_eq!(
        reopened
            .agent_wake(&claim.wake.wake_id)
            .unwrap()
            .unwrap()
            .state,
        AgentWakeState::Prepared
    );
    assert_eq!(
        reopened.agent_wake_attempts(&claim.wake.wake_id).unwrap()[0].state,
        AgentWakeAttemptState::Prepared
    );
    assert!(
        reopened
            .claim_next_agent_wake(
                &fixture.owner,
                &fixture.receiver_agent_id,
                &endpoint.endpoint_id,
                endpoint.controller_generation,
                "deterministic_fake",
            )
            .unwrap()
            .is_none(),
        "a prepared Wake remains fenced until explicit authoritative recovery"
    );
}

#[test]
fn wake_storage_keeps_stable_refs_and_hashes_without_communication_payload() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("privacy.db")).unwrap();
    let fixture = create_fixture(&db, '7');
    let body = "private-body-not-a-wake-fact";
    post_to_receiver(&db, &fixture, body, "private-idempotency-key");
    let endpoint = attach_wake_endpoint(&db, &fixture, "privacy-host", "privacy-endpoint");
    let claim = db
        .claim_next_agent_wake(
            &fixture.owner,
            &fixture.receiver_agent_id,
            &endpoint.endpoint_id,
            endpoint.controller_generation,
            "deterministic_fake",
        )
        .unwrap()
        .unwrap();

    let columns: Vec<String> = {
        let conn = db.conn_for_tests();
        let mut statement = conn.prepare("PRAGMA table_info(wc_agent_wakes)").unwrap();
        statement
            .query_map([], |row| row.get(1))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    for forbidden in [
        "body",
        "description",
        "specialty_labels",
        "principal_digest",
        "idempotency_key",
        "wake_payload",
        "credential",
    ] {
        assert!(!columns.iter().any(|column| column == forbidden));
    }

    let (claim_fence_hash, consume_token_hash): (String, String) = db
        .conn_for_tests()
        .query_row(
            "SELECT claim_fence_hash, consume_token_hash
             FROM wc_agent_wake_attempts WHERE attempt_id = ?1",
            params![claim.attempt.attempt_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_ne!(claim_fence_hash, claim.claim_fence);
    assert_ne!(consume_token_hash, claim.consume_token);
    assert!(!claim_fence_hash.contains(&claim.claim_fence));
    assert!(!consume_token_hash.contains(&claim.consume_token));
    assert_eq!(claim.wake.trigger_kind, "inbox_changed");
    assert_eq!(claim.wake.state.as_str(), "claimed");
    assert!(!format!("{:?}", claim.wake).contains(body));
}

#[test]
fn released_v046_wake_schema_preserves_records_and_proofs_on_reopen() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("wake-v046.db");
    let db = Database::open(&path).unwrap();
    let fixture = create_fixture(&db, 'e');
    let endpoint = attach_wake_endpoint(&db, &fixture, "ChatGPT", "v046-endpoint");
    post_to_receiver(&db, &fixture, "retained work", "v046-message");
    let claim = db
        .claim_next_agent_wake(
            &fixture.owner,
            &fixture.receiver_agent_id,
            &endpoint.endpoint_id,
            endpoint.controller_generation,
            "deterministic_fake",
        )
        .unwrap()
        .unwrap();
    let wake = db.agent_wake(&claim.wake.wake_id).unwrap().unwrap();
    let attempts = db.agent_wake_attempts(&wake.wake_id).unwrap();
    let stored_proofs = |db: &Database| -> (String, String) {
        db.conn_for_tests()
            .query_row(
                "SELECT claim_fence_hash, consume_token_hash
                 FROM wc_agent_wake_attempts WHERE attempt_id = ?1",
                [&claim.attempt.attempt_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    };
    let proofs = stored_proofs(&db);
    drop(db);

    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch(
        "PRAGMA foreign_keys = OFF;
         CREATE TEMP TABLE saved_wakes AS SELECT * FROM wc_agent_wakes;
         CREATE TEMP TABLE saved_attempts AS SELECT * FROM wc_agent_wake_attempts;
         DROP TABLE wc_agent_wake_attempts;
         DROP TABLE wc_agent_wakes;",
    )
    .unwrap();
    conn.execute_batch(include_str!("test_fixtures/agent_wake_v0_4_6.sql"))
        .unwrap();
    conn.execute_batch(
        "INSERT INTO wc_agent_wakes SELECT * FROM saved_wakes;
         INSERT INTO wc_agent_wake_attempts SELECT * FROM saved_attempts;",
    )
    .unwrap();
    let schema = |conn: &rusqlite::Connection| -> Vec<(String, i64, Option<String>)> {
        conn.prepare(
            "SELECT name, rootpage, sql FROM sqlite_master
             WHERE tbl_name IN ('wc_agent_wakes', 'wc_agent_wake_attempts') ORDER BY name",
        )
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
    };
    let original_schema = schema(&conn);
    drop(conn);

    for _ in 0..2 {
        let reopened = Database::open(&path).unwrap();
        assert_eq!(reopened.agent_wake(&wake.wake_id).unwrap().unwrap(), wake);
        assert_eq!(
            reopened.agent_wake_attempts(&wake.wake_id).unwrap(),
            attempts
        );
        assert_eq!(stored_proofs(&reopened), proofs);
        assert_eq!(schema(&reopened.conn_for_tests()), original_schema);
        let violations: i64 = reopened
            .conn_for_tests()
            .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(violations, 0);
    }
    let reopened = Database::open(&path).unwrap();
    post_to_receiver(&reopened, &fixture, "more work", "v046-message-2");
    assert_eq!(
        wake_id_for(&reopened, &fixture.receiver_agent_id),
        wake.wake_id
    );
}

#[test]
fn unsupported_wake_schemas_are_rejected_before_any_database_write() {
    let assert_rejected = |schema: &str, expected: &str| {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("unsupported-wake.db");
        let mut conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE retained_state (value TEXT NOT NULL);
             INSERT INTO retained_state VALUES ('must remain untouched');",
        )
        .unwrap();
        conn.execute_batch(schema).unwrap();
        let before = std::fs::read(&path).unwrap();
        let error = Database::ensure_agent_wake_schema(&mut conn).unwrap_err();
        assert!(error.to_string().contains(expected), "{error:#}");
        drop(conn);
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let error = match Database::open(&path) {
            Ok(_) => panic!("unsupported Wake schema was accepted"),
            Err(error) => error,
        };
        assert!(error.to_string().contains(expected), "{error:#}");
        // Byte equality also catches journal-mode changes and unrelated schema
        // writes before the rejection, not just loss of the retained Wake rows.
        assert_eq!(std::fs::read(&path).unwrap(), before);
    };
    for mask in 0..7 {
        let columns: String = [
            "source_task_attempt_id",
            "source_event_id",
            "source_wait_id",
        ]
        .into_iter()
        .enumerate()
        .filter(|(index, _)| mask & (1 << index) != 0)
        .map(|(_, name)| format!(", {name} TEXT"))
        .collect();
        assert_rejected(
            &format!(
                "CREATE TABLE wc_agent_wakes (wake_id TEXT PRIMARY KEY{columns});
                 INSERT INTO wc_agent_wakes (wake_id) VALUES ('retained-wake');
                 CREATE TABLE wc_agent_wake_attempts (attempt_id TEXT PRIMARY KEY);
                 INSERT INTO wc_agent_wake_attempts VALUES ('retained-attempt');"
            ),
            "unsupported pre-v0.4.6 Agent Wake schema",
        );
    }
    for table in ["wc_agent_wakes", "wc_agent_wake_attempts"] {
        assert_rejected(
            &format!("CREATE TABLE {table} (id TEXT); INSERT INTO {table} VALUES ('retained');"),
            "unsupported partial Agent Wake schema",
        );
    }
    assert_rejected(
        "CREATE TABLE wc_agent_deliveries (id TEXT);
         INSERT INTO wc_agent_deliveries VALUES ('retained-delivery');",
        "existing deliveries are not backfilled",
    );
}

#[test]
fn explicit_activation_random_proof_replays_after_database_reopen() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("explicit-proof.db");
    let db = Database::open(&path).unwrap();
    let fixture = create_fixture(&db, '9');
    let endpoint = attach_wake_endpoint(&db, &fixture, "chatgpt", "explicit-proof-endpoint");
    post_to_receiver(&db, &fixture, "work", "explicit-proof-message");
    let wake_id = wake_id_for(&db, &fixture.receiver_agent_id);
    let activate = |db: &Database| {
        db.accept_explicit_agent_wake_activation(
            &fixture.owner,
            &fixture.receiver_agent_id,
            &endpoint.endpoint_id,
            endpoint.controller_generation,
            &wake_id,
            "explicit-proof-key",
        )
    };
    let first = activate(&db).unwrap();
    assert!(webcodex_core::compact::decode::<16>(
        first
            .consume_token
            .strip_prefix("wc_wake_consume_")
            .unwrap()
    )
    .is_some());
    drop(db);
    let db = Database::open(&path).unwrap();
    let replay = activate(&db).unwrap();
    assert!(replay.replayed);
    assert_eq!(first.attempt_id, replay.attempt_id);
    assert_eq!(first.consume_token, replay.consume_token);
    db.conn_for_tests().execute("UPDATE wc_agent_wake_attempts SET consume_token_hash = 'corrupt' WHERE attempt_id = ?1", [&first.attempt_id]).unwrap();
    assert_eq!(
        activate(&db).unwrap_err().code(),
        "invalid_activation_receipt"
    );
}
