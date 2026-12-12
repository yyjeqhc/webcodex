//! Server-side observation of Task Wake and execution progress.
//! Workflow audit links are correlation, not Attempt execution authority.
//! Missing evidence is not proof of inactivity and never authorizes takeover.

use super::Database;
use rusqlite::params;
use serde::Serialize;

pub const EXECUTION_PROGRESS_SWEEP_INTERVAL_SECS: u64 = 5;
// Stop automatic replacement after three consecutive expired, never-consumed
// attempts (the original plus two retries). A successful consume breaks the
// streak. Explicit owner-directed task starts remain available.
const MAX_CONSECUTIVE_UNCONSUMED_ATTEMPTS: i64 = 3;
// A consumed turn that repeatedly expires without yielding is not an unlimited
// retry entitlement. Count retained history; successful handoff breaks the streak.
const MAX_CONSECUTIVE_CONSUMED_EXPIRIES: i64 = 3;
const START_TIMEOUT_MS: i64 = 90_000;
const EXECUTION_QUIET_MS: i64 = 180_000;
const CHECKPOINT_WARNING_MS: i64 = 600_000;
const PAGE_SIZE: usize = 32;
const AUDIT_LIMIT: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionProgressState {
    AwaitingHost,
    WakeUnconsumed,
    UnconsumedRecoveryExhausted,
    ConsumedRecoveryExhausted,
    ProjectAdmissionBlocked,
    AttemptExpired,
    ConsumedAttemptExpired,
    AwaitingEvidence,
    NoObservedStart,
    RecentExecutionEvidence,
    NoRecentExecutionEvidence,
    CheckpointOverdue,
    EvidenceCoverageUnknown,
    ActiveProjectJobs,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExecutionProgressObservation {
    pub goal_id: String,
    pub task_id: String,
    pub attempt_id: String,
    pub attempt_controller_generation: i64,
    #[serde(skip)]
    pub assignee_agent_id: String,
    #[serde(skip)]
    pub project_id: Option<String>,
    pub wake_consumed_at_ms: Option<i64>,
    pub lease_expires_at_ms: i64,
    pub last_correlated_execution_at_ms: Option<i64>,
    pub checkpoint_at_ms: Option<i64>,
    pub audit_coverage_partial: bool,
    pub state: ExecutionProgressState,
}

#[derive(Debug, Default)]
pub struct ExecutionProgressPage {
    pub observations: Vec<ExecutionProgressObservation>,
    pub next_cursor: Option<(String, String)>,
}

// Deliberately narrower than window_meaningful. An accepted execution call
// is only activity evidence, not proof of changed files, a terminal Job or
// productive progress. No status, heartbeat, discovery or checkpoint RPC here.
fn execution_operation(operation: &str) -> bool {
    matches!(
        operation,
        "run_shell"
            | "run_process"
            | "run_script"
            | "edit_project_files"
            | "project_build"
            | "project_validate"
            | "cargo_test"
            | "project_format"
    )
}

fn classify(
    now: i64,
    consumed: i64,
    last: Option<i64>,
    checkpoint: Option<i64>,
    partial: bool,
) -> ExecutionProgressState {
    use ExecutionProgressState::*;
    if partial && last.is_none() {
        return EvidenceCoverageUnknown;
    }
    if now.saturating_sub(checkpoint.filter(|at| *at >= consumed).unwrap_or(consumed))
        >= CHECKPOINT_WARNING_MS
    {
        return CheckpointOverdue;
    }
    match last {
        Some(at) if now.saturating_sub(at) >= EXECUTION_QUIET_MS => NoRecentExecutionEvidence,
        Some(_) => RecentExecutionEvidence,
        None if now.saturating_sub(consumed) >= START_TIMEOUT_MS => NoObservedStart,
        None => AwaitingEvidence,
    }
}

impl ExecutionProgressObservation {
    /// An active Project Job is not Attempt-specific proof, but must suppress
    /// any idle alert; absence of a Job still never authorizes recovery.
    pub fn state_with_active_project_jobs(&self, active: usize) -> ExecutionProgressState {
        if active > 0 {
            ExecutionProgressState::ActiveProjectJobs
        } else {
            self.state
        }
    }
}

/// Derive the retry budget from the retained Task Attempt/Wake history. No
/// mutable counter or process-local cache can be reset by a Server restart.
/// Only the latest bounded suffix matters; a consumed or separately executed
/// predecessor breaks the streak. The caller independently checks expiry and
/// current ownership in its read snapshot or recovery writer transaction.
pub(crate) fn unconsumed_recovery_budget_exhausted(
    conn: &rusqlite::Connection,
    task_id: &str,
    now: i64,
) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT COUNT(*) = ?3 FROM (
             SELECT attempt_id, state, lease_expires_at_unix_ms
             FROM wc_agent_task_attempts
             WHERE task_id = ?1
             ORDER BY attempt_number DESC LIMIT ?3
         ) recent
         WHERE (recent.state = 'expired'
                OR (recent.state = 'active' AND recent.lease_expires_at_unix_ms <= ?2))
           AND NOT EXISTS (
               SELECT 1 FROM wc_agent_wakes w
               WHERE w.source_task_attempt_id = recent.attempt_id
                 AND (w.consumed_at_unix_ms IS NOT NULL OR EXISTS (
                     SELECT 1 FROM wc_agent_wake_attempts wa
                     WHERE wa.wake_id = w.wake_id AND wa.consumed_at_unix_ms IS NOT NULL)))
           AND NOT EXISTS (
               SELECT 1 FROM wc_agent_task_coding_runs r WHERE r.attempt_id = recent.attempt_id)",
        params![task_id, now, MAX_CONSECUTIVE_UNCONSUMED_ATTEMPTS],
        |row| row.get(0),
    )
}

