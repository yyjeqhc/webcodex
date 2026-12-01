use super::*;
use webcodex_core::validation_source::{ValidationSourceFence, ValidationSourceState};

fn marker(generation: u64) -> ValidationSourceFence {
    ValidationSourceFence {
        epoch: "a".repeat(32),
        generation,
        quiescent: true,
    }
}

fn check(source: Value, success: bool) -> Value {
    let store = SessionStore::default();
    let session = store.start_session(Some("agent:eval:demo".into()), None);
    record_finished_tool(
        &store,
        &session.session_id,
        "cargo_check",
        json!({"project":"agent:eval:demo"}),
        success,
        json!({"exit_code": if success {0} else {101}, "stdout_tail":"", "stderr_tail":"",
            "execution_state":"completed", "source_state": source}),
    );
    let summary = store.summary(&session.session_id, Some(50)).unwrap();
    let current = current_validation_evidence_for_session(&summary, 50);
    assert_ne!(current.current_validation["status"], "passed");
    assert_eq!(
        current
            .current_validation
            .get("successes")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        0
    );
    validation_summary_for_session(&summary)
}

#[test]
fn evidence_source_missing_legacy_and_uncrossed_are_never_current_success() {
    for source in [
        Value::Null,
        json!(ValidationSourceState::default()),
        json!(ValidationSourceState::observe(
            Some(&marker(1)),
            Some(&marker(1))
        )),
    ] {
        let result = check(source, true);
        assert_eq!(
            result["status"], "passed",
            "historical execution fact stays true"
        );
        assert_eq!(result["latest"]["validation_passed"], true);
        assert_eq!(result["latest"]["source_state"]["freshness"], "unproven");
        assert_eq!(result["current_evidence"]["status"], "unproven");
        assert_eq!(
            result["current_evidence"]["reason"],
            "validation_source_unproven"
        );
        assert_eq!(result["current_evidence"]["successes"], 0);
    }
}

#[test]
fn evidence_source_crossing_rejects_success_without_any_session_mutation_event() {
    let result = check(
        json!(ValidationSourceState::observe(
            Some(&marker(1)),
            Some(&marker(3))
        )),
        true,
    );
    assert_eq!(result["status"], "passed");
    assert_eq!(result["latest"]["source_state"]["freshness"], "stale");
    assert_eq!(result["current_evidence"]["status"], "stale");
    assert_eq!(
        result["current_evidence"]["reason"],
        "validation_source_fence_crossed"
    );
}

#[test]
fn evidence_source_spoofed_current_or_malformed_marker_fails_closed() {
    for source in [
        json!({"freshness":"current","observed_mutation_fence":"uncrossed"}),
        json!({"freshness":"unproven","observed_mutation_fence":"uncrossed",
            "start_fence":{"epoch":"not-a-marker","generation":0,"quiescent":true}}),
    ] {
        let result = check(source, true);
        assert_eq!(result["current_evidence"]["status"], "unproven");
        assert_eq!(
            result["latest"]["source_state"]["observed_mutation_fence"],
            "unknown"
        );
    }
}

#[test]
fn evidence_source_unproven_does_not_turn_terminal_failure_into_unknown_outcome() {
    let result = check(json!(ValidationSourceState::default()), false);
    assert_eq!(result["latest"]["validation_passed"], false);
    assert_eq!(
        result["latest"]["failure_class"],
        "execution_or_correctness"
    );
    assert_eq!(result["current_evidence"]["status"], "failed");
}

#[test]
fn required_project_validation_uncrossed_proves_execution_not_freshness() {
    use crate::{required_project_validation_evidence, RequiredValidationStatus};
    use webcodex_core::project_validation::{ProjectValidationAction, ProjectValidationAdapter};
    let project = "agent:eval:demo";
    let store = SessionStore::default();
    let session = store.start_session(Some(project.into()), None);
    let summary = store.summary(&session.session_id, Some(50)).unwrap();
    let required = |summary: &sessions::SessionSummary| {
        required_project_validation_evidence(
            summary,
            ProjectValidationAdapter::Rust,
            ProjectValidationAction::Check,
            None,
        )
    };
    assert_eq!(required(&summary), RequiredValidationStatus::Missing);
    let input = session_log_arguments_for_tool_request(
        "project_validate",
        &json!({
            "project": project, "cwd": ".", "action": "check", "adapter": "rust"
        }),
    );
    record_finished_tool(
        &store,
        &session.session_id,
        "project_validate",
        input,
        true,
        json!({
            "exit_code": 0, "execution_state": "completed", "cwd": ".",
            "backend": "rust", "action": "check", "adapter": "cargo_check",
            "validation_target_id": "target:0123456789abcdef01234567",
            "stdout_tail": "", "stderr_tail": "",
            "source_state": ValidationSourceState::observe(Some(&marker(1)), Some(&marker(1)))
        }),
    );
    let summary = store.summary(&session.session_id, Some(50)).unwrap();
    assert_eq!(required(&summary), RequiredValidationStatus::Satisfied);
    assert_eq!(
        ValidationReport::from_events(&summary, &summary.events, 0)
            .facts()
            .current_status(),
        Some(ValidationStatus::Unproven)
    );
}

