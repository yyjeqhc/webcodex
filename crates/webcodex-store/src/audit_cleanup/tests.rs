use super::*;
use serde_json::{json, Value};

const APPLY: AuditCleanupMode = AuditCleanupMode::Apply { vacuum: false };

fn fixture(path: &Path) {
    let db = Database::open(&path.to_path_buf()).unwrap();
    let conn = db.conn_for_tests();
    let snapshot = json!({
        "output": {"service":"webcodex","version":"0.5.1","runners":{"clients":["private".repeat(2048)]}},
        "model_ergonomics":{"success":true}, "other":{"keep":1}
    });
    conn.execute(
        "INSERT INTO action_sessions(session_id,status,created_at,updated_at,total_actions)
                  VALUES('session','closed',1,2,136)",
        [],
    )
    .unwrap();
    conn.execute("WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<136)
        INSERT INTO action_events(event_id,session_id,started_at,ended_at,duration_ms,endpoint,
        operation,action_name,status,http_status,changed_files_json,ids_json,summary_json,server_trace_id)
        SELECT 'e'||n,'session',1,2,1,'/api/runtime/status','get_runtime_status','getRuntimeStatus',
        'success',200,'[]','{}',?1,'trace'||n FROM seq", [snapshot.to_string()]).unwrap();
    conn.execute_batch(r#"
        UPDATE action_events SET endpoint='/api/tools/call',action_name='callTool' WHERE event_id='e129';
        UPDATE action_events SET endpoint='/mcp',action_name='toolsCall' WHERE event_id='e130';
        UPDATE action_events SET status='failed' WHERE event_id='e131';
        UPDATE action_events SET operation='run_process' WHERE event_id='e132';
        UPDATE action_events SET summary_json='{' WHERE event_id='e133';
        UPDATE action_events SET summary_json='{"output":{"runner_count":1}}' WHERE event_id='e134';
        UPDATE action_events SET http_status=400 WHERE event_id='e135';
        UPDATE action_events SET action_name='other' WHERE event_id='e136';
        INSERT INTO action_event_workflow_links(event_id,workflow_session_id,workflow_session_relation,linked_at_ms)
        VALUES('e1','workflow','recording',1000);
    "#).unwrap();
}

fn summary(conn: &Connection, id: &str) -> String {
    conn.query_row(
        "SELECT summary_json FROM action_events WHERE event_id=?1",
        [id],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn preview_backup_cleanup_and_vacuum_preserve_event_history() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("server.db");
    fixture(&path);
    let size = path.metadata().unwrap().len();
    let preview = clean_runtime_status_audit(&path, AuditCleanupMode::Preview).unwrap();
    assert_eq!(preview.matching_events, 129);
    assert_eq!(preview.updated_events, 0);
    assert!(preview.backup_file.is_none());
    assert!(preview.summary_bytes_saved > 1_000_000);
    let report =
        clean_runtime_status_audit(&path, AuditCleanupMode::Apply { vacuum: true }).unwrap();
    assert_eq!(report.updated_events, 129);
    assert_eq!(preview.summary_bytes_saved, report.summary_bytes_saved);
    assert!(report.vacuumed && path.metadata().unwrap().len() < size);
    let backup_path = dir.path().join(report.backup_file.unwrap());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            backup_path.metadata().unwrap().permissions().mode() & 0o077,
            0
        );
    }
    let old = Connection::open(backup_path).unwrap();
    let db = Database::open(&path).unwrap();
    let (count, events) = db.list_action_events_with_count("session", 200).unwrap();
    assert_eq!((count, events.len()), (136, 136));
    assert_eq!(
        db.get_action_session("session")
            .unwrap()
            .unwrap()
            .total_actions,
        136
    );
    let conn = db.conn_for_tests();
    for i in 1..=136 {
        let id = format!("e{i}");
        if i <= 129 {
            assert!(summary(&old, &id).contains("private"));
            assert_eq!(
                serde_json::from_str::<Value>(&summary(&conn, &id)).unwrap(),
                json!({"model_ergonomics":{"success":true},"other":{"keep":1}})
            );
        } else {
            assert_eq!(summary(&conn, &id), summary(&old, &id));
        }
    }
    assert_eq!(conn.query_row("SELECT server_trace_id FROM action_events JOIN action_event_workflow_links USING(event_id) WHERE workflow_session_id='workflow'", [], |r| r.get::<_,String>(0)).unwrap(),"trace1");
    drop(conn);
    drop(db);
    let repeat = clean_runtime_status_audit(&path, APPLY).unwrap();
    assert_eq!(repeat.updated_events, 0);
    assert!(repeat.backup_file.is_none());
}

#[test]
fn maintenance_refuses_missing_live_or_busy_database() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("server.db");
    assert!(clean_runtime_status_audit(&path, APPLY).is_err());
    assert!(!path.exists());
    fixture(&path);
    let db = Database::open(&path).unwrap();
    let guard = ServerInstanceGuard::acquire(&db).unwrap();
    assert!(clean_runtime_status_audit(&path, APPLY).is_err());
    drop(guard);
    let conn = db.conn_for_tests();
    conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert!(clean_runtime_status_audit(&path, APPLY).is_err());
    assert!(summary(&conn, "e1").contains("private"));
}

#[test]
fn failure_rolls_back_current_batch_and_retry_only_processes_remainder() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("server.db");
    fixture(&path);
    Connection::open(&path)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER fail_cleanup BEFORE UPDATE ON action_events WHEN OLD.event_id='e129'
         BEGIN SELECT RAISE(ABORT,'injected'); END;",
        )
        .unwrap();
    assert!(clean_runtime_status_audit(&path, APPLY).is_err());
    Connection::open(&path)
        .unwrap()
        .execute_batch("DROP TRIGGER fail_cleanup")
        .unwrap();
    let retry = clean_runtime_status_audit(&path, APPLY).unwrap();
    assert_eq!(retry.updated_events, 1);
    assert!(!retry.vacuumed);
}

#[test]
fn skips_ambiguous_and_oversized_snapshots_and_allows_later_compaction() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("server.db");
    fixture(&path);
    {
        let conn = Connection::open(&path).unwrap();
        let first = summary(&conn, "e1");
        let duplicate = format!(
            r#"{{"output":{},"output":{{}}}}"#,
            serde_json::from_str::<Value>(&first).unwrap()["output"]
        );
        conn.execute(
            "UPDATE action_events SET summary_json=? WHERE event_id='e1'",
            [duplicate],
        )
        .unwrap();
        conn.execute(
            "UPDATE action_events SET summary_json=? WHERE event_id='e2'",
            [format!("{first}{}", " ".repeat(1048576))],
        )
        .unwrap();
    }
    let report = clean_runtime_status_audit(&path, APPLY).unwrap();
    assert_eq!(report.updated_events, 127);
    assert!(!report.vacuumed);
    let later =
        clean_runtime_status_audit(&path, AuditCleanupMode::Apply { vacuum: true }).unwrap();
    assert_eq!(later.updated_events, 0);
    assert!(later.vacuumed && later.backup_file.is_some());
    let conn = Connection::open(&path).unwrap();
    assert!(summary(&conn, "e1").contains("private"));
    assert!(summary(&conn, "e2").len() > 1048576);
}
