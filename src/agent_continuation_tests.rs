use crate::agent_wake::{
    ContinuationAdapter, ContinuationDispatchOutcome, ContinuationPreflight,
    ContinuationPreflightError,
};
use crate::db::{AgentWakeEnvelope, AgentWakeState};
use crate::tool_runtime::ToolRuntime;
use crate::{Database, RunnerRegistry};
use serde_json::Value;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug)]
struct FakeHostAdapter {
    preflight_error: Option<&'static str>,
    outcome: ContinuationDispatchOutcome,
    preflight_count: AtomicUsize,
    envelopes: Mutex<Vec<AgentWakeEnvelope>>,
}

impl FakeHostAdapter {
    fn delivered() -> Self {
        Self {
            preflight_error: None,
            outcome: ContinuationDispatchOutcome::Delivered,
            preflight_count: AtomicUsize::new(0),
            envelopes: Mutex::new(Vec::new()),
        }
    }

    fn dispatch_count(&self) -> usize {
        self.envelopes.lock().unwrap().len()
    }

    fn latest_envelope(&self) -> AgentWakeEnvelope {
        self.envelopes.lock().unwrap().last().unwrap().clone()
    }
}

impl ContinuationAdapter for FakeHostAdapter {
    fn adapter_kind(&self) -> &'static str {
        "deterministic_fake"
    }

    fn preflight(
        &self,
        _continuation: &ContinuationPreflight,
    ) -> Result<(), ContinuationPreflightError> {
        self.preflight_count.fetch_add(1, Ordering::SeqCst);
        match self.preflight_error {
            Some(kind) => Err(ContinuationPreflightError::new(kind)),
            None => Ok(()),
        }
    }

    fn dispatch(&self, envelope: &AgentWakeEnvelope) -> ContinuationDispatchOutcome {
        self.envelopes.lock().unwrap().push(envelope.clone());
        self.outcome
    }
}

#[derive(Debug, Default)]
struct BlockingHostAdapter {
    entered: (Mutex<bool>, Condvar),
    release: (Mutex<bool>, Condvar),
    dispatch_count: AtomicUsize,
}

impl BlockingHostAdapter {
    fn wait_until_preflight(&self) {
        let (lock, ready) = &self.entered;
        let mut entered = lock.lock().unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while !*entered {
            let timeout = deadline.saturating_duration_since(Instant::now());
            assert!(
                !timeout.is_zero(),
                "timed out waiting for blocking preflight"
            );
            let (next, result) = ready.wait_timeout(entered, timeout).unwrap();
            entered = next;
            assert!(
                !result.timed_out() || *entered,
                "timed out waiting for blocking preflight"
            );
        }
    }

    fn release_preflight(&self) {
        let (lock, ready) = &self.release;
        *lock.lock().unwrap() = true;
        ready.notify_all();
    }
}

impl ContinuationAdapter for BlockingHostAdapter {
    fn adapter_kind(&self) -> &'static str {
        "blocking_fake"
    }

    fn preflight(
        &self,
        _continuation: &ContinuationPreflight,
    ) -> Result<(), ContinuationPreflightError> {
        let (entered_lock, entered_ready) = &self.entered;
        *entered_lock.lock().unwrap() = true;
        entered_ready.notify_all();

        let (release_lock, release_ready) = &self.release;
        let mut released = release_lock.lock().unwrap();
        while !*released {
            released = release_ready.wait(released).unwrap();
        }
        Ok(())
    }

    fn dispatch(&self, _envelope: &AgentWakeEnvelope) -> ContinuationDispatchOutcome {
        self.dispatch_count.fetch_add(1, Ordering::SeqCst);
        ContinuationDispatchOutcome::Delivered
    }
}

fn wait_until(label: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if ready() {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {label}");
        std::thread::park_timeout(Duration::from_millis(5));
    }
}

fn runtime_with_db(db: Arc<Database>) -> ToolRuntime {
    ToolRuntime::new_for_tests_with_runner_registry(Arc::new(RunnerRegistry::default()))
        .with_communication_database(db)
}

fn create_agent(
    runtime: &ToolRuntime,
    handle: &str,
    display_name: &str,
    description: &str,
    label: &str,
    key: &str,
) -> String {
    let result = runtime.create_agent_identity(
        None,
        webcodex_tool_contracts::CreateAgentIdentityInput {
            handle: handle.to_string(),
            display_name: display_name.to_string(),
            description: Some(description.to_string()),
            specialty_labels: vec![label.to_string()],
            idempotency_key: key.to_string(),
        },
    );
    assert!(result.success, "{:?}", result.output);
    result.output["agent"]["agent_id"]
        .as_str()
        .unwrap()
        .to_string()
}

fn attach(runtime: &ToolRuntime, agent_id: &str, key: &str) -> (String, i64) {
    let result = runtime.attach_agent_endpoint(
        None,
        webcodex_tool_contracts::RotateAgentContinuationEndpointInput {
            agent_id: agent_id.to_string(),
            host: "Deterministic Host".to_string(),
            client_attachment_id: Some(format!("attachment-{key}")),
            idempotency_key: key.to_string(),
        },
    );
    assert!(result.success, "{:?}", result.output);
    assert_eq!(result.output["endpoint"]["wake_capable"], false);
    (
        result.output["endpoint"]["endpoint_id"]
            .as_str()
            .unwrap()
            .to_string(),
        result.output["endpoint"]["controller_generation"]
            .as_i64()
            .unwrap(),
    )
}

fn create_conversation(runtime: &ToolRuntime, agent_a: &str, agent_b: &str, key: &str) -> String {
    let result = runtime.create_conversation(
        None,
        webcodex_tool_contracts::CreateConversationInput {
            title: Some("Natural durable conversation".to_string()),
            agent_ids: vec![agent_a.to_string(), agent_b.to_string()],
            idempotency_key: key.to_string(),
        },
    );
    assert!(result.success, "{:?}", result.output);
    result.output["conversation"]["conversation"]["conversation_id"]
        .as_str()
        .unwrap()
        .to_string()
}

#[allow(clippy::too_many_arguments)]
fn post_as_agent(
    runtime: &ToolRuntime,
    conversation_id: &str,
    body: &str,
    author_agent_id: &str,
    endpoint_id: &str,
    controller_generation: i64,
    recipient_agent_id: &str,
    idempotency_key: Option<&str>,
    wake_reply_id: Option<&str>,
    reply_operation_index: Option<i64>,
) -> Value {
    let result = runtime.post_conversation_message(
        None,
        webcodex_tool_contracts::PostConversationMessageInput {
            conversation_id: conversation_id.to_string(),
            body: body.to_string(),
            author_agent_id: Some(author_agent_id.to_string()),
            endpoint_id: Some(endpoint_id.to_string()),
            expected_controller_generation: Some(controller_generation),
            recipient_agent_ids: Some(vec![recipient_agent_id.to_string()]),
            reply_to: None,
            idempotency_key: idempotency_key.map(ToOwned::to_owned),
            wake_reply_id: wake_reply_id.map(ToOwned::to_owned),
            reply_operation_index: reply_operation_index,
        },
    );
    assert!(result.success, "{:?}", result.output);
    result.output
}

fn count(db: &Database, table: &str) -> i64 {
    assert!(matches!(
        table,
        "wc_conversation_messages" | "wc_agent_deliveries" | "wc_agent_wakes"
    ));
    db.conn_for_tests()
        .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .unwrap()
}

fn endpoint_recovery_fingerprint(db: &Database, endpoint_id: &str) -> Option<String> {
    db.conn_for_tests()
        .query_row(
            "SELECT mcp_app_recovery_fingerprint FROM wc_agent_endpoints WHERE endpoint_id = ?1",
            [endpoint_id],
            |row| row.get(0),
        )
        .unwrap()
}

fn endpoint_client_window_key(db: &Database, endpoint_id: &str) -> Option<String> {
    db.conn_for_tests()
        .query_row(
            "SELECT mcp_app_client_window_key FROM wc_agent_endpoints WHERE endpoint_id = ?1",
            [endpoint_id],
            |row| row.get(0),
        )
        .unwrap()
}

fn wake_id_for(db: &Database, agent_id: &str) -> String {
    db.conn_for_tests()
        .query_row(
            "SELECT wake_id FROM wc_agent_wakes
             WHERE target_agent_id = ?1 AND state != 'consumed'
             ORDER BY created_at_unix_ms, wake_id LIMIT 1",
            [agent_id],
            |row| row.get(0),
        )
        .unwrap()
}

fn task_attempt_lease_expires_at(db: &Database, attempt_id: &str) -> i64 {
    db.conn_for_tests()
        .query_row(
            "SELECT lease_expires_at_unix_ms FROM wc_agent_task_attempts WHERE attempt_id = ?1",
            [attempt_id],
            |row| row.get(0),
        )
        .unwrap()
}

fn bind_mcp_app(
    runtime: &ToolRuntime,
    agent_id: &str,
    endpoint_id: &str,
    generation: i64,
) -> String {
    let binding_id = format!(
        "wc_host_binding_{}",
        webcodex_core::compact::random_suffix::<16>()
    );
    let result = runtime.agent_continuation_bind(
        None,
        agent_id.to_string(),
        endpoint_id.to_string(),
        generation,
        binding_id.clone(),
    );
    assert!(result.success, "{:?}", result.output);
    binding_id
}

fn listed_agent(runtime: &ToolRuntime, agent_id: &str) -> Value {
    let result = runtime.list_agent_identities(
        None,
        webcodex_tool_contracts::ListAgentIdentitiesInput {
            agent_id: Some(agent_id.to_string()),
            offset: None,
            limit: None,
        },
    );
    assert!(result.success, "{:?}", result.output);
    let agents = result.output["agents"].as_array().unwrap();
    assert_eq!(agents.len(), 1);
    agents[0].clone()
}

fn acquire_mcp_app(
    runtime: &ToolRuntime,
    agent_id: &str,
    endpoint_id: &str,
    generation: i64,
    binding_id: &str,
) -> Value {
    let result = runtime.agent_continuation_wake_acquire(
        None,
        agent_id.to_string(),
        endpoint_id.to_string(),
        generation,
        binding_id.to_string(),
    );
    assert!(result.success, "{:?}", result.output);
    result.output
}

fn prepare_mcp_app(
    runtime: &ToolRuntime,
    agent_id: &str,
    endpoint_id: &str,
    generation: i64,
    binding_id: &str,
    wake_id: &str,
    attempt_id: &str,
) -> (Value, String) {
    let result = runtime.agent_continuation_wake_prepare(
        None,
        agent_id.to_string(),
        endpoint_id.to_string(),
        generation,
        binding_id.to_string(),
        wake_id.to_string(),
        attempt_id.to_string(),
    );
    assert!(result.success, "{:?}", result.output);
    let message = result.output["app_protocol"]["automatic_message"]
        .as_str()
        .unwrap()
        .to_string();
    (result.output, message)
}

fn resume_field(message: &str, field: &str) -> String {
    let prefix = format!("{field}=");
    message
        .lines()
        .find_map(|line| line.strip_prefix(&prefix))
        .unwrap_or_else(|| panic!("missing {field} from continuation message"))
        .to_string()
}

struct McpContinuationFixture {
    _temp: tempfile::TempDir,
    db: Arc<Database>,
    runtime: ToolRuntime,
    sender: String,
    receiver: String,
    sender_endpoint: String,
    sender_generation: i64,
    receiver_endpoint: String,
    receiver_generation: i64,
    conversation_id: String,
}

fn mcp_continuation_fixture(stem: &str) -> McpContinuationFixture {
    let temp = tempfile::tempdir().unwrap();
    let db = Arc::new(Database::open(&temp.path().join(format!("{stem}.db"))).unwrap());
    let runtime = runtime_with_db(db.clone());
    let sender = create_agent(
        &runtime,
        &format!("{stem}-sender"),
        "MCP Sender",
        "PRIVATE sender description",
        "PRIVATE-sender-label",
        &format!("{stem}-sender-create"),
    );
    let receiver = create_agent(
        &runtime,
        &format!("{stem}-receiver"),
        "MCP Receiver",
        "PRIVATE receiver description",
        "PRIVATE-receiver-label",
        &format!("{stem}-receiver-create"),
    );
    let (sender_endpoint, sender_generation) =
        attach(&runtime, &sender, &format!("{stem}-sender-endpoint"));
    let (receiver_endpoint, receiver_generation) =
        attach(&runtime, &receiver, &format!("{stem}-receiver-endpoint"));
    let conversation_id = create_conversation(
        &runtime,
        &sender,
        &receiver,
        &format!("{stem}-conversation"),
    );
    McpContinuationFixture {
        _temp: temp,
        db,
        runtime,
        sender,
        receiver,
        sender_endpoint,
        sender_generation,
        receiver_endpoint,
        receiver_generation,
        conversation_id,
    }
}

fn post_fixture_message(fixture: &McpContinuationFixture, body: &str, key: &str) {
    post_as_agent(
        &fixture.runtime,
        &fixture.conversation_id,
        body,
        &fixture.sender,
        &fixture.sender_endpoint,
        fixture.sender_generation,
        &fixture.receiver,
        Some(key),
        None,
        None,
    );
}

#[test]
fn natural_agent_message_dispatches_once_and_burst_remains_bounded_and_private() {
    let temp = tempfile::tempdir().unwrap();
    let db = Arc::new(Database::open(&temp.path().join("natural.db")).unwrap());
    let runtime = runtime_with_db(db.clone());
    let agent_a = create_agent(
        &runtime,
        "architect",
        "Architect",
        "private architect description",
        "private-architect-label",
        "natural-agent-a",
    );
    let agent_b = create_agent(
        &runtime,
        "reviewer",
        "Reviewer",
        "private reviewer description",
        "private-reviewer-label",
        "natural-agent-b",
    );
    let (endpoint_a, generation_a) = attach(&runtime, &agent_a, "natural-endpoint-a");
    let (endpoint_b, generation_b) = attach(&runtime, &agent_b, "natural-endpoint-b");
    let conversation_id = create_conversation(&runtime, &agent_a, &agent_b, "natural-conversation");
    let adapter = Arc::new(FakeHostAdapter::delivered());
    let registration = runtime.register_agent_continuation_adapter(
        None,
        agent_b.clone(),
        endpoint_b.clone(),
        generation_b,
        adapter.clone(),
    );
    assert!(registration.success, "{:?}", registration.output);
    assert_eq!(registration.output["endpoint"]["wake_capable"], true);

    let private_body = "private body must stay out of the continuation envelope";
    post_as_agent(
        &runtime,
        &conversation_id,
        private_body,
        &agent_a,
        &endpoint_a,
        generation_a,
        &agent_b,
        Some("natural-message-0"),
        None,
        None,
    );
    wait_until("first continuation dispatch", || {
        adapter.dispatch_count() == 1
    });
    let first_wake_id = wake_id_for(&db, &agent_b);
    let envelope = adapter.latest_envelope();
    assert_eq!(envelope.wake_id, first_wake_id);
    assert_eq!(envelope.agent_id, agent_b);
    assert_eq!(envelope.endpoint_id, endpoint_b);
    assert_eq!(envelope.controller_generation, generation_b);
    let envelope_text = serde_json::to_string(&envelope).unwrap();
    for private in [
        private_body,
        "private reviewer description",
        "private-reviewer-label",
        "natural-message-0",
        "wc_commprincipal_",
    ] {
        assert!(
            !envelope_text.contains(private),
            "envelope leaked {private}"
        );
    }

    for index in 1..50 {
        post_as_agent(
            &runtime,
            &conversation_id,
            &format!("bounded burst message {index}"),
            &agent_a,
            &endpoint_a,
            generation_a,
            &agent_b,
            Some(&format!("natural-message-{index}")),
            None,
            None,
        );
    }
    assert_eq!(count(&db, "wc_conversation_messages"), 50);
    assert_eq!(count(&db, "wc_agent_deliveries"), 50);
    assert!(
        count(&db, "wc_agent_wakes") <= 2,
        "one delivered Wake plus at most one coalesced successor is bounded"
    );
    assert_eq!(
        adapter.dispatch_count(),
        1,
        "an unresolved delivered Wake blocks 49 duplicate model-turn dispatches"
    );

    let bootstrap = runtime.bootstrap_agent_conversation(
        None,
        agent_b.clone(),
        endpoint_b.clone(),
        generation_b,
        Some(conversation_id),
        Some(first_wake_id.clone()),
        None,
    );
    assert!(bootstrap.success, "{:?}", bootstrap.output);
    assert_eq!(bootstrap.output["host_binding"]["adapter_registered"], true);
    assert_eq!(
        bootstrap.output["host_binding"]["production_auto_resume_available"],
        false
    );
    assert_eq!(
        bootstrap.output["host_binding"]["runtime_wake_capable"],
        true
    );
    assert!(bootstrap.output["selected_conversation"]["conversation_id"].is_string());
    assert!(
        bootstrap.output["inbox"]["queued_delivery_count"]
            .as_i64()
            .unwrap()
            >= 50
    );
    assert!(bootstrap.output.get("messages").is_none());
    assert!(!bootstrap.output.to_string().contains(private_body));

    let unregistered = runtime.unregister_agent_continuation_adapter(
        None,
        agent_b.clone(),
        endpoint_b.clone(),
        generation_b,
    );
    assert!(unregistered.success, "{:?}", unregistered.output);
    assert_eq!(unregistered.output["endpoint"]["wake_capable"], false);
    let bootstrap = runtime.bootstrap_agent_conversation(
        None,
        agent_b,
        endpoint_b,
        generation_b,
        None,
        Some(first_wake_id),
        None,
    );
    assert!(bootstrap.success, "{:?}", bootstrap.output);
    assert_eq!(
        bootstrap.output["host_binding"]["adapter_registered"],
        false
    );
    assert_eq!(
        bootstrap.output["host_binding"]["runtime_wake_capable"],
        false
    );
}

