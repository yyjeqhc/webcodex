//! Explicit offline maintenance. Never run startup migrations or unrelated purges.
use crate::{Database, ServerInstanceGuard};
use anyhow::{ensure, Context};
use rusqlite::{
    backup::{Backup, StepResult},
    Connection, OpenFlags,
};
use std::{fs::OpenOptions, path::Path};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditCleanupMode {
    Preview,
    Apply { vacuum: bool },
}

#[derive(Default, Debug, serde::Serialize)]
pub struct AuditCleanupReport {
    pub matching_events: u64,
    pub summary_bytes_saved: u64,
    pub updated_events: u64,
    pub backup_file: Option<String>,
    pub vacuumed: bool,
}

// Only these HTTP adapters wrote the raw success envelope. Keep all sibling
// fields (including telemetry) and leave MCP, failures and new projections alone.
// Bound JSON parsing per record and page by rowid without materializing payloads.
const PAGE: &str = "
SELECT rowid, CASE WHEN operation='get_runtime_status'
    AND status='success' AND http_status=200
    AND ((endpoint='/api/runtime/status' AND action_name='getRuntimeStatus')
      OR (endpoint='/api/tools/call' AND action_name='callTool'))
    AND typeof(summary_json)='text' AND octet_length(summary_json)<=1048576
    THEN CASE WHEN json_valid(summary_json) THEN
      CASE WHEN json_extract(summary_json,'$.output.service')='webcodex'
        AND json_type(summary_json,'$.output.version')='text'
        AND (json_type(summary_json,'$.output.runners')='object'
          OR json_type(summary_json,'$.output.focus')='object')
        AND (SELECT count(*) FROM json_each(summary_json) WHERE key='output')=1
      THEN octet_length(summary_json)-octet_length(json_remove(summary_json,'$.output'))
      END
    END END
FROM action_events WHERE rowid>?1 ORDER BY rowid LIMIT 128";

fn quick_check(conn: &Connection) -> anyhow::Result<()> {
    let result: String = conn.query_row("PRAGMA quick_check", [], |row| row.get(0))?;
    ensure!(result == "ok", "SQLite quick_check failed");
    Ok(())
}

fn backup(conn: &Connection, path: &Path) -> anyhow::Result<String> {
    let name = format!("webcodex-before-audit-{}.db", uuid::Uuid::new_v4());
    // A crash during the copy must not leave a plausible recovery file.
    let target = path.with_file_name(format!("{name}.partial"));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options
        .open(&target)
        .context("create private backup beside database")?;
    let copy = || -> anyhow::Result<()> {
        let mut dest = Connection::open_with_flags(&target, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        {
            let task = Backup::new(conn, &mut dest)?;
            loop {
                match task.step(512)? {
                    StepResult::Done => break,
                    StepResult::More => continue,
                    _ => anyhow::bail!("database busy during backup"),
                }
            }
        }
        quick_check(&dest)?;
        dest.close().map_err(|(_, e)| e)?;
        file.sync_all()?;
        Ok(())
    };
    if let Err(err) = copy() {
        drop(file);
        let _ = std::fs::remove_file(&target);
        return Err(err.context("backup failed before cleanup"));
    }
    drop(file);
    std::fs::rename(&target, path.with_file_name(&name)).context("publish verified backup")?;
    #[cfg(unix)]
    std::fs::File::open(path.parent().context("missing database directory")?)?.sync_all()?;
    Ok(name)
}

/// Stop the Server first. The ownership lock and SQLite exclusive lock span the
/// backup, every commit and optional VACUUM. A retry skips completed batches.
pub fn clean_runtime_status_audit(
    path: &Path,
    mode: AuditCleanupMode,
) -> anyhow::Result<AuditCleanupReport> {
    ensure!(
        path.is_absolute() && path.is_file(),
        "expected an absolute path to an existing Server database"
    );
    let path = path.canonicalize()?;
    let _owner = ServerInstanceGuard::acquire_path(path.clone())?;
    let apply = mode != AuditCleanupMode::Preview;
    let flags = if apply {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    };
    let mut conn = Connection::open_with_flags(&path, flags)?;
    conn.execute_batch(
        "PRAGMA busy_timeout=0; PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF;",
    )?;
    if apply {
        conn.execute_batch(
            "PRAGMA locking_mode=EXCLUSIVE; PRAGMA synchronous=FULL; BEGIN EXCLUSIVE; COMMIT;",
        )
        .context("exclusive access required, stop the Server and close database readers")?;
    } else {
        conn.execute_batch("BEGIN")?;
    }
    Database::validate_agent_wake_schema(&conn)?;
    crate::schema::validate_supported_domain_schemas(&conn)?;
    conn.prepare("SELECT s.session_id, l.workflow_session_id FROM action_sessions s, action_event_workflow_links l LIMIT 0")?;
    let mut report = AuditCleanupReport::default();
    run_cleanup(&mut conn, &path, mode, &mut report).with_context(|| {
        match &report.backup_file {
            Some(name) => format!(
                "maintenance stopped after {} committed updates. Verified backup: {name}",
                report.updated_events
            ),
            None => "maintenance stopped before any summary updates".into(),
        }
    })?;
    Ok(report)
}

fn run_cleanup(
    conn: &mut Connection,
    path: &Path,
    mode: AuditCleanupMode,
    report: &mut AuditCleanupReport,
) -> anyhow::Result<()> {
    let apply = mode != AuditCleanupMode::Preview;
    let mut cursor = i64::MIN;
    loop {
        let mut ids = Vec::new();
        let before = cursor;
        {
            let mut page = conn.prepare_cached(PAGE)?;
            let mut rows = page.query([cursor])?;
            while let Some(row) = rows.next()? {
                cursor = row.get(0)?;
                if let Some(bytes) = row.get::<_, Option<u32>>(1)? {
                    ids.push(cursor);
                    report.summary_bytes_saved += u64::from(bytes);
                    report.matching_events += 1;
                }
            }
        }
        if cursor == before {
            break;
        }
        if !apply || ids.is_empty() {
            continue;
        }
        if report.backup_file.is_none() {
            report.backup_file = Some(backup(conn, path)?);
        }
        let tx = conn.transaction()?;
        {
            let mut update = tx.prepare_cached("UPDATE action_events SET summary_json=json_remove(summary_json,'$.output') WHERE rowid=?1")?;
            for id in &ids {
                ensure!(update.execute([id])? == 1, "unexpected audit update count");
            }
        }
        tx.commit()?;
        report.updated_events += ids.len() as u64;
    }
    if matches!(mode, AuditCleanupMode::Apply { vacuum: true })
        && conn.query_row("PRAGMA freelist_count", [], |r| r.get::<_, i64>(0))? > 0
    {
        if report.backup_file.is_none() {
            report.backup_file = Some(backup(conn, path)?);
        }
        conn.execute_batch("VACUUM")
            .context("summary cleanup committed, VACUUM failed")?;
        report.vacuumed = true;
    }
    if apply {
        quick_check(conn)?;
        let busy: i64 = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
        ensure!(busy == 0, "checkpoint busy after maintenance");
    }
    Ok(())
}

#[cfg(test)]
mod tests;