#[test]
fn quality_policy_distinguishes_durable_attempt_identity_from_evicted_evidence() {
    use crate::{required_project_validation_evidence_from_retained, RequiredValidationStatus};
    use webcodex_core::project_validation::{ProjectValidationAction, ProjectValidationAdapter};
    use webcodex_core::workflow_session_contract::SessionMode;
    for durable in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let store = if durable {
            SessionStore::with_persistence(temp.path().join("sessions.json"), 16, 20)
        } else {
            SessionStore::new(16, 20)
        };
        let project = "agent:eval:demo";
        let session = store
            .ensure_coding_session(sessions::CodingSessionRequest {
                project_identity: None,
                project: project.into(),
                authority_fingerprint: "f".repeat(64),
                resume_session_id: None,
                instruction: Some("validate the project".into()),
                mode: SessionMode::Normal,
                guards: sessions::SessionGuards::default(),
                execution_context: None,
                project_instructions: None,
                transport: sessions::SessionTransport::Api,
                context_refreshed: true,
                write_scope_verified: true,
            })
            .unwrap()
            .summary;
        for _ in 0..110 {
            record_finished_tool(
                &store,
                &session.session_id,
                "read_files",
                json!({"project":project}),
                true,
                json!({}),
            );
        }
        let input = session_log_arguments_for_tool_request(
            "project_validate",
            &json!({"project":project, "cwd":".", "action":"check", "adapter":"rust"}),
        );
        record_finished_tool(
            &store,
            &session.session_id,
            "project_validate",
            input,
            true,
            json!({"exit_code":0, "execution_state":"completed", "cwd":".",
                "backend":"rust", "action":"check", "adapter":"cargo_check",
                "validation_target_id":"target:0123456789abcdef01234567",
                "stdout_tail":"", "stderr_tail":"",
                "source_state":ValidationSourceState::observe(Some(&marker(1)),Some(&marker(1)))}),
        );
        if durable {
            store.flush_persistence();
        }
        let revision = store.handoff_revision(&session.session_id).unwrap();
        let retained = store
            .retained_attempt_evidence_at(&session.session_id, revision)
            .unwrap();
        assert_eq!(retained.summary().retention_truncated, !durable);
        assert_eq!(retained.attempt_start(), durable.then_some(0));
        assert_eq!(
            required_project_validation_evidence_from_retained(
                &retained,
                ProjectValidationAdapter::Rust,
                ProjectValidationAction::Check,
                None
            ),
            if durable {
                RequiredValidationStatus::Satisfied
            } else {
                RequiredValidationStatus::Unavailable
            }
        );
    }
}

#[test]
fn required_test_evidence_rejects_partial_or_uncertain_validation() {
    use crate::{required_project_validation_evidence, RequiredValidationStatus as Status};
    use webcodex_core::project_validation::{ProjectValidationAction, ProjectValidationAdapter};
    let project = "agent:eval:demo";
    let good_source = json!(ValidationSourceState::observe(
        Some(&marker(1)),
        Some(&marker(1))
    ));
    let cases = [
        (json!({}), good_source.clone(), 3, true, Status::Satisfied),
        (
            json!({}),
            good_source.clone(),
            1,
            true,
            Status::InsufficientTestCount,
        ),
        (
            json!({}),
            good_source.clone(),
            0,
            true,
            Status::InsufficientTestCount,
        ),
        (
            json!({}),
            json!(ValidationSourceState::default()),
            3,
            true,
            Status::UnknownFence,
        ),
        (
            json!({}),
            json!(ValidationSourceState::observe(
                Some(&marker(1)),
                Some(&marker(2))
            )),
            3,
            true,
            Status::Stale,
        ),
        (json!({}), good_source.clone(), 3, false, Status::Failed),
        (
            json!({"cwd":"nested"}),
            good_source.clone(),
            3,
            true,
            Status::Missing,
        ),
        (
            json!({"adapter":"auto"}),
            good_source.clone(),
            3,
            true,
            Status::Missing,
        ),
        (
            json!({"packages":["one"]}),
            good_source.clone(),
            3,
            true,
            Status::Missing,
        ),
        (
            json!({"filter":"one"}),
            good_source.clone(),
            3,
            true,
            Status::Missing,
        ),
    ];
    for (extra, source, count, success, expected) in cases {
        let store = SessionStore::default();
        let session = store.start_session(Some(project.into()), None);
        let mut request = json!({"project":project,"cwd":".","action":"test","adapter":"rust"});
        request
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let input = session_log_arguments_for_tool_request("project_validate", &request);
        record_finished_tool(
            &store,
            &session.session_id,
            "project_validate",
            input,
            success,
            json!({
                "exit_code": if success {0} else {1}, "execution_state":"completed", "cwd":".",
                "backend":"rust", "action":"test", "adapter":"cargo_test",
                "validation_target_id":"target:0123456789abcdef01234567",
                "stdout_tail":"", "stderr_tail":"",
                "tests_detected":true, "tests_run_count":count, "tests_passed":count,
                "tests_failed":0, "zero_tests_run":count == 0, "source_state":source
            }),
        );
        let summary = store.summary(&session.session_id, Some(50)).unwrap();
        assert_eq!(
            required_project_validation_evidence(
                &summary,
                ProjectValidationAdapter::Rust,
                ProjectValidationAction::Test,
                Some(2)
            ),
            expected,
            "{request}"
        );
    }
}