#[test]
fn model_workflow_confirmation_policy_never_creates_binding_readiness_or_changes_endpoint_state() {
    use crate::model_workflow::ModelWorkflowPolicy;
    let temp = tempfile::tempdir().unwrap();
    let db = Arc::new(Database::open(&temp.path().join("confirmation.db")).unwrap());
    let runtime = runtime_with_db(db.clone());
    let agent = create_agent(
        &runtime,
        "confirmation",
        "Confirmation",
        "description",
        "label",
        "confirmation-agent",
    );
    let (endpoint, generation) = attach(&runtime, &agent, "confirmation-endpoint");
    let declared = ModelWorkflowPolicy::from_values(None, Some("unattended")).unwrap();
    let unbound = runtime.clone().with_model_workflow_policy(declared);
    assert_eq!(
        listed_agent(&unbound, &agent)["production_auto_resume_available"],
        false
    );
    bind_mcp_app(&runtime, &agent, &endpoint, generation);
    assert_eq!(
        listed_agent(&runtime, &agent)["production_auto_resume_available"],
        false,
        "a message-capable binding alone cannot prove confirmation-free continuation"
    );
    let fingerprint = endpoint_recovery_fingerprint(&db, &endpoint);
    for goal in ["on_demand", "preferred"] {
        for mode in ["unknown", "user_confirmed", "unattended"] {
            let configured = runtime.clone().with_model_workflow_policy(
                ModelWorkflowPolicy::from_values(Some(goal), Some(mode)).unwrap(),
            );
            assert_eq!(
                listed_agent(&configured, &agent)["production_auto_resume_available"],
                mode == "unattended"
            );
            let status = configured
                .agent_continuations
                .as_ref()
                .unwrap()
                .binding_status(&agent, &endpoint, generation);
            assert!(
                status.adapter_registered,
                "policy does not withdraw the message channel"
            );
            assert_eq!(
                status.production_auto_resume_available,
                mode == "unattended"
            );
            assert_eq!(endpoint_recovery_fingerprint(&db, &endpoint), fingerprint);
        }
    }
    // Builder order cannot lose the declared policy; a new controller still has
    // no live binding and must not inherit readiness from another runtime.
    let before_store = ToolRuntime::new_for_tests()
        .with_model_workflow_policy(declared)
        .with_communication_database(db);
    assert_eq!(before_store.model_workflow_policy, declared);
    assert!(
        !before_store
            .agent_continuations
            .as_ref()
            .unwrap()
            .binding_status(&agent, &endpoint, generation)
            .production_auto_resume_available
    );
}

#[test]
fn agent_listing_projects_only_current_production_continuation_readiness() {
    let temp = tempfile::tempdir().unwrap();
    let db = Arc::new(Database::open(&temp.path().join("readiness.db")).unwrap());
    // This fixture models a separately declared unattended deployment, not API presence.
    let runtime = runtime_with_db(db.clone()).with_model_workflow_policy(
        crate::model_workflow::ModelWorkflowPolicy::from_values(None, Some("unattended")).unwrap(),
    );

    let ready = create_agent(
        &runtime,
        "ready",
        "Ready Agent",
        "ready description",
        "ready-label",
        "readiness-ready-agent",
    );
    let (ready_endpoint, ready_generation) = attach(&runtime, &ready, "readiness-ready-endpoint");
    let unbound = listed_agent(&runtime, &ready);
    assert_eq!(unbound["active_endpoint_count"], 1);
    assert_eq!(unbound["production_auto_resume_available"], false);

    bind_mcp_app(&runtime, &ready, &ready_endpoint, ready_generation);
    let bound = listed_agent(&runtime, &ready);
    assert_eq!(bound["active_endpoint_count"], 1);
    assert_eq!(bound["production_auto_resume_available"], true);

    let other = create_agent(
        &runtime,
        "other",
        "Other Agent",
        "other description",
        "other-label",
        "readiness-other-agent",
    );
    let (_other_endpoint, _other_generation) = attach(&runtime, &other, "readiness-other-endpoint");
    let other_listing = listed_agent(&runtime, &other);
    assert_eq!(other_listing["active_endpoint_count"], 1);
    assert_eq!(
        other_listing["production_auto_resume_available"], false,
        "another Agent's process-local Host binding must never cross-wire readiness"
    );

    let detached = create_agent(
        &runtime,
        "detached",
        "Detached Agent",
        "detached description",
        "detached-label",
        "readiness-detached-agent",
    );
    let (detached_endpoint, detached_generation) =
        attach(&runtime, &detached, "readiness-detached-endpoint");
    bind_mcp_app(&runtime, &detached, &detached_endpoint, detached_generation);
    assert_eq!(
        listed_agent(&runtime, &detached)["production_auto_resume_available"],
        true
    );
    let detached_result = runtime.detach_agent_endpoint(
        None,
        webcodex_tool_contracts::DetachAgentEndpointInput {
            endpoint_id: detached_endpoint.clone(),
        },
    );
    assert!(detached_result.success, "{:?}", detached_result.output);
    let detached_listing = listed_agent(&runtime, &detached);
    assert_eq!(detached_listing["active_endpoint_count"], 0);
    assert_eq!(detached_listing["production_auto_resume_available"], false);

    let expired = create_agent(
        &runtime,
        "expired",
        "Expired Agent",
        "expired description",
        "expired-label",
        "readiness-expired-agent",
    );
    let (expired_endpoint, expired_generation) =
        attach(&runtime, &expired, "readiness-expired-endpoint");
    bind_mcp_app(&runtime, &expired, &expired_endpoint, expired_generation);
    db.conn_for_tests()
        .execute(
            "UPDATE wc_agent_endpoints SET lease_expires_at_unix_ms = 0 WHERE endpoint_id = ?1",
            [&expired_endpoint],
        )
        .unwrap();
    let expired_listing = listed_agent(&runtime, &expired);
    assert_eq!(expired_listing["active_endpoint_count"], 0);
    assert_eq!(
        expired_listing["production_auto_resume_available"], false,
        "an expired durable Endpoint must fail closed even while its local binding still exists"
    );

    let stale = create_agent(
        &runtime,
        "stale",
        "Stale Agent",
        "stale description",
        "stale-label",
        "readiness-stale-agent",
    );
    let (stale_endpoint, stale_generation) = attach(&runtime, &stale, "readiness-stale-endpoint");
    bind_mcp_app(&runtime, &stale, &stale_endpoint, stale_generation);
    db.conn_for_tests()
        .execute(
            "UPDATE wc_agent_identities
             SET current_controller_generation = current_controller_generation + 1
             WHERE agent_id = ?1",
            [&stale],
        )
        .unwrap();
    let stale_listing = listed_agent(&runtime, &stale);
    assert_eq!(stale_listing["active_endpoint_count"], 0);
    assert_eq!(
        stale_listing["production_auto_resume_available"], false,
        "a stale generation must not remain continuation-ready"
    );
}

#[test]
fn offline_restart_and_replacement_dispatch_the_same_logical_wake() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("restart.db");
    let db = Arc::new(Database::open(&path).unwrap());
    let runtime = runtime_with_db(db.clone());
    let agent_a = create_agent(
        &runtime,
        "sender",
        "Sender",
        "sender description",
        "sender-label",
        "restart-agent-a",
    );
    let agent_b = create_agent(
        &runtime,
        "offline",
        "Offline Agent",
        "offline description",
        "offline-label",
        "restart-agent-b",
    );
    let (endpoint_a, generation_a) = attach(&runtime, &agent_a, "restart-endpoint-a");
    let (endpoint_b, generation_b) = attach(&runtime, &agent_b, "restart-endpoint-b");
    let conversation_id = create_conversation(&runtime, &agent_a, &agent_b, "restart-conversation");
    post_as_agent(
        &runtime,
        &conversation_id,
        "queued while no usable Host adapter exists",
        &agent_a,
        &endpoint_a,
        generation_a,
        &agent_b,
        Some("restart-message"),
        None,
        None,
    );
    let logical_wake_id = wake_id_for(&db, &agent_b);
    assert_eq!(
        db.agent_wake(&logical_wake_id).unwrap().unwrap().state,
        AgentWakeState::Pending
    );

    let recovered_binding = bind_mcp_app(&runtime, &agent_b, &endpoint_b, generation_b);
    let persisted_fingerprint = endpoint_recovery_fingerprint(&db, &endpoint_b)
        .expect("a live MCP App must persist only its restart recovery fingerprint");
    assert_eq!(persisted_fingerprint.len(), 64);
    assert_ne!(persisted_fingerprint, recovered_binding);
    assert_eq!(
        db.agent_wake(&logical_wake_id).unwrap().unwrap().state,
        AgentWakeState::Pending
    );

    drop(runtime);
    drop(db);
    let reopened = Arc::new(Database::open(&path).unwrap());
    let ownership = crate::ServerInstanceGuard::acquire(&reopened).unwrap();
    reopened
        .recover_agent_wakes_for_server_takeover(&ownership, chrono::Utc::now().timestamp_millis())
        .unwrap();
    let runtime = runtime_with_db(reopened.clone()).with_model_workflow_policy(
        crate::model_workflow::ModelWorkflowPolicy::from_values(None, Some("unattended")).unwrap(),
    );
    let restart_listing = listed_agent(&runtime, &agent_b);
    assert_eq!(restart_listing["active_endpoint_count"], 1);
    assert_eq!(
        restart_listing["production_auto_resume_available"], false,
        "Server restart must drop process-local continuation readiness"
    );
    let bootstrap = runtime.bootstrap_agent_conversation(
        None,
        agent_b.clone(),
        endpoint_b.clone(),
        generation_b,
        Some(conversation_id.clone()),
        Some(logical_wake_id.clone()),
        None,
    );
    assert!(bootstrap.success, "{:?}", bootstrap.output);
    assert_eq!(bootstrap.output["endpoint"]["wake_capable"], false);
    assert_eq!(
        bootstrap.output["host_binding"]["adapter_registered"],
        false
    );
    assert_eq!(
        bootstrap.output["host_binding"]["production_auto_resume_available"],
        false
    );
    assert_eq!(bootstrap.output["wake"]["wake_id"], logical_wake_id);

    let old_process_registration = runtime.register_agent_continuation_adapter(
        None,
        agent_b.clone(),
        endpoint_b.clone(),
        generation_b,
        Arc::new(FakeHostAdapter::delivered()),
    );
    assert!(!old_process_registration.success);
    assert_eq!(
        old_process_registration.output["error_kind"], "endpoint_not_attached_in_process",
        "a successor process cannot assume a pre-restart Host callback survived"
    );
    let wrong_binding = "wc_host_binding_u7u7u7u7u7u7u7u7u7u7uw".to_string();
    let wrong_state = runtime.agent_continuation_state(
        None,
        agent_b.clone(),
        endpoint_b.clone(),
        generation_b,
        wrong_binding,
    );
    assert!(!wrong_state.success);
    assert_eq!(wrong_state.output["error_kind"], "host_binding_stale");

    let restart_state = runtime.agent_continuation_state(
        None,
        agent_b.clone(),
        endpoint_b.clone(),
        generation_b,
        recovered_binding.clone(),
    );
    assert!(restart_state.success, "{:?}", restart_state.output);
    assert_eq!(
        restart_state.output["agent_continuation"]["host_binding"]["bound"],
        false
    );
    assert_eq!(
        restart_state.output["agent_continuation"]["recovery"]["kind"],
        "host_binding_missing_in_process"
    );
    assert_eq!(
        restart_state.output["agent_continuation"]["wake"]["state"],
        "pending"
    );
    assert!(
        reopened
            .agent_wake_attempts(&logical_wake_id)
            .unwrap()
            .is_empty(),
        "a restart recovery observation must not claim or dispatch the pending Wake"
    );

    let stale_generation_state = runtime.agent_continuation_state(
        None,
        agent_b.clone(),
        endpoint_b.clone(),
        generation_b + 1,
        recovered_binding.clone(),
    );
    assert!(!stale_generation_state.success);
    assert_eq!(
        stale_generation_state.output["error_kind"], "endpoint_generation_stale",
        "restart recovery must not bypass exact controller-generation fencing"
    );
    let old_app_registration = runtime.agent_continuation_bind(
        None,
        agent_b.clone(),
        endpoint_b.clone(),
        generation_b,
        recovered_binding.clone(),
    );
    assert!(
        old_app_registration.success,
        "{:?}",
        old_app_registration.output
    );
    assert_eq!(
        listed_agent(&runtime, &agent_b)["production_auto_resume_available"],
        true,
        "successful Host rebind must restore continuation readiness"
    );
    assert_eq!(
        old_app_registration.output["agent_continuation"]["host_binding"]["bound"],
        true,
        "the exact fingerprint-proven View may recreate only its MCP App process-local binding after takeover"
    );
    let recovered_state = runtime.agent_continuation_state(
        None,
        agent_b.clone(),
        endpoint_b.clone(),
        generation_b,
        recovered_binding,
    );
    assert!(recovered_state.success, "{:?}", recovered_state.output);
    assert!(recovered_state.output["agent_continuation"]["recovery"].is_null());

    let (replacement_endpoint, replacement_generation) =
        attach(&runtime, &agent_b, "restart-endpoint-b2");
    assert_eq!(replacement_generation, generation_b + 1);
    let replacement_binding = bind_mcp_app(
        &runtime,
        &agent_b,
        &replacement_endpoint,
        replacement_generation,
    );
    let unbound_replacement = runtime.agent_continuation_unbind(
        None,
        agent_b.clone(),
        replacement_endpoint.clone(),
        replacement_generation,
        replacement_binding,
    );
    assert!(
        unbound_replacement.success,
        "{:?}",
        unbound_replacement.output
    );
    assert_eq!(
        reopened.agent_wake(&logical_wake_id).unwrap().unwrap().state,
        AgentWakeState::Pending,
        "fresh replacement App bind/unbind must preserve a pre-fence logical Wake for another eligible carrier"
    );
    let replacement_adapter = Arc::new(FakeHostAdapter::delivered());
    let registration = runtime.register_agent_continuation_adapter(
        None,
        agent_b.clone(),
        replacement_endpoint.clone(),
        replacement_generation,
        replacement_adapter.clone(),
    );
    assert!(registration.success);
    wait_until("replacement continuation dispatch", || {
        replacement_adapter.dispatch_count() == 1
    });
    assert_eq!(
        replacement_adapter.latest_envelope().wake_id,
        logical_wake_id
    );
    let replayed_old = runtime.attach_agent_endpoint(
        None,
        webcodex_tool_contracts::RotateAgentContinuationEndpointInput {
            agent_id: agent_b.clone(),
            host: "Deterministic Host".to_string(),
            client_attachment_id: Some("attachment-restart-endpoint-b".to_string()),
            idempotency_key: "restart-endpoint-b".to_string(),
        },
    );
    assert!(replayed_old.success, "{:?}", replayed_old.output);
    assert_eq!(replayed_old.output["replayed"], true);
    assert_eq!(replayed_old.output["endpoint"]["endpoint_id"], endpoint_b);
    assert_eq!(
        replayed_old.output["endpoint"]["controller_generation"],
        generation_b
    );
    let stale_registration = runtime.register_agent_continuation_adapter(
        None,
        agent_b.clone(),
        endpoint_b,
        generation_b,
        Arc::new(FakeHostAdapter::delivered()),
    );
    assert!(!stale_registration.success);
    assert_eq!(
        stale_registration.output["error_kind"], "endpoint_expired",
        "the stale generation cannot register itself again"
    );
    let bootstrap = runtime.bootstrap_agent_conversation(
        None,
        agent_b,
        replacement_endpoint,
        replacement_generation,
        Some(conversation_id),
        Some(logical_wake_id),
        None,
    );
    assert!(bootstrap.success, "{:?}", bootstrap.output);
    assert_eq!(
        bootstrap.output["host_binding"]["adapter_registered"], true,
        "a rejected stale registration must not dislodge the current binding"
    );
}