/// Restrict automatic recovery only. A consumed receipt is evidence of takeover,
/// not evidence that the model completed or that its side effects are replayable.
pub(crate) fn consumed_recovery_budget_exhausted(
    conn: &rusqlite::Connection,
    task_id: &str,
    now: i64,
) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT COUNT(*) = ?3 FROM (
             SELECT attempt_id, state, lease_expires_at_unix_ms, terminal_reason
             FROM wc_agent_task_attempts
             WHERE task_id = ?1
             ORDER BY attempt_number DESC LIMIT ?3
         ) recent
         WHERE (recent.state = 'expired'
                OR (recent.state = 'active' AND recent.lease_expires_at_unix_ms <= ?2))
           AND COALESCE(recent.terminal_reason, '') != 'voluntary_handoff'
           AND EXISTS (
               SELECT 1 FROM wc_agent_wakes w
               WHERE w.source_task_attempt_id = recent.attempt_id
                 AND w.consumed_at_unix_ms IS NOT NULL)
           AND NOT EXISTS (
               SELECT 1 FROM wc_agent_task_coding_runs r WHERE r.attempt_id = recent.attempt_id)",
        params![task_id, now, MAX_CONSECUTIVE_CONSUMED_EXPIRIES],
        |row| row.get(0),
    )
}

impl Database {
    /// Bounded keyset page over Endpoint Attempts and expired unbound Attempts of active
    /// Goals. Only durable owner/controller/Task joins are used. The scanner
    /// neither creates a Wake nor changes any execution lease.
    pub fn execution_progress_page(
        &self,
        now: i64,
        cursor: Option<(&str, &str)>,
    ) -> anyhow::Result<ExecutionProgressPage> {
        self.execution_progress_page_filtered(now, cursor, None, None, None)
    }

    /// Exact owned Goal projection, separately authorized by the Runtime
    /// for its correlated Workflow Session and Project before presentation.
    pub fn goal_execution_progress(
        &self,
        principal: &crate::CommunicationPrincipal,
        goal_id: &str,
        now: i64,
    ) -> anyhow::Result<Option<ExecutionProgressObservation>> {
        let page = self.execution_progress_page_filtered(now, None, Some(principal), Some(goal_id), None)?;
        // Never guess which of multiple live Attempts represents the Goal.
        if page.observations.len() != 1 || page.next_cursor.is_some() {
            return Ok(None);
        }
        Ok(page.observations.into_iter().next())
    }

