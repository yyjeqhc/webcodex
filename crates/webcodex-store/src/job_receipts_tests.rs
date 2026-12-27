use crate::Database;
use webcodex_core::runner_job_receipt::{
    RetainedJobReceipt, RunnerAccessGroup, JOB_RECEIPT_PAYLOAD_MAX_BYTES,
};
use webcodex_core::runner_protocol::{
    JOB_INVENTORY_MAX_TERMINAL_JOBS, JOB_TERMINAL_RETENTION_SECS,
};

fn receipt(now: i64, id: &str) -> RetainedJobReceipt {
    RetainedJobReceipt {
        client_id: "receipt-runner".into(), runner_instance_id: "old-instance".into(), auth_group: None, owner_at_admission: Some("alice".into()), kind: "shell".into(), terminal_observed_at: now, expires_at: now + JOB_TERMINAL_RETENTION_SECS,
        snapshot: serde_json::from_value(serde_json::json!({
            "job_id": id, "request_id": format!("req-{id}"), "status": "completed", "update_seq": 3,
            "created_at": now - 2, "started_at": now - 1, "ended_at": now, "exit_code": 0,
            "context": {"command_preview": "echo done"},
            "stdout": {"tail": "done\n", "first_retained_line": 8, "next_line": 9, "truncated": true}
        })).unwrap(),
    }
}

#[test]
fn job_receipts_upgrade_preserves_legacy_deadline_without_accepting_arbitrary_ttl() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("legacy.db");
    let now = chrono::Utc::now().timestamp();
    let db = Database::open(&path).unwrap();
    let mut legacy = receipt(now - 890, "legacy");
    db.upsert_job_receipt(&legacy, now).unwrap();
    // Reproduce the old binary's persisted 15-minute contract, independently
    // of the current writer and its 24-hour constant.
    legacy.expires_at = legacy.terminal_observed_at + 900;
    db.conn_for_tests()
        .execute(
            "UPDATE wc_job_receipts SET expires_at = terminal_observed_at + 900",
            [],
        )
        .unwrap();
    drop(db);
    let db = Database::open(&path).unwrap();
    assert_eq!(db.load_job_receipts(now).unwrap(), vec![legacy.clone()]);
    for ttl in [899, 901, JOB_TERMINAL_RETENTION_SECS + 1] {
        let mut invalid = receipt(now, "invalid");
        invalid.expires_at = now + ttl;
        assert!(db.upsert_job_receipt(&invalid, now).is_err());
    }
    assert!(db.load_job_receipts(legacy.expires_at).unwrap().is_empty());
}

#[test]
fn job_receipts_schema_additive_reopen_first_write_and_fixed_expiry() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("receipts.db");
    // Current pre-feature schema opens additively, including existing data.
    let db = Database::open(&path).unwrap();
    db.conn_for_tests().execute_batch("DROP TABLE wc_job_receipts; CREATE TABLE legacy_marker(value TEXT); INSERT INTO legacy_marker VALUES ('preserved')").unwrap();
    drop(db);
    let now = chrono::Utc::now().timestamp();
    let original = receipt(now - JOB_TERMINAL_RETENTION_SECS + 10, "job-reopen");
    let db = Database::open(&path).unwrap();
    db.upsert_job_receipt(&original, now).unwrap();
    let mut replay = original.clone();
    replay.terminal_observed_at = now;
    replay.expires_at = now + JOB_TERMINAL_RETENTION_SECS;
    replay.snapshot.status = "failed".into();
    replay.snapshot.exit_code = Some(7);
    replay.owner_at_admission = Some("mallory".into());
    db.upsert_job_receipt(&replay, now).unwrap();
    drop(db);
    for _ in 0..3 {
        let db = Database::open(&path).unwrap();
        assert_eq!(db.load_job_receipts(now).unwrap(), vec![original.clone()]);
        assert_eq!(
            db.conn_for_tests()
                .query_row("SELECT value FROM legacy_marker", [], |r| r
                    .get::<_, String>(0))
                .unwrap(),
            "preserved"
        );
    }
    let db = Database::open(&path).unwrap();
    assert_eq!(db.prune_job_receipts(original.expires_at).unwrap(), 1);
    assert_eq!(db.prune_job_receipts(original.expires_at).unwrap(), 0);
    assert!(db
        .load_job_receipts(original.expires_at)
        .unwrap()
        .is_empty());
}