#[test]
fn late_first_chatgpt_mount_recovers_only_from_attaching_host_window() {
    let temp = tempfile::tempdir().unwrap();
    let db = Arc::new(Database::open(&temp.path().join("late-first-chatgpt.db")).unwrap());
    let runtime = runtime_with_db(db.clone());
    let agent = create_agent(
        &runtime,
        "late-first-chatgpt",
        "Late first ChatGPT mount",
        "test only",
        "continuation",
        "late-first-agent",
    );
    let origin = crate::client_window::ClientWindow::from_opaque(
        "openai-session",
        "late-first-mount-chatgpt-session",
    )
    .unwrap();
    let different = crate::client_window::ClientWindow::from_opaque(
        "openai-session",
        "a-different-chatgpt-session",
    )
    .unwrap();
    let created = runtime.attach_agent_endpoint_for_window(
        None,
        Some(&origin),
        webcodex_tool_contracts::RotateAgentContinuationEndpointInput {
            agent_id: agent.clone(),
            host: "ChatGPT".into(),
            client_attachment_id: Some("late-first-view".into()),
            idempotency_key: "late-first-endpoint".into(),
        },
    );
    assert!(created.success, "{:?}", created.output);
    assert_eq!(created.output["endpoint"]["wake_capable"], false);
    let endpoint = created.output["endpoint"]["endpoint_id"]
        .as_str()
        .unwrap()
        .to_string();
    let generation = created.output["endpoint"]["controller_generation"]
        .as_i64()
        .unwrap();
    assert_eq!(generation, 1);
    assert_eq!(
        endpoint_client_window_key(&db, &endpoint).as_deref(),
        Some(origin.key()),
    );
    assert!(endpoint_recovery_fingerprint(&db, &endpoint).is_none());
    let card =
        runtime.present_agent_continuation(None, agent.clone(), endpoint.clone(), generation);
    assert!(card.success, "{:?}", card.output);
    assert_eq!(
        card.output["agent_continuation"]["host_binding"]["bound"],
        false
    );
    assert_eq!(
        endpoint_recovery_fingerprint(&db, &endpoint),
        None,
        "presentation must not create a live binding or dispatch",
    );

    // The Host defers its very first iframe mount past the 120-second lease.
    db.conn_for_tests()
        .execute(
            "UPDATE wc_agent_endpoints SET lease_expires_at_unix_ms = 0
         WHERE endpoint_id = ?1",
            [&endpoint],
        )
        .unwrap();
    let foreign = runtime.agent_continuation_recover_endpoint_for_window(
        None,
        Some(&different),
        agent.clone(),
        endpoint.clone(),
        generation,
        "wc_host_binding_IiIiIiIiIiIiIiIiIiIiIg".into(),
    );
    assert!(!foreign.success);
    assert_eq!(foreign.output["error_kind"], "host_binding_stale");
    let recovered = runtime.agent_continuation_recover_endpoint_for_window(
        None,
        Some(&origin),
        agent.clone(),
        endpoint.clone(),
        generation,
        "wc_host_binding_MzMzMzMzMzMzMzMzMzMzMw".into(),
    );
    assert!(recovered.success, "{:?}", recovered.output);
    assert_eq!(
        recovered.output["endpoint_recovery"]["kind"],
        "endpoint_replaced"
    );
    assert_eq!(recovered.output["state_changed"], true);
    let successor = recovered.output["endpoint_recovery"]["replacement"]["endpoint_id"]
        .as_str()
        .unwrap()
        .to_string();
    let next_generation = recovered.output["endpoint_recovery"]["replacement"]
        ["controller_generation"]
        .as_i64()
        .unwrap();
    assert_eq!(next_generation, generation + 1);
    assert_eq!(
        recovered.output["agent_continuation"]["host_binding"]["bound"], false,
        "recovery cannot register a Host carrier or wake a model",
    );
    assert_eq!(
        endpoint_client_window_key(&db, &successor).as_deref(),
        Some(origin.key()),
    );

    // Only the same canonical Window may mount the recovered Endpoint.
    let denied = runtime.agent_continuation_bind_for_window(
        None,
        Some(&different),
        agent.clone(),
        successor.clone(),
        next_generation,
        "wc_host_binding_EREREREREREREREREREREQ".into(),
    );
    assert!(!denied.success);
    assert_eq!(denied.output["error_kind"], "host_binding_stale");
    let accepted = runtime.agent_continuation_bind_for_window(
        None,
        Some(&origin),
        agent,
        successor,
        next_generation,
        "wc_host_binding_EREREREREREREREREREREQ".into(),
    );
    assert!(accepted.success, "{:?}", accepted.output);
    assert_eq!(
        accepted.output["agent_continuation"]["host_binding"]["bound"],
        true
    );
}

#[test]
fn non_chatgpt_window_at_attachment_keeps_inert_legacy_behavior() {
    let temp = tempfile::tempdir().unwrap();
    let db = Arc::new(Database::open(&temp.path().join("non-host-window.db")).unwrap());
    let runtime = runtime_with_db(db.clone());
    let agent = create_agent(
        &runtime,
        "non-host-window",
        "Non-host",
        "test only",
        "legacy",
        "non-host-agent",
    );
    let arbitrary = crate::client_window::ClientWindow::for_test("not-chatgpt");
    let result = runtime.attach_agent_endpoint_for_window(
        None,
        Some(&arbitrary),
        webcodex_tool_contracts::RotateAgentContinuationEndpointInput {
            agent_id: agent,
            host: "Desktop".into(),
            client_attachment_id: None,
            idempotency_key: "non-host-attach".into(),
        },
    );
    assert!(result.success, "{:?}", result.output);
    let endpoint = result.output["endpoint"]["endpoint_id"].as_str().unwrap();
    assert!(endpoint_client_window_key(&db, endpoint).is_none());
    assert_eq!(result.output["endpoint"]["wake_capable"], false);
}

#[test]
fn mcp_app_restart_recovery_fingerprint_fences_replaced_and_unbound_views() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("restart-view-fingerprint.db");
    let db = Arc::new(Database::open(&path).unwrap());
    let runtime = runtime_with_db(db.clone());
    let agent = create_agent(
        &runtime,
        "restart-view-agent",
        "Restart View Agent",
        "restart view description",
        "restart-view-label",
        "restart-view-agent-create",
    );
    let (endpoint, generation) = attach(&runtime, &agent, "restart-view-endpoint");
    let view_a = bind_mcp_app(&runtime, &agent, &endpoint, generation);
    let fingerprint_a = endpoint_recovery_fingerprint(&db, &endpoint).unwrap();
    assert_eq!(fingerprint_a.len(), 64);
    assert_ne!(fingerprint_a, view_a);

    let view_b = bind_mcp_app(&runtime, &agent, &endpoint, generation);
    let fingerprint_b = endpoint_recovery_fingerprint(&db, &endpoint).unwrap();
    assert_ne!(view_a, view_b);
    assert_ne!(
        fingerprint_a, fingerprint_b,
        "replacement must replace durable recovery provenance"
    );
    let stale_before_restart = runtime.agent_continuation_state(
        None,
        agent.clone(),
        endpoint.clone(),
        generation,
        view_a.clone(),
    );
    assert!(!stale_before_restart.success);
    assert_eq!(
        stale_before_restart.output["error_kind"],
        "host_binding_stale"
    );

    drop(runtime);
    drop(db);
    let reopened = Arc::new(Database::open(&path).unwrap());
    let ownership = crate::ServerInstanceGuard::acquire(&reopened).unwrap();
    reopened
        .recover_agent_wakes_for_server_takeover(&ownership, chrono::Utc::now().timestamp_millis())
        .unwrap();
    assert_eq!(
        endpoint_recovery_fingerprint(&reopened, &endpoint),
        Some(fingerprint_b)
    );
    let runtime = runtime_with_db(reopened.clone());

    let stale_a = runtime.agent_continuation_state(
        None,
        agent.clone(),
        endpoint.clone(),
        generation,
        view_a.clone(),
    );
    assert!(!stale_a.success);
    assert_eq!(stale_a.output["error_kind"], "host_binding_stale");
    let wrong_view = "wc_host_binding______________________w".to_string();
    let wrong = runtime.agent_continuation_state(
        None,
        agent.clone(),
        endpoint.clone(),
        generation,
        wrong_view,
    );
    assert!(!wrong.success);
    assert_eq!(wrong.output["error_kind"], "host_binding_stale");
    let stale_generation = runtime.agent_continuation_state(
        None,
        agent.clone(),
        endpoint.clone(),
        generation + 1,
        view_b.clone(),
    );
    assert!(!stale_generation.success);
    assert_eq!(
        stale_generation.output["error_kind"],
        "endpoint_generation_stale"
    );

    let current_b = runtime.agent_continuation_state(
        None,
        agent.clone(),
        endpoint.clone(),
        generation,
        view_b.clone(),
    );
    assert!(current_b.success, "{:?}", current_b.output);
    assert_eq!(
        current_b.output["agent_continuation"]["recovery"]["kind"],
        "host_binding_missing_in_process"
    );
    let rebound = runtime.agent_continuation_bind(
        None,
        agent.clone(),
        endpoint.clone(),
        generation,
        view_b.clone(),
    );
    assert!(rebound.success, "{:?}", rebound.output);

    let unbound = runtime.agent_continuation_unbind(
        None,
        agent.clone(),
        endpoint.clone(),
        generation,
        view_b.clone(),
    );
    assert!(unbound.success, "{:?}", unbound.output);
    assert!(endpoint_recovery_fingerprint(&reopened, &endpoint).is_none());
    drop(runtime);
    drop(ownership);
    drop(reopened);

    let reopened = Arc::new(Database::open(&path).unwrap());
    let ownership = crate::ServerInstanceGuard::acquire(&reopened).unwrap();
    reopened
        .recover_agent_wakes_for_server_takeover(&ownership, chrono::Utc::now().timestamp_millis())
        .unwrap();
    let runtime = runtime_with_db(reopened);
    for stale_binding in [view_a, view_b] {
        let state = runtime.agent_continuation_state(
            None,
            agent.clone(),
            endpoint.clone(),
            generation,
            stale_binding,
        );
        assert!(!state.success);
        assert_eq!(state.output["error_kind"], "host_binding_stale");
    }
}

#[tokio::test]
async fn standby_card_recovers_only_after_same_window_successor_disappears() {
    let temp = tempfile::tempdir().unwrap();
    let db = Arc::new(Database::open(&temp.path().join("standby-card.db")).unwrap());
    let runtime = runtime_with_db(db.clone());
    let agent = create_agent(&runtime, "standby-card-agent", "Standby Card Agent",
        "standby recovery", "standby-label", "standby-create");
    let (endpoint, generation) = attach(&runtime, &agent, "standby-endpoint");
    let window = crate::client_window::ClientWindow::for_test("standby-window");
    let foreign = crate::client_window::ClientWindow::for_test("standby-foreign-window");
    let a = "wc_host_binding_qqqqqqqqqqqqqqqqqqqqqg".to_string();
    let b = "wc_host_binding_EREREREREREREREREREREQ".to_string();
    for binding in [&a, &b] {
        assert!(runtime.agent_continuation_bind_for_window(None, Some(&window),
            agent.clone(), endpoint.clone(), generation, binding.clone()).success);
    }
    let standby = runtime.agent_continuation_bind_and_recover_for_window(
        None, Some(&window), agent.clone(), endpoint.clone(), generation, a.clone(), true,
    ).await;
    assert_eq!(standby.output, serde_json::json!({"view_superseded": true, "state_changed": false}));
    let denied = runtime.agent_continuation_bind_and_recover_for_window(
        None, Some(&foreign), agent.clone(), endpoint.clone(), generation, a.clone(), true,
    ).await;
    assert!(!denied.success);
    assert!(runtime.agent_continuation_unbind_for_window(None, Some(&window),
        agent.clone(), endpoint.clone(), generation, b.clone()).success);
    let recovered = runtime.agent_continuation_bind_and_recover_for_window(
        None, Some(&window), agent.clone(), endpoint.clone(), generation, a.clone(), true,
    ).await;
    assert!(recovered.success, "{:?}", recovered.output);
    assert_eq!(recovered.output["agent_continuation"]["host_binding"]["bound"], true);
    assert_eq!(recovered.output["agent_continuation"]["controller_generation"], generation);
    let former = runtime.agent_continuation_bind_and_recover_for_window(
        None, Some(&window), agent.clone(), endpoint.clone(), generation, b, true,
    ).await;
    assert_eq!(former.output, serde_json::json!({"view_superseded": true, "state_changed": false}));
}

#[test]
fn newer_same_window_card_retires_old_view_without_rotating_endpoint() {
    let temp = tempfile::tempdir().unwrap();
    let db = Arc::new(Database::open(&temp.path().join("card-refresh.db")).unwrap());
    let runtime = runtime_with_db(db.clone());
    let agent = create_agent(&runtime, "card-refresh-agent", "Card Refresh Agent",
        "card refresh", "card-refresh-label", "card-refresh-create");
    let (endpoint, generation) = attach(&runtime, &agent, "card-refresh-endpoint");
    let window = crate::client_window::ClientWindow::for_test("card-refresh-window");
    let foreign = crate::client_window::ClientWindow::for_test("card-refresh-other");
    let mut previous: Option<String> = None;
    // New message Views replace the same generation; old Views never renew it.
    for binding in ["wc_host_binding_qqqqqqqqqqqqqqqqqqqqqg",
                    "wc_host_binding_EREREREREREREREREREREQ",
                    "wc_host_binding_mZmZmZmZmZmZmZmZmZmZmQ"] {
        let fresh = runtime.agent_continuation_bind_for_window(None, Some(&window),
            agent.clone(), endpoint.clone(), generation, binding.into());
        assert!(fresh.success, "{:?}", fresh.output);
        if let Some(old) = previous {
            let retired = runtime.agent_continuation_state_for_window(None, Some(&window),
                agent.clone(), endpoint.clone(), generation, old.clone());
            assert!(retired.success, "{:?}", retired.output);
            assert_eq!(retired.output, serde_json::json!({"view_superseded": true}));
            let denied = runtime.agent_continuation_state_for_window(None, Some(&foreign),
                agent.clone(), endpoint.clone(), generation, old.clone());
            assert!(!denied.success);
            let _ = runtime.agent_continuation_unbind_for_window(None, Some(&window),
                agent.clone(), endpoint.clone(), generation, old);
        }
        let live = runtime.agent_continuation_state_for_window(None, Some(&window),
            agent.clone(), endpoint.clone(), generation, binding.into());
        assert!(live.success, "{:?}", live.output);
        assert_eq!(live.output["agent_continuation"]["host_binding"]["bound"], true);
        assert_eq!(live.output["agent_continuation"]["controller_generation"], generation);
        previous = Some(binding.into());
    }
}