    /// Reconnect fast path: one bounded page of expired, never-consumed
    /// controller Attempts owned by the exact authenticated Agent principal.
    /// Recovery still requires the canonical transaction and Runner fence.
    pub fn reconnect_goal_recovery_candidates(
        &self,
        principal: &crate::CommunicationPrincipal,
        agent_id: &str,
        now: i64,
    ) -> anyhow::Result<ExecutionProgressPage> {
        self.execution_progress_page_filtered(now, None, Some(principal), None, Some(agent_id))
    }

    fn execution_progress_page_filtered(
        &self,
        now: i64,
        cursor: Option<(&str, &str)>,
        owner: Option<&crate::CommunicationPrincipal>,
        exact_goal: Option<&str>,
        reconnect_agent: Option<&str>,
    ) -> anyhow::Result<ExecutionProgressPage> {
        let mut reader = self.lock_history_connection(crate::StoreDomain::Goal)?;
        let conn = reader.transaction()?;
        let (goal_cursor, task_cursor) = cursor.unwrap_or(("", ""));
        let (owner_kind, owner_digest) = owner
            .map(|principal| (Some(principal.kind.as_str()), Some(principal.digest.as_str())))
            .unwrap_or((None, None));
        let mut statement = conn.prepare(
            "SELECT g.goal_id, t.task_id, a.attempt_id, a.attempt_controller_generation,
                    w.consumed_at_unix_ms, a.lease_expires_at_unix_ms,
                    json_extract(g.plan_json, '$.checkpoint_at_unix_ms'),
                    t.referenced_project_id,
                    COALESCE(w.created_at_unix_ms, a.created_at_unix_ms),
                    COALESCE(w.state, 'unbound'),
                    a.state,
                    EXISTS (SELECT 1 FROM wc_goal_correlations s
                     WHERE s.goal_id = g.goal_id AND s.kind = 'workflow_session'),
                    t.assignee_agent_id,
                    EXISTS (SELECT 1 FROM wc_goal_task_admission_conflicts_v2 b
                      WHERE b.task_id=t.task_id AND b.lease_expires_at_unix_ms>?1)
             FROM wc_goals g
             JOIN wc_goal_correlations c ON c.goal_id = g.goal_id AND c.kind = 'agent_task'
             JOIN wc_agent_tasks t ON t.task_id = c.reference_id
                 AND t.owner_principal_kind = g.owner_principal_kind
                 AND t.owner_principal_digest = g.owner_principal_digest
                 AND g.controller_agent_id IS NOT NULL
             JOIN wc_agent_task_attempts a ON a.attempt_id = t.latest_attempt_id
                 AND a.task_id = t.task_id AND a.assignee_agent_id = t.assignee_agent_id
             LEFT JOIN wc_agent_task_endpoint_executions x ON x.task_id = t.task_id AND x.attempt_id = a.attempt_id
             LEFT JOIN wc_agent_wakes w ON w.wake_id = x.wake_id
                 AND w.source_task_id = t.task_id AND w.source_task_attempt_id = a.attempt_id
                 AND w.target_agent_id = a.assignee_agent_id
             WHERE g.lifecycle = 'active' AND t.state IN ('active','ready') AND a.state IN ('active','expired')
               AND ((w.wake_id IS NOT NULL AND w.created_at_unix_ms <= ?1)
                    OR (x.attempt_id IS NULL AND a.lease_expires_at_unix_ms <= ?1
                        AND NOT EXISTS (SELECT 1 FROM wc_agent_task_coding_runs r WHERE r.attempt_id=a.attempt_id)
                        AND NOT EXISTS (SELECT 1 FROM wc_agent_wakes other WHERE other.source_task_attempt_id=a.attempt_id)))
               AND (w.consumed_at_unix_ms IS NULL OR w.consumed_at_unix_ms <= ?1)
               AND (g.goal_id > ?2 OR (g.goal_id = ?2 AND t.task_id > ?3))
               AND (?5 IS NULL OR g.goal_id = ?5)
               AND (?6 IS NULL OR (g.owner_principal_kind = ?6 AND g.owner_principal_digest = ?7))
               AND (?8 IS NULL OR (t.assignee_agent_id = ?8
                    AND a.lease_expires_at_unix_ms <= ?1
                    AND (w.consumed_at_unix_ms IS NULL OR EXISTS (
                        SELECT 1 FROM wc_goal_task_project_fences f WHERE f.task_id=t.task_id))))
             ORDER BY g.goal_id, t.task_id LIMIT ?4")?;
        let candidates = statement
            .query_map(
                params![
                    now,
                    goal_cursor,
                    task_cursor,
                    (PAGE_SIZE + 1) as i64,
                    exact_goal,
                    owner_kind,
                    owner_digest,
                    reconnect_agent
                ],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, Option<i64>>(4)?,
                        row.get::<_, i64>(5)?,
                        row.get::<_, Option<i64>>(6)?,
                        row.get::<_, Option<String>>(7)?,
                        row.get::<_, i64>(8)?,
                        row.get::<_, String>(9)?,
                        row.get::<_, String>(10)?,
                        row.get::<_, bool>(11)?,
                        row.get::<_, String>(12)?,
                        row.get::<_, bool>(13)?,
                    ))
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut page = ExecutionProgressPage::default();
        let has_more = candidates.len() > PAGE_SIZE;
        let mut audit = conn.prepare(
            "SELECT e.operation, l.linked_at_ms, e.status
             FROM action_event_workflow_links l JOIN action_events e ON e.event_id = l.event_id
             WHERE l.workflow_session_id IN (SELECT s.reference_id FROM wc_goal_correlations s
                     WHERE s.goal_id = ?1 AND s.kind = 'workflow_session')
               AND l.linked_at_ms >= ?2 AND l.linked_at_ms <= ?5
               AND l.project = ?3 AND e.project = ?3
             ORDER BY l.linked_at_ms DESC LIMIT ?4",
        )?;
        for (
            goal_id,
            task_id,
            attempt_id,
            generation,
            consumed,
            lease,
            checkpoint,
            project,
            wake_created,
            wake_state,
            attempt_state,
            has_session,
            assignee_agent_id,
            admission_blocked,
        ) in candidates.into_iter().take(PAGE_SIZE)
        {
            // A Goal may legitimately span several Workflow Sessions after recovery.
            // These links are diagnostic evidence only, never an Attempt authority fence.
            let (last, partial) = match (project.as_deref(), has_session, consumed) {
                (Some(project), true, Some(consumed)) => {
                    let evidence = audit
                        .query_map(
                            params![goal_id, consumed, project, (AUDIT_LIMIT + 1) as i64, now],
                            |row| {
                                Ok((
                                    row.get::<_, Option<String>>(0)?,
                                    row.get::<_, Option<i64>>(1)?,
                                    row.get::<_, String>(2)?,
                                ))
                            },
                        )?
                        .collect::<rusqlite::Result<Vec<_>>>()?;
                    let partial = evidence.len() > AUDIT_LIMIT;
                    let last = evidence
                        .into_iter()
                        .take(AUDIT_LIMIT)
                        .filter_map(|(operation, ended, status)| {
                            if status == "success"
                                && operation.as_deref().is_some_and(execution_operation)
                            {
                                ended.filter(|at| *at >= consumed && *at <= now)
                            } else {
                                None
                            }
                        })
                        .max();
                    (last, partial)
                }
                _ => (None, true),
            };
            let state = if admission_blocked && (consumed.is_none() || now >= lease || attempt_state == "expired") {
                ExecutionProgressState::ProjectAdmissionBlocked
            } else if now >= lease || attempt_state == "expired" {
                if consumed.is_some() {
                    if consumed_recovery_budget_exhausted(&conn, &task_id, now)? {
                        ExecutionProgressState::ConsumedRecoveryExhausted
                    } else {
                        ExecutionProgressState::ConsumedAttemptExpired
                    }
                } else if unconsumed_recovery_budget_exhausted(&conn, &task_id, now)? {
                    ExecutionProgressState::UnconsumedRecoveryExhausted
                } else {
                    ExecutionProgressState::AttemptExpired
                }
            } else if let Some(consumed) = consumed {
                classify(now, consumed, last, checkpoint, partial)
            } else if wake_state == "retired"
                || now.saturating_sub(wake_created) >= START_TIMEOUT_MS
            {
                ExecutionProgressState::WakeUnconsumed
            } else {
                ExecutionProgressState::AwaitingHost
            };
            page.observations.push(ExecutionProgressObservation {
                goal_id,
                task_id,
                attempt_id,
                attempt_controller_generation: generation,
                assignee_agent_id,
                project_id: project,
                wake_consumed_at_ms: consumed,
                lease_expires_at_ms: lease,
                last_correlated_execution_at_ms: last,
                checkpoint_at_ms: checkpoint,
                audit_coverage_partial: partial,
                state,
            });
        }
        if has_more {
            page.next_cursor = page
                .observations
                .last()
                .map(|row| (row.goal_id.clone(), row.task_id.clone()));
        }
        Ok(page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consumed_recovery_budget_counts_only_consecutive_expired_unhanded_turns() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("
            CREATE TABLE wc_agent_task_attempts (
                task_id TEXT, attempt_id TEXT, attempt_number INTEGER,
                state TEXT, lease_expires_at_unix_ms INTEGER, terminal_reason TEXT
            );
            CREATE TABLE wc_agent_wakes (source_task_attempt_id TEXT, consumed_at_unix_ms INTEGER);
            CREATE TABLE wc_agent_task_coding_runs (attempt_id TEXT);
            INSERT INTO wc_agent_task_attempts VALUES
                ('a','a1',1,'expired',10,NULL),
                ('a','a2',2,'expired',20,NULL),
                ('a','a3',3,'active',30,NULL),
                ('b','b1',1,'expired',10,NULL);
            INSERT INTO wc_agent_wakes VALUES ('a1',1),('a2',11),('a3',21),('b1',1);
        ").unwrap();
        assert!(!consumed_recovery_budget_exhausted(&conn, "a", 29).unwrap());
        assert!(consumed_recovery_budget_exhausted(&conn, "a", 30).unwrap());
        assert!(!consumed_recovery_budget_exhausted(&conn, "b", 30).unwrap());
        conn.execute("UPDATE wc_agent_task_attempts SET terminal_reason='voluntary_handoff' WHERE attempt_id='a2'", []).unwrap();
        assert!(!consumed_recovery_budget_exhausted(&conn, "a", 30).unwrap());
        conn.execute("UPDATE wc_agent_task_attempts SET terminal_reason=NULL WHERE attempt_id='a2'", []).unwrap();
        conn.execute("INSERT INTO wc_agent_task_coding_runs VALUES ('a2')", []).unwrap();
        assert!(!consumed_recovery_budget_exhausted(&conn, "a", 30).unwrap());
    }

    #[test]
    fn diagnostics_heartbeat_and_checkpoint_do_not_count_as_execution() {
        for tool in [
            "get_runtime_status",
            "get_goal",
            "read_agent_task",
            "get_agent_continuation_state",
            "heartbeat_agent_task_attempt",
            "checkpoint_goal",
            "observe_jobs",
            "sync_goal_plan",
        ] {
            assert!(!execution_operation(tool), "{tool}");
        }
        for tool in [
            "edit_project_files",
            "run_shell",
            "project_validate",
            "cargo_test",
        ] {
            assert!(execution_operation(tool), "{tool}");
        }
        assert_eq!(
            classify(89_999, 0, None, None, false),
            ExecutionProgressState::AwaitingEvidence
        );
        assert_eq!(
            classify(90_000, 0, None, Some(89_999), false),
            ExecutionProgressState::NoObservedStart
        );
        assert_eq!(
            classify(100_000, 0, Some(99_000), None, false),
            ExecutionProgressState::RecentExecutionEvidence
        );
        assert_eq!(
            classify(300_000, 0, Some(100_000), None, false),
            ExecutionProgressState::NoRecentExecutionEvidence
        );
        assert_eq!(
            classify(600_000, 0, Some(599_000), None, false),
            ExecutionProgressState::CheckpointOverdue
        );
        assert_eq!(
            classify(900_000, 0, None, None, true),
            ExecutionProgressState::EvidenceCoverageUnknown
        );
    }
}