#[test]
fn job_receipts_storage_bounded_per_logical_runner_and_pruned_on_open() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("receipts.db");
    let db = Database::open(&path).unwrap();
    let now = chrono::Utc::now().timestamp();
    for i in 0..JOB_INVENTORY_MAX_TERMINAL_JOBS + 5 {
        let mut value = receipt(now - 100 + i as i64, &format!("job-{i:03}"));
        value.runner_instance_id = format!("instance-{i}");
        db.upsert_job_receipt(&value, now).unwrap();
    }
    let rows = db.load_job_receipts(now).unwrap();
    assert_eq!(rows.len(), JOB_INVENTORY_MAX_TERMINAL_JOBS);
    assert_eq!(rows[0].snapshot.job_id, "job-005");
    db.conn_for_tests()
        .execute("UPDATE wc_job_receipts SET expires_at = ?1", [now])
        .unwrap();
    drop(db);
    let reopened = Database::open(&path).unwrap();
    assert!(reopened.load_job_receipts(now).unwrap().is_empty());
}

#[test]
fn job_receipts_malformed_oversized_active_and_authorization_fail_closed() {
    let temp = tempfile::tempdir().unwrap();
    let db = Database::open(&temp.path().join("receipts.db")).unwrap();
    let now = chrono::Utc::now().timestamp();
    for id in [
        "valid",
        "bad-json",
        "bad-auth",
        "bad-owner",
        "active",
        "oversized",
        "wrong-id",
        "argv",
        "detached",
        "cursor",
    ] {
        db.upsert_job_receipt(&receipt(now, id), now).unwrap();
    }
    {
        let conn = db.conn_for_tests();
        conn.execute_batch("UPDATE wc_job_receipts SET snapshot = '{' WHERE job_id='bad-json';
            UPDATE wc_job_receipts SET auth_kind = 'unknown' WHERE job_id='bad-auth';
            UPDATE wc_job_receipts SET owner_at_admission = NULL WHERE job_id='bad-owner';
            UPDATE wc_job_receipts SET snapshot = json_set(snapshot, '$.status', 'running') WHERE job_id='active';
            UPDATE wc_job_receipts SET snapshot = json_set(snapshot, '$.job_id', 'other') WHERE job_id='wrong-id';
            UPDATE wc_job_receipts SET snapshot = json_set(snapshot, '$.context.validation', json('{}')) WHERE job_id='argv';
            UPDATE wc_job_receipts SET kind = 'run_detached_process' WHERE job_id='detached';
            UPDATE wc_job_receipts SET snapshot = json_set(snapshot, '$.stdout.next_line', 1) WHERE job_id='cursor';").unwrap();
        conn.execute(
            "UPDATE wc_job_receipts SET snapshot = ?1 WHERE job_id='oversized'",
            ["x".repeat(JOB_RECEIPT_PAYLOAD_MAX_BYTES + 1)],
        )
        .unwrap();
    }
    assert_eq!(
        db.load_job_receipts(now).unwrap(),
        vec![receipt(now, "valid")]
    );
    let mut bad = receipt(now, "reject");
    bad.snapshot.status = "running".into();
    assert!(db.upsert_job_receipt(&bad, now).is_err());
    bad.snapshot.status = "completed".into();
    bad.auth_group = Some(RunnerAccessGroup::SharedKey("plaintext".into()));
    assert!(db.upsert_job_receipt(&bad, now).is_err());
}

#[test]
fn job_receipts_failed_result_roundtrips_all_explicit_authorization_partitions() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("receipts.db");
    let now = chrono::Utc::now().timestamp();
    let mut expected = Vec::new();
    let db = Database::open(&path).unwrap();
    for (index, group) in [
        None,
        Some(RunnerAccessGroup::SharedKey("a".repeat(64))),
        Some(RunnerAccessGroup::ProjectGrant("grant".into())),
        Some(RunnerAccessGroup::OpenAnonymous),
    ]
    .into_iter()
    .enumerate()
    {
        let mut value = receipt(now, &format!("failed-{index}"));
        value.auth_group = group;
        value.owner_at_admission = None;
        value.snapshot.status = "failed".into();
        value.snapshot.exit_code = Some(7);
        db.upsert_job_receipt(&value, now).unwrap();
        expected.push(value);
    }
    drop(db);
    assert_eq!(
        Database::open(&path)
            .unwrap()
            .load_job_receipts(now)
            .unwrap(),
        expected
    );
}