#[test]
fn mcp_app_restart_refresh_recovers_only_same_client_window_without_attachment_shortcut() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("restart-refresh-window.db");
    let db = Arc::new(Database::open(&path).unwrap());
    let runtime = runtime_with_db(db.clone());
    let agent = create_agent(
        &runtime,
        "restart-refresh-agent",
        "Restart Refresh Agent",
        "restart refresh description",
        "restart-refresh-label",
        "restart-refresh-agent-create",
    );
    let (endpoint, generation) = attach(&runtime, &agent, "restart-refresh-endpoint");
    let window_a = crate::client_window::ClientWindow::for_test("refresh-window-a");
    let window_b = crate::client_window::ClientWindow::for_test("refresh-window-b");
    let mut old_binding = "wc_host_binding_qqqqqqqqqqqqqqqqqqqqqg".to_string();
    let initial = runtime.agent_continuation_bind_for_window(
        None,
        Some(&window_a),
        agent.clone(),
        endpoint.clone(),
        generation,
        old_binding.clone(),
    );
    assert!(initial.success, "{:?}", initial.output);
    assert_eq!(
        endpoint_client_window_key(&db, &endpoint).as_deref(),
        Some(window_a.key())
    );
    assert_ne!(window_a.key(), "refresh-window-a");

    // Once the fresh attachment has established Window provenance, an iframe
    // refresh in the same process may rotate its binding fence, but another
    // Window cannot exploit the still-present attached_endpoints entry.
    let pre_restart_unbind = runtime.agent_continuation_unbind_for_window(
        None,
        Some(&window_a),
        agent.clone(),
        endpoint.clone(),
        generation,
        old_binding.clone(),
    );
    assert!(
        pre_restart_unbind.success,
        "{:?}",
        pre_restart_unbind.output
    );
    assert!(endpoint_recovery_fingerprint(&db, &endpoint).is_none());
    assert_eq!(
        endpoint_client_window_key(&db, &endpoint).as_deref(),
        Some(window_a.key())
    );
    let same_process_stale = runtime.agent_continuation_bind_for_window(
        None,
        Some(&window_b),
        agent.clone(),
        endpoint.clone(),
        generation,
        "wc_host_binding_mZmZmZmZmZmZmZmZmZmZmQ".to_string(),
    );
    assert!(!same_process_stale.success);
    assert_eq!(
        same_process_stale.output["error_kind"],
        "host_binding_stale"
    );
    old_binding = "wc_host_binding_EREREREREREREREREREREQ".to_string();
    let same_process_refresh = runtime.agent_continuation_bind_for_window(
        None,
        Some(&window_a),
        agent.clone(),
        endpoint.clone(),
        generation,
        old_binding.clone(),
    );
    assert!(
        same_process_refresh.success,
        "{:?}",
        same_process_refresh.output
    );
    assert!(endpoint_recovery_fingerprint(&db, &endpoint).is_some());

    drop(runtime);
    drop(db);
    let reopened = Arc::new(Database::open(&path).unwrap());
    let ownership = crate::ServerInstanceGuard::acquire(&reopened).unwrap();
    reopened
        .recover_agent_wakes_for_server_takeover(&ownership, chrono::Utc::now().timestamp_millis())
        .unwrap();
    let runtime = runtime_with_db(reopened.clone());

    // Even possession of the exact old iframe fence cannot cross an explicit
    // durable ClientWindow mismatch after takeover.
    let stale_window_state = runtime.agent_continuation_state_for_window(
        None,
        Some(&window_b),
        agent.clone(),
        endpoint.clone(),
        generation,
        old_binding.clone(),
    );
    assert!(!stale_window_state.success);
    assert_eq!(
        stale_window_state.output["error_kind"],
        "host_binding_stale"
    );
    let stale_window_bind = runtime.agent_continuation_bind_for_window(
        None,
        Some(&window_b),
        agent.clone(),
        endpoint.clone(),
        generation,
        old_binding.clone(),
    );
    assert!(!stale_window_bind.success);
    assert_eq!(stale_window_bind.output["error_kind"], "host_binding_stale");

    let restart_state = runtime.agent_continuation_state_for_window(
        None,
        Some(&window_a),
        agent.clone(),
        endpoint.clone(),
        generation,
        old_binding.clone(),
    );
    assert!(restart_state.success, "{:?}", restart_state.output);
    assert_eq!(
        restart_state.output["agent_continuation"]["recovery"]["kind"],
        "host_binding_missing_in_process"
    );
    let rebound = runtime.agent_continuation_bind_for_window(
        None,
        Some(&window_a),
        agent.clone(),
        endpoint.clone(),
        generation,
        old_binding.clone(),
    );
    assert!(rebound.success, "{:?}", rebound.output);

    // A refresh tears down the old iframe. Its exact unbind withdraws only the
    // iframe fence/fingerprint; the canonical Host-window continuity survives.
    let unbound = runtime.agent_continuation_unbind_for_window(
        None,
        Some(&window_a),
        agent.clone(),
        endpoint.clone(),
        generation,
        old_binding,
    );
    assert!(unbound.success, "{:?}", unbound.output);
    assert_eq!(unbound.output["wake_capable"], false);
    assert!(endpoint_recovery_fingerprint(&reopened, &endpoint).is_none());
    assert_eq!(
        endpoint_client_window_key(&reopened, &endpoint).as_deref(),
        Some(window_a.key())
    );

    // Window continuity must not secretly repopulate the process-local fresh
    // attachment registry. Push carriers remain restart-strict.
    let stale_push = runtime.register_agent_continuation_adapter(
        None,
        agent.clone(),
        endpoint.clone(),
        generation,
        Arc::new(FakeHostAdapter::delivered()),
    );
    assert!(!stale_push.success);
    assert_eq!(
        stale_push.output["error_kind"],
        "endpoint_not_attached_in_process"
    );

    let refreshed_binding = "wc_host_binding_u7u7u7u7u7u7u7u7u7u7uw".to_string();
    let refreshed = runtime.agent_continuation_bind_for_window(
        None,
        Some(&window_a),
        agent.clone(),
        endpoint.clone(),
        generation,
        refreshed_binding.clone(),
    );
    assert!(refreshed.success, "{:?}", refreshed.output);

    let foreign_window_state = runtime.agent_continuation_state_for_window(
        None,
        Some(&window_b),
        agent.clone(),
        endpoint.clone(),
        generation,
        refreshed_binding.clone(),
    );
    assert!(!foreign_window_state.success);
    assert_eq!(
        foreign_window_state.output["error_kind"],
        "host_binding_stale"
    );
    let foreign_window_binding = "wc_host_binding_zMzMzMzMzMzMzMzMzMzMzA".to_string();
    let foreign_window_bind = runtime.agent_continuation_bind_for_window(
        None,
        Some(&window_b),
        agent.clone(),
        endpoint.clone(),
        generation,
        foreign_window_binding,
    );
    assert!(!foreign_window_bind.success);
    assert_eq!(
        foreign_window_bind.output["error_kind"],
        "host_binding_stale"
    );

    let refreshed_unbind = runtime.agent_continuation_unbind_for_window(
        None,
        Some(&window_a),
        agent.clone(),
        endpoint.clone(),
        generation,
        refreshed_binding,
    );
    assert!(refreshed_unbind.success, "{:?}", refreshed_unbind.output);
    assert!(endpoint_recovery_fingerprint(&reopened, &endpoint).is_none());
    assert_eq!(
        endpoint_client_window_key(&reopened, &endpoint).as_deref(),
        Some(window_a.key())
    );

    // Missing Window metadata does not get the Window-continuity path. With the
    // fingerprint cleared by unbind, a new iframe fence remains stale.
    let no_window_binding = "wc_host_binding_3d3d3d3d3d3d3d3d3d3d3Q".to_string();
    let no_window = runtime.agent_continuation_bind(
        None,
        agent.clone(),
        endpoint.clone(),
        generation,
        no_window_binding,
    );
    assert!(!no_window.success);
    assert_eq!(no_window.output["error_kind"], "host_binding_stale");

    // Ordinary Endpoint lifecycle remains authoritative over Window continuity.
    let (_replacement, replacement_generation) =
        attach(&runtime, &agent, "restart-refresh-replacement");
    assert_eq!(replacement_generation, generation + 1);
    assert!(endpoint_client_window_key(&reopened, &endpoint).is_none());
    let expired = runtime.agent_continuation_state_for_window(
        None,
        Some(&window_a),
        agent,
        endpoint,
        generation,
        "wc_host_binding_7u7u7u7u7u7u7u7u7u7u7g".to_string(),
    );
    assert!(!expired.success);
    assert_eq!(expired.output["error_kind"], "endpoint_expired");
}

#[tokio::test]
async fn mcp_app_expired_endpoint_replacement_recovers_same_window_card_and_pending_wake() {
    let temp = tempfile::tempdir().unwrap();
    let db = Arc::new(Database::open(&temp.path().join("expired-endpoint-recovery.db")).unwrap());
    let runtime = runtime_with_db(db.clone());
    let sender = create_agent(
        &runtime,
        "expired-recovery-sender",
        "Expired Recovery Sender",
        "sender description",
        "sender-label",
        "expired-recovery-sender-create",
    );
    let receiver = create_agent(
        &runtime,
        "expired-recovery-receiver",
        "Expired Recovery Receiver",
        "receiver description",
        "receiver-label",
        "expired-recovery-receiver-create",
    );
    let (sender_endpoint, sender_generation) =
        attach(&runtime, &sender, "expired-recovery-sender-endpoint");
    let (endpoint, generation) = attach(&runtime, &receiver, "expired-recovery-endpoint");
    let conversation = create_conversation(
        &runtime,
        &sender,
        &receiver,
        "expired-recovery-conversation",
    );
    let window_a = crate::client_window::ClientWindow::for_test("expired-recovery-window-a");
    let window_b = crate::client_window::ClientWindow::for_test("expired-recovery-window-b");
    let old_binding = "wc_host_binding_EREREREREREREREREREREQ".to_string();
    let bound = runtime.agent_continuation_bind_for_window(
        None,
        Some(&window_a),
        receiver.clone(),
        endpoint.clone(),
        generation,
        old_binding.clone(),
    );
    assert!(bound.success, "{:?}", bound.output);
    assert_eq!(
        endpoint_client_window_key(&db, &endpoint).as_deref(),
        Some(window_a.key())
    );

    // The model-facing presentation must not open a card that cannot bind.
    for (window, allowed) in [(&window_a, true), (&window_b, false)] {
        let presented = runtime.present_agent_continuation_with_selector(
            None, Some(window), None, Some(receiver.clone()), Some(endpoint.clone()), Some(generation),
        );
        assert_eq!(presented.success, allowed, "{:?}", presented.output);
        if !allowed {
            assert_eq!(presented.output["error_kind"], "host_window_mismatch");
            assert_eq!(presented.output["state_changed"], false);
        }
    }
    assert_eq!(endpoint_client_window_key(&db, &endpoint).as_deref(), Some(window_a.key()));

    let live_probe = runtime.agent_continuation_recover_endpoint_for_window(
        None,
        Some(&window_a),
        receiver.clone(),
        endpoint.clone(),
        generation,
        old_binding.clone(),
    );
    assert!(live_probe.success, "{:?}", live_probe.output);
    assert_eq!(
        live_probe.output["endpoint_recovery"]["kind"],
        "controller_live"
    );
    assert!(live_probe.output["endpoint_recovery"]["replacement"].is_null());
    assert_eq!(live_probe.output["state_changed"], false);
    assert_eq!(
        live_probe.output["agent_continuation"]["controller_generation"],
        generation
    );

    // Model a full Host View close: exact unbind removes only the process-local
    // iframe fence while the durable same-Window continuity hash survives.
    let closed = runtime.agent_continuation_unbind_for_window(
        None,
        Some(&window_a),
        receiver.clone(),
        endpoint.clone(),
        generation,
        old_binding,
    );
    assert!(closed.success, "{:?}", closed.output);
    assert!(endpoint_recovery_fingerprint(&db, &endpoint).is_none());
    assert_eq!(
        endpoint_client_window_key(&db, &endpoint).as_deref(),
        Some(window_a.key())
    );
    db.conn_for_tests()
        .execute(
            "UPDATE wc_agent_endpoints SET lease_expires_at_unix_ms = 0 WHERE endpoint_id = ?1",
            [&endpoint],
        )
        .unwrap();

    // Work arrives while the View is closed and the old Endpoint lease is gone.
    post_as_agent(
        &runtime,
        &conversation,
        "queued while original ChatGPT View is closed past the Endpoint lease",
        &sender,
        &sender_endpoint,
        sender_generation,
        &receiver,
        Some("expired-recovery-message"),
        None,
        None,
    );
    let wake_id = wake_id_for(&db, &receiver);
    assert_eq!(
        db.agent_wake(&wake_id).unwrap().unwrap().state,
        AgentWakeState::Pending
    );
    let durable_counts = (
        count(&db, "wc_conversation_messages"),
        count(&db, "wc_agent_deliveries"),
        count(&db, "wc_agent_wakes"),
    );
    assert_eq!(durable_counts, (1, 1, 1));

    let foreign_window = runtime.agent_continuation_recover_endpoint_for_window(
        None,
        Some(&window_b),
        receiver.clone(),
        endpoint.clone(),
        generation,
        "wc_host_binding_IiIiIiIiIiIiIiIiIiIiIg".to_string(),
    );
    assert!(!foreign_window.success);
    assert_eq!(foreign_window.output["error_kind"], "host_binding_stale");

    // Reopening/refreshing the original Conversation creates a new iframe fence,
    // but the Host sideband still proves the same canonical Window.
    let refreshed_binding = "wc_host_binding_MzMzMzMzMzMzMzMzMzMzMw".to_string();
    let bind_observation = runtime.agent_continuation_bind_and_recover_for_window(
        None, Some(&window_a), receiver.clone(), endpoint.clone(), generation, refreshed_binding.clone(), false,
    ).await;
    assert!(bind_observation.success, "{:?}", bind_observation.output);
    assert_eq!(bind_observation.output, serde_json::json!({
        "endpoint_recovery_required": true, "state_changed": false,
    }));
    assert_eq!(db.agent_wake(&wake_id).unwrap().unwrap().state, AgentWakeState::Pending);
    let recovered = runtime.agent_continuation_recover_endpoint_for_window(
        None,
        Some(&window_a),
        receiver.clone(),
        endpoint.clone(),
        generation,
        refreshed_binding.clone(),
    );
    assert!(recovered.success, "{:?}", recovered.output);
    assert_eq!(
        recovered.output["endpoint_recovery"]["kind"],
        "endpoint_replaced"
    );
    assert_eq!(recovered.output["state_changed"], true);
    assert_eq!(recovered.output["replayed"], false);
    let replacement_endpoint = recovered.output["endpoint_recovery"]["replacement"]["endpoint_id"]
        .as_str()
        .unwrap()
        .to_string();
    let replacement_generation = recovered.output["endpoint_recovery"]["replacement"]
        ["controller_generation"]
        .as_i64()
        .unwrap();
    assert_ne!(replacement_endpoint, endpoint);
    assert_eq!(replacement_generation, generation + 1);
    assert_eq!(
        recovered.output["endpoint_recovery"]["replacement"]["from_endpoint_id"],
        endpoint
    );
    assert_eq!(
        recovered.output["endpoint_recovery"]["replacement"]["from_controller_generation"],
        generation
    );
    assert_eq!(
        recovered.output["endpoint_recovery"]["replacement"]["reason"],
        "endpoint_expired"
    );
    assert_eq!(
        endpoint_client_window_key(&db, &replacement_endpoint).as_deref(),
        Some(window_a.key())
    );
    assert_eq!(
        db.agent_wake(&wake_id).unwrap().unwrap().state,
        AgentWakeState::Pending
    );
    assert_eq!(
        (
            count(&db, "wc_conversation_messages"),
            count(&db, "wc_agent_deliveries"),
            count(&db, "wc_agent_wakes"),
        ),
        durable_counts,
        "replacement must not duplicate Message, Delivery, or logical Wake"
    );

    // A lost successful replacement response replays the same E2/g2. The
    // iframe binding id is deliberately not the durable idempotency selector.
    let replay = runtime.agent_continuation_recover_endpoint_for_window(
        None,
        Some(&window_a),
        receiver.clone(),
        endpoint.clone(),
        generation,
        refreshed_binding,
    );
    assert!(replay.success, "{:?}", replay.output);
    assert_eq!(replay.output["replayed"], true);
    assert_eq!(replay.output["state_changed"], false);
    assert_eq!(
        replay.output["endpoint_recovery"]["replacement"]["endpoint_id"],
        replacement_endpoint
    );
    assert_eq!(
        replay.output["endpoint_recovery"]["replacement"]["controller_generation"],
        replacement_generation
    );

    let replay_from_other_window = runtime.agent_continuation_recover_endpoint_for_window(
        None,
        Some(&window_b),
        receiver.clone(),
        endpoint.clone(),
        generation,
        "wc_host_binding_RERERERERERERERERERERA".to_string(),
    );
    assert!(!replay_from_other_window.success);
    assert_eq!(
        replay_from_other_window.output["error_kind"],
        "communication_idempotency_conflict"
    );

    let new_binding = "wc_host_binding_VVVVVVVVVVVVVVVVVVVVVQ".to_string();
    let rebound = runtime.agent_continuation_bind_for_window(
        None,
        Some(&window_a),
        receiver.clone(),
        replacement_endpoint.clone(),
        replacement_generation,
        new_binding.clone(),
    );
    assert!(rebound.success, "{:?}", rebound.output);
    assert_eq!(
        rebound.output["agent_continuation"]["host_binding"]["bound"],
        true
    );

    let acquired = runtime.agent_continuation_wake_acquire_for_window(
        None,
        Some(&window_a),
        receiver.clone(),
        replacement_endpoint.clone(),
        replacement_generation,
        new_binding.clone(),
    );
    assert!(acquired.success, "{:?}", acquired.output);
    assert_eq!(acquired.output["wake"]["wake_id"], wake_id);
    let attempt_id = acquired.output["wake"]["attempt_id"]
        .as_str()
        .unwrap()
        .to_string();
    let prepared = runtime.agent_continuation_wake_prepare_for_window(
        None,
        Some(&window_a),
        receiver.clone(),
        replacement_endpoint.clone(),
        replacement_generation,
        new_binding.clone(),
        wake_id.clone(),
        attempt_id.clone(),
    );
    assert!(prepared.success, "{:?}", prepared.output);
    let automatic_message = prepared.output["app_protocol"]["automatic_message"]
        .as_str()
        .unwrap();
    let consume_token = resume_field(automatic_message, "consume_token");
    assert_eq!(
        resume_field(automatic_message, "endpoint_id"),
        replacement_endpoint
    );
    assert_eq!(
        resume_field(automatic_message, "controller_generation"),
        replacement_generation.to_string()
    );
    let acknowledged = runtime.agent_continuation_wake_finish_for_window(
        None,
        Some(&window_a),
        receiver.clone(),
        replacement_endpoint.clone(),
        replacement_generation,
        new_binding,
        wake_id.clone(),
        attempt_id,
        "dispatch_accepted".to_string(),
        None,
    );
    assert!(acknowledged.success, "{:?}", acknowledged.output);
    let consumed = runtime.consume_agent_wake(
        None,
        receiver.clone(),
        replacement_endpoint,
        replacement_generation,
        wake_id.clone(),
        consume_token,
    );
    assert!(consumed.success, "{:?}", consumed.output);
    assert_eq!(
        db.agent_wake(&wake_id).unwrap().unwrap().state,
        AgentWakeState::Consumed
    );
    assert_eq!(
        (
            count(&db, "wc_conversation_messages"),
            count(&db, "wc_agent_deliveries"),
            count(&db, "wc_agent_wakes"),
        ),
        durable_counts,
        "continuation consume remains distinct from Delivery consumption"
    );
}

#[test]
fn mcp_app_expired_endpoint_replacement_replays_across_server_restart_without_extra_generation() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("expired-endpoint-restart-recovery.db");
    let db = Arc::new(Database::open(&path).unwrap());
    let runtime = runtime_with_db(db.clone());
    let agent = create_agent(
        &runtime,
        "expired-restart-agent",
        "Expired Restart Agent",
        "restart recovery description",
        "restart-recovery-label",
        "expired-restart-agent-create",
    );
    let (endpoint, generation) = attach(&runtime, &agent, "expired-restart-endpoint");
    let window = crate::client_window::ClientWindow::for_test("expired-restart-window");
    let first_binding = "wc_host_binding_ZmZmZmZmZmZmZmZmZmZmZg".to_string();
    let bound = runtime.agent_continuation_bind_for_window(
        None,
        Some(&window),
        agent.clone(),
        endpoint.clone(),
        generation,
        first_binding.clone(),
    );
    assert!(bound.success, "{:?}", bound.output);
    let unbound = runtime.agent_continuation_unbind_for_window(
        None,
        Some(&window),
        agent.clone(),
        endpoint.clone(),
        generation,
        first_binding,
    );
    assert!(unbound.success, "{:?}", unbound.output);
    db.conn_for_tests()
        .execute(
            "UPDATE wc_agent_endpoints SET lease_expires_at_unix_ms = 0 WHERE endpoint_id = ?1",
            [&endpoint],
        )
        .unwrap();
    drop(runtime);
    drop(db);

    // Restart before replacement: durable Window continuity remains sufficient for
    // the dedicated recovery operation, but it grants no ordinary Host binding.
    let reopened = Arc::new(Database::open(&path).unwrap());
    {
        let ownership = crate::ServerInstanceGuard::acquire(&reopened).unwrap();
        reopened
            .recover_agent_wakes_for_server_takeover(
                &ownership,
                chrono::Utc::now().timestamp_millis(),
            )
            .unwrap();
    }
    let runtime = runtime_with_db(reopened.clone());
    let recovery_binding = "wc_host_binding_d3d3d3d3d3d3d3d3d3d3dw".to_string();
    let recovered = runtime.agent_continuation_recover_endpoint_for_window(
        None,
        Some(&window),
        agent.clone(),
        endpoint.clone(),
        generation,
        recovery_binding,
    );
    assert!(recovered.success, "{:?}", recovered.output);
    let replacement_endpoint = recovered.output["endpoint_recovery"]["replacement"]["endpoint_id"]
        .as_str()
        .unwrap()
        .to_string();
    let replacement_generation = recovered.output["endpoint_recovery"]["replacement"]
        ["controller_generation"]
        .as_i64()
        .unwrap();
    assert_eq!(replacement_generation, generation + 1);
    assert_eq!(recovered.output["state_changed"], true);
    drop(runtime);
    drop(reopened);

    // Restart after replacement: replay of the old exact selector returns the
    // same E2/g2, never E3/g3, and the same Window may then bind E2 normally.
    let reopened = Arc::new(Database::open(&path).unwrap());
    {
        let ownership = crate::ServerInstanceGuard::acquire(&reopened).unwrap();
        reopened
            .recover_agent_wakes_for_server_takeover(
                &ownership,
                chrono::Utc::now().timestamp_millis(),
            )
            .unwrap();
    }
    let runtime = runtime_with_db(reopened.clone());
    let replay = runtime.agent_continuation_recover_endpoint_for_window(
        None,
        Some(&window),
        agent.clone(),
        endpoint,
        generation,
        "wc_host_binding_iIiIiIiIiIiIiIiIiIiIiA".to_string(),
    );
    assert!(replay.success, "{:?}", replay.output);
    assert_eq!(replay.output["replayed"], true);
    assert_eq!(replay.output["state_changed"], false);
    assert_eq!(
        replay.output["endpoint_recovery"]["replacement"]["endpoint_id"],
        replacement_endpoint
    );
    assert_eq!(
        replay.output["endpoint_recovery"]["replacement"]["controller_generation"],
        replacement_generation
    );
    let stale_push = runtime.register_agent_continuation_adapter(
        None,
        agent.clone(),
        replacement_endpoint.clone(),
        replacement_generation,
        Arc::new(FakeHostAdapter::delivered()),
    );
    assert!(
        !stale_push.success,
        "replaying a pre-restart replacement must not establish fresh push-attachment authority"
    );
    assert_eq!(
        stale_push.output["error_kind"],
        "endpoint_not_attached_in_process"
    );
    let binding = "wc_host_binding_mZmZmZmZmZmZmZmZmZmZmQ".to_string();
    let rebound = runtime.agent_continuation_bind_for_window(
        None,
        Some(&window),
        agent.clone(),
        replacement_endpoint.clone(),
        replacement_generation,
        binding.clone(),
    );
    assert!(rebound.success, "{:?}", rebound.output);
    let live = runtime.agent_continuation_recover_endpoint_for_window(
        None,
        Some(&window),
        agent.clone(),
        replacement_endpoint,
        replacement_generation,
        binding,
    );
    assert!(live.success, "{:?}", live.output);
    assert_eq!(live.output["endpoint_recovery"]["kind"], "controller_live");
    assert_eq!(live.output["state_changed"], false);
    let current_generation: i64 = reopened
        .conn_for_tests()
        .query_row(
            "SELECT current_controller_generation FROM wc_agent_identities WHERE agent_id = ?1",
            [&agent],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(current_generation, replacement_generation);
}

#[test]
fn push_replacement_clears_mcp_app_restart_recovery_provenance() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("restart-push-replacement.db");
    let db = Arc::new(Database::open(&path).unwrap());
    let runtime = runtime_with_db(db.clone());
    let agent = create_agent(
        &runtime,
        "restart-push-agent",
        "Restart Push Agent",
        "restart push description",
        "restart-push-label",
        "restart-push-agent-create",
    );
    let (endpoint, generation) = attach(&runtime, &agent, "restart-push-endpoint");
    let view = bind_mcp_app(&runtime, &agent, &endpoint, generation);
    assert!(endpoint_recovery_fingerprint(&db, &endpoint).is_some());

    let push = runtime.register_agent_continuation_adapter(
        None,
        agent.clone(),
        endpoint.clone(),
        generation,
        Arc::new(FakeHostAdapter::delivered()),
    );
    assert!(push.success, "{:?}", push.output);
    assert!(endpoint_recovery_fingerprint(&db, &endpoint).is_none());

    drop(runtime);
    drop(db);
    let reopened = Arc::new(Database::open(&path).unwrap());
    let ownership = crate::ServerInstanceGuard::acquire(&reopened).unwrap();
    reopened
        .recover_agent_wakes_for_server_takeover(&ownership, chrono::Utc::now().timestamp_millis())
        .unwrap();
    let runtime = runtime_with_db(reopened);
    let stale_view =
        runtime.agent_continuation_state(None, agent.clone(), endpoint.clone(), generation, view);
    assert!(!stale_view.success);
    assert_eq!(stale_view.output["error_kind"], "host_binding_stale");
    let stale_push = runtime.register_agent_continuation_adapter(
        None,
        agent,
        endpoint,
        generation,
        Arc::new(FakeHostAdapter::delivered()),
    );
    assert!(!stale_push.success);
    assert_eq!(
        stale_push.output["error_kind"], "endpoint_not_attached_in_process",
        "push adapters never gain the MCP App restart recovery path"
    );
}

#[test]
fn mcp_app_restart_recovery_never_bypasses_endpoint_lifecycle() {
    let detached = mcp_continuation_fixture("mcp-recovery-detached");
    let detached_binding = bind_mcp_app(
        &detached.runtime,
        &detached.receiver,
        &detached.receiver_endpoint,
        detached.receiver_generation,
    );
    let detached_result = detached.runtime.detach_agent_endpoint(
        None,
        webcodex_tool_contracts::DetachAgentEndpointInput {
            endpoint_id: detached.receiver_endpoint.clone(),
        },
    );
    assert!(detached_result.success, "{:?}", detached_result.output);
    assert!(endpoint_recovery_fingerprint(&detached.db, &detached.receiver_endpoint).is_none());
    let detached_state = detached.runtime.agent_continuation_state(
        None,
        detached.receiver.clone(),
        detached.receiver_endpoint.clone(),
        detached.receiver_generation,
        detached_binding,
    );
    assert!(!detached_state.success);
    assert_eq!(detached_state.output["error_kind"], "endpoint_detached");

    let expired = mcp_continuation_fixture("mcp-recovery-expired");
    let expired_binding = bind_mcp_app(
        &expired.runtime,
        &expired.receiver,
        &expired.receiver_endpoint,
        expired.receiver_generation,
    );
    let (_replacement, replacement_generation) = attach(
        &expired.runtime,
        &expired.receiver,
        "mcp-recovery-expired-replacement",
    );
    assert_eq!(replacement_generation, expired.receiver_generation + 1);
    assert!(endpoint_recovery_fingerprint(&expired.db, &expired.receiver_endpoint).is_none());
    let expired_state = expired.runtime.agent_continuation_state(
        None,
        expired.receiver.clone(),
        expired.receiver_endpoint.clone(),
        expired.receiver_generation,
        expired_binding,
    );
    assert!(!expired_state.success);
    assert_eq!(expired_state.output["error_kind"], "endpoint_expired");
}

#[test]
fn mcp_app_restart_recovery_preserves_prepared_delivery_unknown_without_redispatch() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("restart-prepared.db");
    let db = Arc::new(Database::open(&path).unwrap());
    let runtime = runtime_with_db(db.clone());
    let sender = create_agent(
        &runtime,
        "prepared-sender",
        "Prepared Sender",
        "prepared sender description",
        "prepared-sender-label",
        "prepared-sender-create",
    );
    let receiver = create_agent(
        &runtime,
        "prepared-receiver",
        "Prepared Receiver",
        "prepared receiver description",
        "prepared-receiver-label",
        "prepared-receiver-create",
    );
    let (sender_endpoint, sender_generation) =
        attach(&runtime, &sender, "prepared-sender-endpoint");
    let (receiver_endpoint, receiver_generation) =
        attach(&runtime, &receiver, "prepared-receiver-endpoint");
    let conversation = create_conversation(&runtime, &sender, &receiver, "prepared-conversation");
    let binding = bind_mcp_app(&runtime, &receiver, &receiver_endpoint, receiver_generation);
    post_as_agent(
        &runtime,
        &conversation,
        "prepared work",
        &sender,
        &sender_endpoint,
        sender_generation,
        &receiver,
        Some("prepared-message"),
        None,
        None,
    );
    let wake_id = wake_id_for(&db, &receiver);
    let acquired = acquire_mcp_app(
        &runtime,
        &receiver,
        &receiver_endpoint,
        receiver_generation,
        &binding,
    );
    let attempt_id = acquired["wake"]["attempt_id"].as_str().unwrap().to_string();
    let _ = prepare_mcp_app(
        &runtime,
        &receiver,
        &receiver_endpoint,
        receiver_generation,
        &binding,
        &wake_id,
        &attempt_id,
    );
    assert_eq!(
        db.agent_wake(&wake_id).unwrap().unwrap().state,
        AgentWakeState::Prepared
    );

    drop(runtime);
    drop(db);
    let reopened = Arc::new(Database::open(&path).unwrap());
    let ownership = crate::ServerInstanceGuard::acquire(&reopened).unwrap();
    reopened
        .recover_agent_wakes_for_server_takeover(&ownership, chrono::Utc::now().timestamp_millis())
        .unwrap();
    assert_eq!(
        reopened.agent_wake(&wake_id).unwrap().unwrap().state,
        AgentWakeState::DeliveryUnknown
    );
    let runtime = runtime_with_db(reopened.clone());
    let state = runtime.agent_continuation_state(
        None,
        receiver.clone(),
        receiver_endpoint.clone(),
        receiver_generation,
        binding.clone(),
    );
    assert!(state.success, "{:?}", state.output);
    assert_eq!(
        state.output["agent_continuation"]["recovery"]["kind"],
        "host_binding_missing_in_process"
    );
    assert_eq!(
        state.output["agent_continuation"]["wake"]["state"],
        "delivery_unknown"
    );
    let rebound = runtime.agent_continuation_bind(
        None,
        receiver.clone(),
        receiver_endpoint.clone(),
        receiver_generation,
        binding.clone(),
    );
    assert!(rebound.success, "{:?}", rebound.output);
    let acquire_after_restart = runtime.agent_continuation_wake_acquire(
        None,
        receiver,
        receiver_endpoint,
        receiver_generation,
        binding,
    );
    assert!(
        acquire_after_restart.success,
        "{:?}",
        acquire_after_restart.output
    );
    assert!(
        acquire_after_restart.output["wake"].is_null(),
        "delivery_unknown must not create a second Attempt or blindly resend after restart recovery"
    );
    assert_eq!(reopened.agent_wake_attempts(&wake_id).unwrap().len(), 1);
}