#[test]
fn mcp_events_atomic_receipt_no_replay_and_bounded_recovery() {
    use crate::mcp_events::Subscription;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("events.db");
    let db = Database::open(&path).unwrap();
    let now = chrono::Utc::now().timestamp();
    let mut sub = Subscription {
        id: "s".into(),
        user_id: "alice".into(),
        client: None,
        credential: "k".into(),
        job: None,
        project: Some("agent:receipt-runner:demo".into()),
        pin: Some("registration".into()),
        url: "https://example.invalid".into(),
        secret: vec![1; 32],
        verified: 0,
        expires: (now + 600) * 1_000_000,
        generation: "one".into(),
    };
    db.subscribe_event(&sub).unwrap();
    let us = chrono::Utc::now().timestamp_micros() + 1;
    let mut r = receipt(now, "live");
    r.snapshot.context.runtime_project_id = sub.project.clone();
    db.enqueue_terminal_event(
        "past",
        sub.project.as_deref(),
        now * 1_000_000,
        r.expires_at,
    )
    .unwrap();
    db.enqueue_terminal_event(
        "other",
        Some("agent:receipt-runner:other"),
        us,
        r.expires_at,
    )
    .unwrap();
    assert!(db.claim_event(us).unwrap().is_none());
    db.upsert_observed_job_receipt(&r, now, Some(us)).unwrap();
    db.upsert_observed_job_receipt(&r, now, Some(us + 1))
        .unwrap();
    let first = db.claim_event(us).unwrap().unwrap();
    assert_eq!(first.job, "live");
    assert_eq!(first.attempt, 1);
    drop(db);
    let db = Database::open(&path).unwrap();
    assert!(db.claim_event(us + 29_000_000).unwrap().is_none());
    let mut t = us + 30_000_000;
    for attempt in 2..=5 {
        let d = db.claim_event(t).unwrap().unwrap();
        assert_eq!(d.attempt, attempt);
        assert_eq!(d.occurred, us);
        assert!(!db.event_current(&first, t).unwrap());
        db.finish_event(&d, false, true, t).unwrap();
        assert!(db.claim_event(t + 1).unwrap().is_none());
        t += 130_000_000;
    }
    assert!(db.claim_event(t).unwrap().is_none());
    sub.generation = "two".into();
    db.subscribe_event(&sub).unwrap();
    db.unsubscribe_event("s", "alice", Some("one")).unwrap();
    db.enqueue_terminal_event("new", sub.project.as_deref(), us + 10, r.expires_at)
        .unwrap();
    assert!(db.claim_event(t).unwrap().is_some());
    db.prune_events(sub.expires).unwrap();
    assert!(db.claim_event(sub.expires).unwrap().is_none());
    assert_eq!(
        db.conn_for_tests()
            .query_row("SELECT count(*) FROM wc_event_deliveries", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
}