#[test]
fn wake_derived_reply_identity_closes_response_loss_without_merging_consumption() {
    let temp = tempfile::tempdir().unwrap();
    let db = Arc::new(Database::open(&temp.path().join("reply-replay.db")).unwrap());
    let runtime = runtime_with_db(db.clone());
    let agent_a = create_agent(
        &runtime,
        "requester",
        "Requester",
        "requester description",
        "requester-label",
        "reply-agent-a",
    );
    let agent_b = create_agent(
        &runtime,
        "responder",
        "Responder",
        "responder description",
        "responder-label",
        "reply-agent-b",
    );
    let (endpoint_a, generation_a) = attach(&runtime, &agent_a, "reply-endpoint-a");
    let (endpoint_b, generation_b) = attach(&runtime, &agent_b, "reply-endpoint-b");
    let conversation_id = create_conversation(&runtime, &agent_a, &agent_b, "reply-conversation");
    post_as_agent(
        &runtime,
        &conversation_id,
        "please review",
        &agent_a,
        &endpoint_a,
        generation_a,
        &agent_b,
        Some("reply-request"),
        None,
        None,
    );
    let wake_id = wake_id_for(&db, &agent_b);

    let pending_bootstrap = runtime.bootstrap_agent_conversation(
        None,
        agent_b.clone(),
        endpoint_b.clone(),
        generation_b,
        Some(conversation_id.clone()),
        Some(wake_id.clone()),
        None,
    );
    assert!(pending_bootstrap.success, "{:?}", pending_bootstrap.output);
    assert!(pending_bootstrap.output["reply_replay"].is_null());
    let pending_reply = runtime.post_conversation_message(
        None,
        webcodex_tool_contracts::PostConversationMessageInput {
            conversation_id: conversation_id.clone(),
            body: "must activate before using Wake reply identity".to_string(),
            author_agent_id: Some(agent_b.clone()),
            endpoint_id: Some(endpoint_b.clone()),
            expected_controller_generation: Some(generation_b),
            recipient_agent_ids: Some(vec![agent_a.clone()]),
            reply_to: None,
            idempotency_key: None,
            wake_reply_id: Some(wake_id.clone()),
            reply_operation_index: Some(0),
        },
    );
    assert!(!pending_reply.success);
    assert_eq!(pending_reply.output["error_kind"], "wake_not_dispatched");

    let activation = runtime.bootstrap_agent_conversation(
        None,
        agent_b.clone(),
        endpoint_b.clone(),
        generation_b,
        Some(conversation_id.clone()),
        Some(wake_id.clone()),
        Some("reply-activation".to_string()),
    );
    assert!(activation.success, "{:?}", activation.output);
    assert_eq!(activation.output["wake"]["state"], "delivered");
    assert!(activation.output["reply_replay"].is_object());

    let first = post_as_agent(
        &runtime,
        &conversation_id,
        "review completed",
        &agent_b,
        &endpoint_b,
        generation_b,
        &agent_a,
        None,
        Some(&wake_id),
        Some(0),
    );
    assert_eq!(first["replayed"], false);
    post_as_agent(
        &runtime,
        &conversation_id,
        "a second intentional message",
        &agent_b,
        &endpoint_b,
        generation_b,
        &agent_a,
        None,
        Some(&wake_id),
        Some(1),
    );
    let (replacement_endpoint_b, replacement_generation_b) =
        attach(&runtime, &agent_b, "reply-endpoint-b2");
    let retry = post_as_agent(
        &runtime,
        &conversation_id,
        "review completed",
        &agent_b,
        &replacement_endpoint_b,
        replacement_generation_b,
        &agent_a,
        None,
        Some(&wake_id),
        Some(0),
    );
    assert_eq!(retry["replayed"], true);
    assert_eq!(
        retry["message"]["message_id"],
        first["message"]["message_id"]
    );
    assert_eq!(count(&db, "wc_conversation_messages"), 3);

    let changed = runtime.post_conversation_message(
        None,
        webcodex_tool_contracts::PostConversationMessageInput {
            conversation_id: conversation_id.clone(),
            body: "changed replay must conflict".to_string(),
            author_agent_id: Some(agent_b.clone()),
            endpoint_id: Some(replacement_endpoint_b.clone()),
            expected_controller_generation: Some(replacement_generation_b),
            recipient_agent_ids: Some(vec![agent_a.clone()]),
            reply_to: None,
            idempotency_key: None,
            wake_reply_id: Some(wake_id.clone()),
            reply_operation_index: Some(0),
        },
    );
    assert!(!changed.success);
    assert_eq!(
        changed.output["error_kind"],
        "communication_idempotency_conflict"
    );
    assert_eq!(count(&db, "wc_conversation_messages"), 3);

    let delivery_id: String = db
        .conn_for_tests()
        .query_row(
            "SELECT delivery_id FROM wc_agent_deliveries
             WHERE recipient_agent_id = ?1 AND state = 'queued'
             ORDER BY delivery_order LIMIT 1",
            [&agent_b],
            |row| row.get(0),
        )
        .unwrap();
    let consumed = runtime.consume_agent_deliveries(
        None,
        webcodex_tool_contracts::ConsumeAgentDeliveriesInput {
            agent_id: agent_b.clone(),
            endpoint_id: replacement_endpoint_b,
            expected_controller_generation: replacement_generation_b,
            delivery_ids: vec![delivery_id],
        },
    );
    assert!(consumed.success);
    assert_eq!(
        db.agent_wake(&wake_id).unwrap().unwrap().state,
        AgentWakeState::DeliveryUnknown,
        "Delivery consume remains independent from the logical Wake; replacement conservatively fences the delivered activation"
    );
}

#[test]
fn replacing_push_with_mcp_app_orders_same_generation_host_carriers() {
    let fixture = mcp_continuation_fixture("push-app-transition-fence");
    let adapter = Arc::new(BlockingHostAdapter::default());
    let registration = fixture.runtime.register_agent_continuation_adapter(
        None,
        fixture.receiver.clone(),
        fixture.receiver_endpoint.clone(),
        fixture.receiver_generation,
        adapter.clone(),
    );
    assert!(registration.success, "{:?}", registration.output);

    post_fixture_message(
        &fixture,
        "same-generation carrier replacement work",
        "push-app-transition-message",
    );
    let logical_wake_id = wake_id_for(&fixture.db, &fixture.receiver);
    adapter.wait_until_preflight();

    let runtime = fixture.runtime.clone();
    let receiver = fixture.receiver.clone();
    let endpoint = fixture.receiver_endpoint.clone();
    let generation = fixture.receiver_generation;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = runtime.agent_continuation_bind(
            None,
            receiver,
            endpoint,
            generation,
            "wc_host_binding_u7u7u7u7u7u7u7u7u7u7uw".to_string(),
        );
        tx.send(result).unwrap();
    });

    assert!(
        matches!(
            rx.recv_timeout(Duration::from_millis(100)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ),
        "same-generation MCP App replacement must not return while the old push carrier is inside dispatch"
    );

    adapter.release_preflight();
    let bind = rx
        .recv_timeout(Duration::from_secs(3))
        .expect("MCP App replacement should complete after the old push dispatch leaves its transition fence");
    assert!(bind.success, "{:?}", bind.output);
    assert_eq!(adapter.dispatch_count.load(Ordering::SeqCst), 1);
    assert_eq!(
        fixture
            .db
            .agent_wake(&logical_wake_id)
            .unwrap()
            .unwrap()
            .state,
        AgentWakeState::DeliveryUnknown,
        "replacing a carrier after its dispatch accepted path must preserve conservative post-fence uncertainty"
    );

    let binding_id = "wc_host_binding_u7u7u7u7u7u7u7u7u7u7uw".to_string();
    let acquired = acquire_mcp_app(
        &fixture.runtime,
        &fixture.receiver,
        &fixture.receiver_endpoint,
        fixture.receiver_generation,
        &binding_id,
    );
    assert!(
        acquired["wake"].is_null(),
        "the replacement App must not acquire a second Attempt for the unresolved post-fence Wake"
    );
}

#[test]
fn mcp_app_view_replacement_fences_pre_and_post_dispatch_without_second_lifecycle() {
    let fixture = mcp_continuation_fixture("mcp-view-fence");
    let first_binding = bind_mcp_app(
        &fixture.runtime,
        &fixture.receiver,
        &fixture.receiver_endpoint,
        fixture.receiver_generation,
    );
    let private_body = "PRIVATE MCP App business message body";
    post_fixture_message(&fixture, private_body, "mcp-view-fence-message");
    let logical_wake_id = wake_id_for(&fixture.db, &fixture.receiver);

    let first = acquire_mcp_app(
        &fixture.runtime,
        &fixture.receiver,
        &fixture.receiver_endpoint,
        fixture.receiver_generation,
        &first_binding,
    );
    assert_eq!(first["wake"]["wake_id"], logical_wake_id);
    assert_eq!(first["wake"]["state"], "claimed");
    let first_attempt = first["wake"]["attempt_id"].as_str().unwrap().to_string();

    let second_binding = bind_mcp_app(
        &fixture.runtime,
        &fixture.receiver,
        &fixture.receiver_endpoint,
        fixture.receiver_generation,
    );
    assert_ne!(first_binding, second_binding);
    assert_eq!(
        fixture
            .db
            .agent_wake(&logical_wake_id)
            .unwrap()
            .unwrap()
            .state,
        AgentWakeState::Pending,
        "replacing a pre-fence View must revoke its Attempt and safely recover the Wake"
    );
    let stale_state = fixture.runtime.agent_continuation_state(
        None,
        fixture.receiver.clone(),
        fixture.receiver_endpoint.clone(),
        fixture.receiver_generation,
        first_binding.clone(),
    );
    assert!(!stale_state.success);
    assert_eq!(stale_state.output["error_kind"], "host_binding_stale");
    let stale_acquire = fixture.runtime.agent_continuation_wake_acquire(
        None,
        fixture.receiver.clone(),
        fixture.receiver_endpoint.clone(),
        fixture.receiver_generation,
        first_binding.clone(),
    );
    let stale_prepare = fixture.runtime.agent_continuation_wake_prepare(
        None,
        fixture.receiver.clone(),
        fixture.receiver_endpoint.clone(),
        fixture.receiver_generation,
        first_binding.clone(),
        logical_wake_id.clone(),
        first_attempt.clone(),
    );
    let stale_unbind = fixture.runtime.agent_continuation_unbind(
        None,
        fixture.receiver.clone(),
        fixture.receiver_endpoint.clone(),
        fixture.receiver_generation,
        first_binding,
    );
    for stale in [stale_acquire, stale_prepare, stale_unbind] {
        assert!(!stale.success);
        assert_eq!(stale.output["error_kind"], "host_binding_stale");
    }
    let current = fixture.runtime.agent_continuation_state(
        None,
        fixture.receiver.clone(),
        fixture.receiver_endpoint.clone(),
        fixture.receiver_generation,
        second_binding.clone(),
    );
    assert!(
        current.success,
        "old View unbind must not withdraw new View"
    );

    let second = acquire_mcp_app(
        &fixture.runtime,
        &fixture.receiver,
        &fixture.receiver_endpoint,
        fixture.receiver_generation,
        &second_binding,
    );
    assert_eq!(second["wake"]["wake_id"], logical_wake_id);
    let second_attempt = second["wake"]["attempt_id"].as_str().unwrap().to_string();
    assert_ne!(first_attempt, second_attempt);
    let (_prepared, automatic_message) = prepare_mcp_app(
        &fixture.runtime,
        &fixture.receiver,
        &fixture.receiver_endpoint,
        fixture.receiver_generation,
        &second_binding,
        &logical_wake_id,
        &second_attempt,
    );
    assert_eq!(
        resume_field(&automatic_message, "agent_id"),
        fixture.receiver
    );
    assert_eq!(
        resume_field(&automatic_message, "endpoint_id"),
        fixture.receiver_endpoint
    );
    assert_eq!(
        resume_field(&automatic_message, "controller_generation"),
        fixture.receiver_generation.to_string()
    );
    assert_eq!(resume_field(&automatic_message, "wake_id"), logical_wake_id);
    assert!(resume_field(&automatic_message, "consume_token").starts_with("wc_wake_consume_"));
    for private in [
        private_body,
        "PRIVATE receiver description",
        "PRIVATE-receiver-label",
        "claim_fence=",
        "wc_commprincipal_",
    ] {
        assert!(
            !automatic_message.contains(private),
            "automatic continuation message leaked {private}"
        );
    }

    let third_binding = bind_mcp_app(
        &fixture.runtime,
        &fixture.receiver,
        &fixture.receiver_endpoint,
        fixture.receiver_generation,
    );
    assert_ne!(second_binding, third_binding);
    assert_eq!(
        fixture
            .db
            .agent_wake(&logical_wake_id)
            .unwrap()
            .unwrap()
            .state,
        AgentWakeState::DeliveryUnknown,
        "replacing a post-fence View must preserve conservative dispatch uncertainty"
    );
    let stale_finish = fixture.runtime.agent_continuation_wake_finish(
        None,
        fixture.receiver.clone(),
        fixture.receiver_endpoint.clone(),
        fixture.receiver_generation,
        second_binding,
        logical_wake_id.clone(),
        second_attempt,
        "dispatch_accepted".to_string(),
    );
    assert!(!stale_finish.success);
    assert_eq!(stale_finish.output["error_kind"], "host_binding_stale");
    let blocked = acquire_mcp_app(
        &fixture.runtime,
        &fixture.receiver,
        &fixture.receiver_endpoint,
        fixture.receiver_generation,
        &third_binding,
    );
    assert!(
        blocked["wake"].is_null(),
        "an unresolved post-fence Wake must not manufacture a second model-turn Attempt"
    );
}

#[test]
fn mcp_app_dispatch_grace_then_consume_promotes_and_polling_never_slides() {
    let fixture = mcp_continuation_fixture("mcp-a4b-lease-independence");
    let created = fixture.runtime.create_agent_task(
        None,
        "A4b lease independence".to_string(),
        "Prove Host carrier liveness never becomes TaskAttempt renewal authority.".to_string(),
        Some(fixture.receiver.clone()),
        None,
        None,
        None,
        "mcp-a4b-lease-task".to_string(),
    );
    assert!(created.success, "{:?}", created.output);
    let task_id = created.output["task"]["summary"]["task_id"]
        .as_str()
        .unwrap()
        .to_string();
    let started = fixture.runtime.start_agent_task_attempt(
        None,
        task_id.clone(),
        fixture.receiver.clone(),
        "mcp-a4b-lease-attempt".to_string(),
    );
    assert!(started.success, "{:?}", started.output);
    let task_attempt_id = started.output["attempt"]["attempt_id"]
        .as_str()
        .unwrap()
        .to_string();
    let attempt_fence = started.output["attempt_fence"]
        .as_str()
        .unwrap()
        .to_string();
    let attempt_controller_generation = started.output["attempt"]["attempt_controller_generation"]
        .as_i64()
        .unwrap();
    let execution = fixture.runtime.start_agent_task_endpoint_continuation(
        None,
        task_id,
        task_attempt_id.clone(),
        fixture.receiver.clone(),
        attempt_fence,
        attempt_controller_generation,
    );
    assert!(execution.success, "{:?}", execution.output);
    let wake_id = execution.output["execution"]["wake_id"]
        .as_str()
        .unwrap()
        .to_string();

    let binding = bind_mcp_app(
        &fixture.runtime,
        &fixture.receiver,
        &fixture.receiver_endpoint,
        fixture.receiver_generation,
    );
    let acquired = acquire_mcp_app(
        &fixture.runtime,
        &fixture.receiver,
        &fixture.receiver_endpoint,
        fixture.receiver_generation,
        &binding,
    );
    assert_eq!(acquired["wake"]["wake_id"], wake_id);
    let wake_attempt_id = acquired["wake"]["attempt_id"].as_str().unwrap().to_string();
    let claimed_lease = task_attempt_lease_expires_at(&fixture.db, &task_attempt_id);
    let (_, automatic_message) = prepare_mcp_app(
        &fixture.runtime,
        &fixture.receiver,
        &fixture.receiver_endpoint,
        fixture.receiver_generation,
        &binding,
        &wake_id,
        &wake_attempt_id,
    );
    let pre_takeover_lease = task_attempt_lease_expires_at(&fixture.db, &task_attempt_id);

    let host_ack = fixture.runtime.agent_continuation_wake_finish(
        None,
        fixture.receiver.clone(),
        fixture.receiver_endpoint.clone(),
        fixture.receiver_generation,
        binding.clone(),
        wake_id.clone(),
        wake_attempt_id.clone(),
        "dispatch_accepted".to_string(),
    );
    assert!(host_ack.success, "{:?}", host_ack.output);
    let dispatch_grace_lease = task_attempt_lease_expires_at(&fixture.db, &task_attempt_id);
    assert!(pre_takeover_lease > claimed_lease, "Prepared establishes scheduling grace before the Host call");
    assert_eq!(dispatch_grace_lease, pre_takeover_lease, "Host acceptance must not slide the Prepared grace");
    let host_ack_replay = fixture.runtime.agent_continuation_wake_finish(
        None,
        fixture.receiver.clone(),
        fixture.receiver_endpoint.clone(),
        fixture.receiver_generation,
        binding.clone(),
        wake_id.clone(),
        wake_attempt_id,
        "dispatch_accepted".to_string(),
    );
    assert!(host_ack_replay.success, "{:?}", host_ack_replay.output);
    let pre_consume_poll = fixture.runtime.agent_continuation_state(
        None,
        fixture.receiver.clone(),
        fixture.receiver_endpoint.clone(),
        fixture.receiver_generation,
        binding.clone(),
    );
    assert!(pre_consume_poll.success, "{:?}", pre_consume_poll.output);
    assert_eq!(
        task_attempt_lease_expires_at(&fixture.db, &task_attempt_id),
        dispatch_grace_lease,
        "dispatch replay and MCP App state/Endpoint heartbeat must not slide scheduling grace"
    );

    let consumed = fixture.runtime.consume_agent_wake(
        None,
        fixture.receiver.clone(),
        fixture.receiver_endpoint.clone(),
        fixture.receiver_generation,
        wake_id,
        resume_field(&automatic_message, "consume_token"),
    );
    assert!(consumed.success, "{:?}", consumed.output);
    let active_turn_lease = task_attempt_lease_expires_at(&fixture.db, &task_attempt_id);
    assert!(
        active_turn_lease > dispatch_grace_lease,
        "first exact Task-origin Wake consume must promote scheduling grace to the bounded active-turn reservation"
    );

    for poll in 0..4 {
        let state = fixture.runtime.agent_continuation_state(
            None,
            fixture.receiver.clone(),
            fixture.receiver_endpoint.clone(),
            fixture.receiver_generation,
            binding.clone(),
        );
        assert!(state.success, "poll {poll}: {:?}", state.output);
        assert_eq!(
            state.output["agent_continuation"]["dispatch_observation"],
            "continuation_consumed"
        );
        assert_eq!(
            task_attempt_lease_expires_at(&fixture.db, &task_attempt_id),
            active_turn_lease,
            "MCP App state/Endpoint heartbeat must never slide the TaskAttempt active-turn lease"
        );
    }
    // The consumed turn explicitly hands off only after its work is finished.
    let task_id = resume_field(&automatic_message, "task_id");
    let current = fixture.runtime.read_agent_task(None, task_id.clone());
    let current_ref = current.output["task"]["summary"]["attempt_ref"]
        .as_str()
        .unwrap()
        .to_string();
    let handoff = || {
        fixture
            .runtime
            .start_agent_task_endpoint_continuation_with_selector(
                None,
                Some(current_ref.clone()),
                None,
                None,
                None,
                None,
                None,
                true,
            )
    };
    let next = handoff();
    assert!(next.success, "{:?}", next.output);
    assert_eq!(next.output["execution"]["wake_state"], "pending");
    let next_wake = next.output["execution"]["wake_id"]
        .as_str()
        .unwrap()
        .to_string();
    let replay = handoff();
    assert!(replay.success, "{:?}", replay.output);
    assert_eq!(replay.output["replayed"], true);
    assert_eq!(replay.output["execution"]["wake_id"], next_wake);
    // Voluntary handoff now has a bounded pre-dispatch grace. Exercise the
    // authoritative state transition without sleeping or weakening production.
    let deferred = acquire_mcp_app(
        &fixture.runtime,
        &fixture.receiver,
        &fixture.receiver_endpoint,
        fixture.receiver_generation,
        &binding,
    );
    assert!(deferred["wake"].is_null(), "predecessor grace must defer dispatch");
    assert_eq!(fixture.db.conn_for_tests().execute(
        "UPDATE wc_agent_task_attempts SET terminal_at_unix_ms = terminal_at_unix_ms - 31000
         WHERE attempt_id = ?1 AND terminal_reason = 'voluntary_handoff'",
        rusqlite::params![task_attempt_id],
    ).unwrap(), 1);
    let acquired = acquire_mcp_app(
        &fixture.runtime,
        &fixture.receiver,
        &fixture.receiver_endpoint,
        fixture.receiver_generation,
        &binding,
    );
    assert_eq!(acquired["wake"]["wake_id"], next_wake);
    let wake_attempt_id = acquired["wake"]["attempt_id"].as_str().unwrap();
    let (_, successor_message) = prepare_mcp_app(
        &fixture.runtime,
        &fixture.receiver,
        &fixture.receiver_endpoint,
        fixture.receiver_generation,
        &binding,
        &next_wake,
        wake_attempt_id,
    );
    assert!(successor_message.contains("handoff=true"));
    assert!(successor_message.chars().count() <= 1536);
    let consumed = fixture.runtime.consume_agent_wake(
        None,
        fixture.receiver.clone(),
        fixture.receiver_endpoint.clone(),
        fixture.receiver_generation,
        next_wake,
        resume_field(&successor_message, "consume_token"),
    );
    assert!(consumed.success, "{:?}", consumed.output);
    let current = fixture.runtime.read_agent_task(None, task_id);
    assert_eq!(
        current.output["task"]["summary"]["latest_attempt"]["attempt_number"],
        2
    );
    assert_eq!(current.output["task"]["summary"]["state"], "active");
}

#[test]
fn mcp_app_delivery_unknown_gets_same_one_shot_dispatch_grace() {
    let fixture = mcp_continuation_fixture("mcp-a4b-unknown-grace");
    let created = fixture.runtime.create_agent_task(
        None,
        "A4b unknown grace".to_string(),
        "Prove delivery uncertainty reserves Host scheduling without proving takeover.".to_string(),
        Some(fixture.receiver.clone()),
        None,
        None,
        None,
        "mcp-a4b-unknown-task".to_string(),
    );
    assert!(created.success, "{:?}", created.output);
    let task_id = created.output["task"]["summary"]["task_id"]
        .as_str()
        .unwrap()
        .to_string();
    let started = fixture.runtime.start_agent_task_attempt(
        None,
        task_id.clone(),
        fixture.receiver.clone(),
        "mcp-a4b-unknown-attempt".to_string(),
    );
    assert!(started.success, "{:?}", started.output);
    let task_attempt_id = started.output["attempt"]["attempt_id"]
        .as_str()
        .unwrap()
        .to_string();
    let attempt_fence = started.output["attempt_fence"]
        .as_str()
        .unwrap()
        .to_string();
    let attempt_controller_generation = started.output["attempt"]["attempt_controller_generation"]
        .as_i64()
        .unwrap();
    let execution = fixture.runtime.start_agent_task_endpoint_continuation(
        None,
        task_id,
        task_attempt_id.clone(),
        fixture.receiver.clone(),
        attempt_fence,
        attempt_controller_generation,
    );
    assert!(execution.success, "{:?}", execution.output);
    let wake_id = execution.output["execution"]["wake_id"]
        .as_str()
        .unwrap()
        .to_string();
    let binding = bind_mcp_app(
        &fixture.runtime,
        &fixture.receiver,
        &fixture.receiver_endpoint,
        fixture.receiver_generation,
    );
    let acquired = acquire_mcp_app(
        &fixture.runtime,
        &fixture.receiver,
        &fixture.receiver_endpoint,
        fixture.receiver_generation,
        &binding,
    );
    let wake_attempt_id = acquired["wake"]["attempt_id"].as_str().unwrap().to_string();
    let claimed_lease = task_attempt_lease_expires_at(&fixture.db, &task_attempt_id);
    let (_, automatic_message) = prepare_mcp_app(
        &fixture.runtime,
        &fixture.receiver,
        &fixture.receiver_endpoint,
        fixture.receiver_generation,
        &binding,
        &wake_id,
        &wake_attempt_id,
    );
    let pre_dispatch_lease = task_attempt_lease_expires_at(&fixture.db, &task_attempt_id);
    let unknown = fixture.runtime.agent_continuation_wake_finish(
        None,
        fixture.receiver.clone(),
        fixture.receiver_endpoint.clone(),
        fixture.receiver_generation,
        binding.clone(),
        wake_id.clone(),
        wake_attempt_id.clone(),
        "delivery_unknown".to_string(),
    );
    assert!(unknown.success, "{:?}", unknown.output);
    let dispatch_grace = task_attempt_lease_expires_at(&fixture.db, &task_attempt_id);
    assert!(pre_dispatch_lease > claimed_lease);
    assert_eq!(dispatch_grace, pre_dispatch_lease);
    let replay = fixture.runtime.agent_continuation_wake_finish(
        None,
        fixture.receiver.clone(),
        fixture.receiver_endpoint.clone(),
        fixture.receiver_generation,
        binding,
        wake_id.clone(),
        wake_attempt_id,
        "delivery_unknown".to_string(),
    );
    assert!(replay.success, "{:?}", replay.output);
    assert_eq!(
        task_attempt_lease_expires_at(&fixture.db, &task_attempt_id),
        dispatch_grace,
        "delivery_unknown replay must not slide scheduling grace"
    );
    let consumed = fixture.runtime.consume_agent_wake(
        None,
        fixture.receiver.clone(),
        fixture.receiver_endpoint.clone(),
        fixture.receiver_generation,
        wake_id,
        resume_field(&automatic_message, "consume_token"),
    );
    assert!(consumed.success, "{:?}", consumed.output);
    assert!(task_attempt_lease_expires_at(&fixture.db, &task_attempt_id) > dispatch_grace);
}

#[test]
fn mcp_app_consume_ack_race_and_teardown_preserve_exact_wake_semantics() {
    let fixture = mcp_continuation_fixture("mcp-consume-race");
    let binding = bind_mcp_app(
        &fixture.runtime,
        &fixture.receiver,
        &fixture.receiver_endpoint,
        fixture.receiver_generation,
    );
    post_fixture_message(
        &fixture,
        "work for exact continuation",
        "mcp-consume-race-message",
    );
    let wake_id = wake_id_for(&fixture.db, &fixture.receiver);
    let acquired = acquire_mcp_app(
        &fixture.runtime,
        &fixture.receiver,
        &fixture.receiver_endpoint,
        fixture.receiver_generation,
        &binding,
    );
    let attempt_id = acquired["wake"]["attempt_id"].as_str().unwrap().to_string();
    let (_prepared, automatic_message) = prepare_mcp_app(
        &fixture.runtime,
        &fixture.receiver,
        &fixture.receiver_endpoint,
        fixture.receiver_generation,
        &binding,
        &wake_id,
        &attempt_id,
    );
    let consume_token = resume_field(&automatic_message, "consume_token");

    let wrong_token = fixture.runtime.consume_agent_wake(
        None,
        fixture.receiver.clone(),
        fixture.receiver_endpoint.clone(),
        fixture.receiver_generation,
        wake_id.clone(),
        "wc_wake_consume_AAAAAAAAAAAAAAAAAAAAAA".to_string(),
    );
    assert!(!wrong_token.success);
    let wrong_generation = fixture.runtime.consume_agent_wake(
        None,
        fixture.receiver.clone(),
        fixture.receiver_endpoint.clone(),
        fixture.receiver_generation + 1,
        wake_id.clone(),
        consume_token.clone(),
    );
    assert!(!wrong_generation.success);
    let wrong_endpoint = fixture.runtime.consume_agent_wake(
        None,
        fixture.receiver.clone(),
        fixture.sender_endpoint.clone(),
        fixture.sender_generation,
        wake_id.clone(),
        consume_token.clone(),
    );
    assert!(!wrong_endpoint.success);

    let consumed = fixture.runtime.consume_agent_wake(
        None,
        fixture.receiver.clone(),
        fixture.receiver_endpoint.clone(),
        fixture.receiver_generation,
        wake_id.clone(),
        consume_token.clone(),
    );
    assert!(consumed.success, "{:?}", consumed.output);
    assert_eq!(
        fixture.db.agent_wake(&wake_id).unwrap().unwrap().state,
        AgentWakeState::Consumed
    );

    let late_ack = fixture.runtime.agent_continuation_wake_finish(
        None,
        fixture.receiver.clone(),
        fixture.receiver_endpoint.clone(),
        fixture.receiver_generation,
        binding.clone(),
        wake_id.clone(),
        attempt_id.clone(),
        "dispatch_accepted".to_string(),
    );
    assert!(late_ack.success, "{:?}", late_ack.output);
    assert_eq!(late_ack.output["continuation_consumed"], true);
    assert_eq!(late_ack.output["wake_state"], "consumed");
    assert_eq!(
        late_ack.output["state_changed"], false,
        "a late Host ACK after exact consume is idempotent telemetry, not a new transition"
    );
    let late_ack_retry = fixture.runtime.agent_continuation_wake_finish(
        None,
        fixture.receiver.clone(),
        fixture.receiver_endpoint.clone(),
        fixture.receiver_generation,
        binding,
        wake_id.clone(),
        attempt_id,
        "dispatch_accepted".to_string(),
    );
    assert!(late_ack_retry.success, "{:?}", late_ack_retry.output);
    assert_eq!(
        late_ack_retry.output["state_changed"], false,
        "repeating the same exact late ACK remains idempotent"
    );
    assert_eq!(
        fixture.db.agent_wake(&wake_id).unwrap().unwrap().state,
        AgentWakeState::Consumed,
        "late/retried Host ACK must never regress a consumed Wake"
    );

    let replay = fixture.runtime.consume_agent_wake(
        None,
        fixture.receiver.clone(),
        fixture.receiver_endpoint.clone(),
        fixture.receiver_generation,
        wake_id,
        consume_token,
    );
    assert!(replay.success, "{:?}", replay.output);
}

#[test]
fn mcp_app_state_exposes_successive_wakes_after_exact_consume() {
    for message_before_consume in [false, true] {
        let fixture = mcp_continuation_fixture("mcp-successive-wakes");
        let binding = bind_mcp_app(
            &fixture.runtime,
            &fixture.receiver,
            &fixture.receiver_endpoint,
            fixture.receiver_generation,
        );
        post_fixture_message(&fixture, "first work", "first-message");
        let first_wake = wake_id_for(&fixture.db, &fixture.receiver);
        let acquired = acquire_mcp_app(
            &fixture.runtime,
            &fixture.receiver,
            &fixture.receiver_endpoint,
            fixture.receiver_generation,
            &binding,
        );
        let attempt = acquired["wake"]["attempt_id"].as_str().unwrap();
        let (_, message) = prepare_mcp_app(
            &fixture.runtime,
            &fixture.receiver,
            &fixture.receiver_endpoint,
            fixture.receiver_generation,
            &binding,
            &first_wake,
            attempt,
        );
        let state = || {
            let result = fixture.runtime.agent_continuation_state(
                None,
                fixture.receiver.clone(),
                fixture.receiver_endpoint.clone(),
                fixture.receiver_generation,
                binding.clone(),
            );
            assert!(result.success, "{:?}", result.output);
            result.output["agent_continuation"].clone()
        };
        if message_before_consume {
            post_fixture_message(&fixture, "second work", "second-message");
            assert_eq!(state()["wake"]["wake_id"], first_wake);
        }
        let consumed = fixture.runtime.consume_agent_wake(
            None,
            fixture.receiver.clone(),
            fixture.receiver_endpoint.clone(),
            fixture.receiver_generation,
            first_wake.clone(),
            resume_field(&message, "consume_token"),
        );
        assert!(consumed.success, "{:?}", consumed.output);
        if !message_before_consume {
            assert_eq!(state()["dispatch_observation"], "continuation_consumed");
            post_fixture_message(&fixture, "second work", "second-message");
        }

        let next_wake = wake_id_for(&fixture.db, &fixture.receiver);
        assert_ne!(first_wake, next_wake);
        let next = state();
        assert_eq!(next["wake"]["wake_id"], next_wake);
        assert_eq!(next["wake"]["state"], "pending");
        assert!(next["dispatch_observation"].is_null());
        let presented = fixture.runtime.present_agent_continuation(
            None,
            fixture.receiver.clone(),
            fixture.receiver_endpoint.clone(),
            fixture.receiver_generation,
        );
        assert!(presented.success);
        assert_eq!(presented.output["agent_continuation"], next);

        // Observation must preserve the old claim for a consume-before-ACK race.
        let ack = fixture.runtime.agent_continuation_wake_finish(
            None,
            fixture.receiver.clone(),
            fixture.receiver_endpoint.clone(),
            fixture.receiver_generation,
            binding.clone(),
            first_wake,
            attempt.to_string(),
            "dispatch_accepted".to_string(),
        );
        assert!(ack.success, "{:?}", ack.output);
        assert_eq!(ack.output["wake_state"], "consumed");
        let acquired = acquire_mcp_app(
            &fixture.runtime,
            &fixture.receiver,
            &fixture.receiver_endpoint,
            fixture.receiver_generation,
            &binding,
        );
        assert_eq!(acquired["wake"]["wake_id"], next_wake);
        assert_eq!(acquired["wake"]["replayed"], false);
        assert_ne!(acquired["wake"]["attempt_id"], attempt);
        let (_, message) = prepare_mcp_app(
            &fixture.runtime,
            &fixture.receiver,
            &fixture.receiver_endpoint,
            fixture.receiver_generation,
            &binding,
            &next_wake,
            acquired["wake"]["attempt_id"].as_str().unwrap(),
        );
        assert_eq!(resume_field(&message, "wake_id"), next_wake);
    }
}

#[test]
fn mcp_app_post_fence_unbind_is_unknown_but_exact_turn_can_still_consume() {
    let fixture = mcp_continuation_fixture("mcp-unbind-race");
    let binding = bind_mcp_app(
        &fixture.runtime,
        &fixture.receiver,
        &fixture.receiver_endpoint,
        fixture.receiver_generation,
    );
    post_fixture_message(&fixture, "teardown race work", "mcp-unbind-race-message");
    let wake_id = wake_id_for(&fixture.db, &fixture.receiver);
    let acquired = acquire_mcp_app(
        &fixture.runtime,
        &fixture.receiver,
        &fixture.receiver_endpoint,
        fixture.receiver_generation,
        &binding,
    );
    let attempt_id = acquired["wake"]["attempt_id"].as_str().unwrap().to_string();
    let (_prepared, automatic_message) = prepare_mcp_app(
        &fixture.runtime,
        &fixture.receiver,
        &fixture.receiver_endpoint,
        fixture.receiver_generation,
        &binding,
        &wake_id,
        &attempt_id,
    );
    let consume_token = resume_field(&automatic_message, "consume_token");
    let unbound = fixture.runtime.agent_continuation_unbind(
        None,
        fixture.receiver.clone(),
        fixture.receiver_endpoint.clone(),
        fixture.receiver_generation,
        binding,
    );
    assert!(unbound.success, "{:?}", unbound.output);
    assert_eq!(unbound.output["wake_capable"], false);
    assert_eq!(
        fixture.db.agent_wake(&wake_id).unwrap().unwrap().state,
        AgentWakeState::DeliveryUnknown
    );

    let consumed = fixture.runtime.consume_agent_wake(
        None,
        fixture.receiver.clone(),
        fixture.receiver_endpoint.clone(),
        fixture.receiver_generation,
        wake_id.clone(),
        consume_token,
    );
    assert!(
        consumed.success,
        "a turn already dispatched through mcp_app must remain exactly consumable after View teardown: {:?}",
        consumed.output
    );
    assert_eq!(
        fixture.db.agent_wake(&wake_id).unwrap().unwrap().state,
        AgentWakeState::Consumed
    );
}

#[test]
fn mcp_app_fifty_message_burst_coalesces_to_one_current_attempt() {
    let fixture = mcp_continuation_fixture("mcp-burst");
    let binding = bind_mcp_app(
        &fixture.runtime,
        &fixture.receiver,
        &fixture.receiver_endpoint,
        fixture.receiver_generation,
    );
    for index in 0..50 {
        post_fixture_message(
            &fixture,
            &format!("durable burst message {index}"),
            &format!("mcp-burst-message-{index}"),
        );
    }
    assert_eq!(count(&fixture.db, "wc_conversation_messages"), 50);
    assert_eq!(count(&fixture.db, "wc_agent_deliveries"), 50);
    assert_eq!(
        count(&fixture.db, "wc_agent_wakes"),
        1,
        "all pending burst deliveries should coalesce into one logical Wake"
    );
    let first = acquire_mcp_app(
        &fixture.runtime,
        &fixture.receiver,
        &fixture.receiver_endpoint,
        fixture.receiver_generation,
        &binding,
    );
    let replay = acquire_mcp_app(
        &fixture.runtime,
        &fixture.receiver,
        &fixture.receiver_endpoint,
        fixture.receiver_generation,
        &binding,
    );
    assert_eq!(first["wake"]["wake_id"], replay["wake"]["wake_id"]);
    assert_eq!(first["wake"]["attempt_id"], replay["wake"]["attempt_id"]);
    assert_eq!(replay["wake"]["replayed"], true);
    assert_eq!(count(&fixture.db, "wc_agent_wakes"), 1);
}

#[tokio::test]
async fn unsupported_host_method_quarantines_only_exact_live_carrier() {
    let fixture = mcp_continuation_fixture("unsupported-host");
    let runtime = fixture.runtime.clone().with_model_workflow_policy(
        crate::model_workflow::ModelWorkflowPolicy::from_values(None, Some("unattended")).unwrap(),
    );
    let r = &runtime;
    let a = &fixture.receiver;
    let e = &fixture.receiver_endpoint;
    let g = fixture.receiver_generation;
    let binding = bind_mcp_app(r, a, e, g);
    post_fixture_message(&fixture, "durable pending work", "unsupported-first");
    assert_eq!(listed_agent(r, a)["production_auto_resume_available"], true);
    let acquired = acquire_mcp_app(r, a, e, g, &binding);
    let w = acquired["wake"]["wake_id"].as_str().unwrap();
    let attempt = acquired["wake"]["attempt_id"].as_str().unwrap();
    prepare_mcp_app(r, a, e, g, &binding, w, attempt);
    let finish = r.agent_continuation_wake_finish_for_window(None, None, a.clone(), e.clone(), g,
        binding.clone(), w.into(), attempt.into(), "delivery_unknown".into(),
        Some(webcodex_tool_contracts::tool_call::AgentHostDispatchIssue::Unsupported));
    assert!(finish.success, "{:?}", finish.output);
    assert_eq!(listed_agent(r, a)["production_auto_resume_available"], false);
    assert_eq!(fixture.db.agent_wake(w).unwrap().unwrap().state, AgentWakeState::DeliveryUnknown);
    assert!(acquire_mcp_app(r, a, e, g, &binding)["wake"].is_null());
    let rebound = r.agent_continuation_bind(None, a.clone(), e.clone(), g, binding.clone());
    assert!(rebound.success);
    assert_eq!(listed_agent(r, a)["production_auto_resume_available"], false,
        "same View cannot erase its explicit unsupported result");
    let fresh = bind_mcp_app(r, a, e, g);
    assert_ne!(fresh, binding);
    assert_eq!(listed_agent(r, a)["production_auto_resume_available"], true);
    assert_eq!(fixture.db.agent_wake(w).unwrap().unwrap().state, AgentWakeState::DeliveryUnknown,
        "new carrier must not replay old unknown dispatch");
}

#[test]
fn explicit_activation_bootstrap_is_replayable_and_consumes_wake_separately() {
    let temp = tempfile::tempdir().unwrap();
    let db = Arc::new(Database::open(&temp.path().join("explicit-activation.db")).unwrap());
    let runtime = runtime_with_db(db.clone());
    let agent_a = create_agent(
        &runtime,
        "manual-sender",
        "Manual Sender",
        "sender",
        "sender",
        "manual-agent-a",
    );
    let agent_b = create_agent(
        &runtime,
        "manual-receiver",
        "Manual Receiver",
        "receiver",
        "receiver",
        "manual-agent-b",
    );
    let (endpoint_a, generation_a) = attach(&runtime, &agent_a, "manual-endpoint-a");
    let (endpoint_b, generation_b) = attach(&runtime, &agent_b, "manual-endpoint-b");
    let conversation_id = create_conversation(&runtime, &agent_a, &agent_b, "manual-conversation");
    post_as_agent(
        &runtime,
        &conversation_id,
        "manual activation work",
        &agent_a,
        &endpoint_a,
        generation_a,
        &agent_b,
        Some("manual-message"),
        None,
        None,
    );
    let wake_id = wake_id_for(&db, &agent_b);
    let first = runtime.bootstrap_agent_conversation(
        None,
        agent_b.clone(),
        endpoint_b.clone(),
        generation_b,
        Some(conversation_id.clone()),
        Some(wake_id.clone()),
        Some("manual-activation-key".to_string()),
    );
    assert!(first.success, "{:?}", first.output);
    assert_eq!(first.output["wake"]["state"], "delivered");
    assert_eq!(first.output["wake_activation"]["state_changed"], true);
    let consume_token = first.output["wake_activation"]["consume_token"]
        .as_str()
        .unwrap()
        .to_string();
    let attempt_id = first.output["wake_activation"]["attempt_id"].clone();

    let replay = runtime.bootstrap_agent_conversation(
        None,
        agent_b.clone(),
        endpoint_b.clone(),
        generation_b,
        Some(conversation_id),
        Some(wake_id.clone()),
        Some("manual-activation-key".to_string()),
    );
    assert!(replay.success, "{:?}", replay.output);
    assert_eq!(replay.output["wake_activation"]["replayed"], true);
    assert_eq!(replay.output["wake_activation"]["state_changed"], false);
    assert_eq!(replay.output["wake_activation"]["attempt_id"], attempt_id);
    assert_eq!(
        replay.output["wake_activation"]["consume_token"],
        consume_token
    );

    let consumed = runtime.consume_agent_wake(
        None,
        agent_b.clone(),
        endpoint_b.clone(),
        generation_b,
        wake_id.clone(),
        consume_token,
    );
    assert!(consumed.success, "{:?}", consumed.output);
    let inbox = runtime.list_agent_inbox(
        None,
        webcodex_tool_contracts::ListAgentInboxInput {
            agent_id: agent_b.clone(),
            endpoint_id: endpoint_b,
            expected_controller_generation: generation_b,
            after_delivery_order: Some(0),
            limit: Some(10),
        },
    );
    assert!(inbox.success, "{:?}", inbox.output);
    assert_eq!(
        inbox.output["total_queued_count"], 1,
        "Wake consume must not consume the Delivery"
    );
    assert_eq!(
        db.agent_wake(&wake_id).unwrap().unwrap().state,
        AgentWakeState::Consumed
    );
}

#[test]
fn mcp_app_binding_input_requires_canonical_view_fence() {
    let fixture = mcp_continuation_fixture("mcp-binding-input");
    let valid = format!(
        "wc_host_binding_{}",
        webcodex_core::compact::encode([0xa0; 16])
    );
    for invalid in [
        String::new(),
        format!("wc_binding_{}", "a".repeat(32)),
        format!("wc_host_binding_{}", "A".repeat(32)),
        format!("wc_host_binding_{}", "a".repeat(31)),
        format!("wc_host_binding_{}", "a".repeat(33)),
        format!("wc_host_binding_{}", "g".repeat(32)),
        format!("{valid}\n"),
    ] {
        let result = fixture.runtime.agent_continuation_bind(
            None,
            fixture.receiver.clone(),
            fixture.receiver_endpoint.clone(),
            fixture.receiver_generation,
            invalid,
        );
        assert!(!result.success);
        assert_eq!(result.output["error_kind"], "invalid_host_binding_id");
        assert!(
            !fixture
                .runtime
                .agent_continuations
                .as_ref()
                .unwrap()
                .binding_status(
                    &fixture.receiver,
                    &fixture.receiver_endpoint,
                    fixture.receiver_generation,
                )
                .adapter_registered
        );
    }
    let result = fixture.runtime.agent_continuation_bind(
        None,
        fixture.receiver.clone(),
        fixture.receiver_endpoint.clone(),
        fixture.receiver_generation,
        valid.clone(),
    );
    assert!(result.success);
    let state = fixture.runtime.agent_continuation_state(
        None,
        fixture.receiver,
        fixture.receiver_endpoint,
        fixture.receiver_generation,
        valid,
    );
    assert!(state.success);
    assert_eq!(
        state.output["agent_continuation"]["host_binding"]["bound"],
        true
    );
}

#[test]
fn mcp_app_same_view_bind_retry_preserves_claim_and_every_dispatch_phase() {
    let fixture = mcp_continuation_fixture("mcp-idempotent-bind");
    let binding = bind_mcp_app(
        &fixture.runtime,
        &fixture.receiver,
        &fixture.receiver_endpoint,
        fixture.receiver_generation,
    );
    let controller = fixture.runtime.agent_continuations.as_ref().unwrap();
    let retry = || {
        let before = controller
            .mcp_app_binding_observation(
                &fixture.receiver,
                &fixture.receiver_endpoint,
                fixture.receiver_generation,
            )
            .unwrap();
        let durable_before = before
            .active_wake_id
            .as_ref()
            .map(|wake| fixture.db.agent_wake(wake).unwrap().unwrap());
        let result = fixture.runtime.agent_continuation_bind(
            None,
            fixture.receiver.clone(),
            fixture.receiver_endpoint.clone(),
            fixture.receiver_generation,
            binding.clone(),
        );
        assert!(result.success);
        assert_eq!(
            result.output["agent_continuation"]["host_binding"]["bound"],
            true
        );
        assert_eq!(
            controller
                .mcp_app_binding_observation(
                    &fixture.receiver,
                    &fixture.receiver_endpoint,
                    fixture.receiver_generation,
                )
                .unwrap(),
            before,
            "same-id renew must preserve the exact active claim and phase"
        );
        if let Some(durable_before) = durable_before {
            assert_eq!(
                fixture
                    .db
                    .agent_wake(&durable_before.wake_id)
                    .unwrap()
                    .unwrap(),
                durable_before
            );
        }
        let capable: bool = fixture
            .db
            .conn_for_tests()
            .query_row(
                "SELECT wake_capable FROM wc_agent_endpoints WHERE endpoint_id = ?1",
                [&fixture.receiver_endpoint],
                |row| row.get(0),
            )
            .unwrap();
        assert!(capable);
    };
    retry();
    post_fixture_message(&fixture, "first work", "idempotent-bind-first");
    let acquired = acquire_mcp_app(
        &fixture.runtime,
        &fixture.receiver,
        &fixture.receiver_endpoint,
        fixture.receiver_generation,
        &binding,
    );
    let wake = acquired["wake"]["wake_id"].as_str().unwrap();
    let attempt = acquired["wake"]["attempt_id"].as_str().unwrap();
    retry(); // Claimed but pre-fence: replacement would revoke this Attempt.
    let replay = acquire_mcp_app(
        &fixture.runtime,
        &fixture.receiver,
        &fixture.receiver_endpoint,
        fixture.receiver_generation,
        &binding,
    );
    assert_eq!(replay["wake"]["attempt_id"], attempt);
    assert_eq!(replay["wake"]["replayed"], true);
    let (_, message) = prepare_mcp_app(
        &fixture.runtime,
        &fixture.receiver,
        &fixture.receiver_endpoint,
        fixture.receiver_generation,
        &binding,
        wake,
        attempt,
    );
    retry(); // Prepared: replacement would force delivery_unknown.
    let consumed = fixture.runtime.consume_agent_wake(
        None,
        fixture.receiver.clone(),
        fixture.receiver_endpoint.clone(),
        fixture.receiver_generation,
        wake.to_string(),
        resume_field(&message, "consume_token"),
    );
    assert!(consumed.success);
    retry(); // Consume before ACK must keep the old claim for late finish.
    let ack = fixture.runtime.agent_continuation_wake_finish(
        None,
        fixture.receiver.clone(),
        fixture.receiver_endpoint.clone(),
        fixture.receiver_generation,
        binding.clone(),
        wake.to_string(),
        attempt.to_string(),
        "dispatch_accepted".to_string(),
    );
    assert!(ack.success);
    retry();
    post_fixture_message(&fixture, "successor work", "idempotent-bind-second");
    let successor = acquire_mcp_app(
        &fixture.runtime,
        &fixture.receiver,
        &fixture.receiver_endpoint,
        fixture.receiver_generation,
        &binding,
    );
    assert_ne!(successor["wake"]["wake_id"], wake);
    assert_ne!(successor["wake"]["attempt_id"], attempt);
    assert!(successor["wake"]["dispatch_observation"].is_null());
    retry();
    let wake = successor["wake"]["wake_id"].as_str().unwrap();
    let attempt = successor["wake"]["attempt_id"].as_str().unwrap();
    prepare_mcp_app(
        &fixture.runtime,
        &fixture.receiver,
        &fixture.receiver_endpoint,
        fixture.receiver_generation,
        &binding,
        wake,
        attempt,
    );
    let unknown = fixture.runtime.agent_continuation_wake_finish(
        None,
        fixture.receiver.clone(),
        fixture.receiver_endpoint.clone(),
        fixture.receiver_generation,
        binding.clone(),
        wake.to_string(),
        attempt.to_string(),
        "delivery_unknown".to_string(),
    );
    assert!(unknown.success);
    retry();
}
