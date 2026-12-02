//! Durable admission barrier for an exact consumed Endpoint Attempt.
//!
//! This is an internal store primitive, not a model-callable lock or a
//! substitute for canonical Project authorization. The future execution
//! adapter must reserve before dispatch, and settle only from authoritative
//! not-started / terminal effect evidence. A timeout or dropped future is
//! not terminal evidence. Unresolved pins deliberately survive restart.
use super::{
    load_endpoint_execution_for_attempt, load_owned_task, require_current_attempt, AgentWakeState,
    AttemptAuthority, Database,
};
use crate::store_primitives::{
    new_proof, now_unix_ms, store_error, CommunicationPrincipal, CommunicationStoreError,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};

/// Opaque server-created capability. Never serialize or expose it to tools.
/// Dropping the value does not settle the persisted effect.
#[must_use = "an admitted operation must be settled only after authoritative outcome evidence"]
pub struct AgentTaskOperationPin {
    task_id: String,
    attempt_id: String,
    generation: i64,
    pin_id: String,
}

/// Identity allocated by the canonical Runner admission path before enqueue.
pub struct AgentTaskOperationJob<'a> {
    pub job_id: &'a str,
    pub request_id: &'a str,
    pub client_id: &'a str,
    pub runner_instance_id: &'a str,
    pub kind: &'a str,
}

pub struct AgentTaskEditRequest<'a> {
    pub request_id: &'a str,
    pub client_id: &'a str,
    pub runner_instance_id: &'a str,
    pub partition: &'a str,
    pub expected_json: &'a str,
}

fn unresolved_error() -> CommunicationStoreError {
    CommunicationStoreError::new(
        "agent_task_operation_unresolved",
        "An admitted Project operation has unresolved effects; reconcile it before replacement or completion",
    )
}

pub(super) fn has_unresolved_operation(
    conn: &Connection,
    task_id: &str,
) -> Result<bool, CommunicationStoreError> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM wc_agent_task_operation_pins WHERE task_id = ?1)",
        [task_id],
        |row| row.get(0),
    )
    .map_err(store_error)
}

pub(super) fn require_no_unresolved_operation(
    conn: &Connection,
    task_id: &str,
) -> Result<(), CommunicationStoreError> {
    if has_unresolved_operation(conn, task_id)? {
        return Err(unresolved_error());
    }
    Ok(())
}

impl Database {
    /// Internal post-authorization admission query. It never exposes the
    /// owning Task or grants Project access. Expiry/Handoff cannot remove
    /// protection; only the existing Task terminal state releases enrollment.
    pub fn project_requires_agent_task_scope(
        &self,
        project_id: &str,
    ) -> Result<bool, CommunicationStoreError> {
        let conn = self.lock_connection(crate::StoreDomain::AgentTask);
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM wc_agent_task_scoped_projects s
                JOIN wc_agent_tasks t ON t.task_id = s.task_id
                WHERE s.project_id = ?1 AND t.state IN ('ready','active'))
             OR EXISTS(SELECT 1 FROM wc_agent_task_operation_pins WHERE project_id = ?1)",
            [project_id],
            |row| row.get(0),
        )
        .map_err(store_error)
    }

    /// Atomically validate the exact immutable Attempt reference against
    /// current ownership and consumed Wake, then reserve a single Project
    /// operation. The caller must independently resolve and authorize the
    /// canonical Project. Neither a reference nor a pin grants Project access.
    /// No automatic retry: an existing pin represents unresolved effects.
    pub fn reserve_agent_task_operation(
        &self,
        principal: &CommunicationPrincipal,
        attempt_ref_index: u64,
        authorized_project_id: &str,
    ) -> Result<AgentTaskOperationPin, CommunicationStoreError> {
        self.reserve_agent_task_operation_inner(
            principal,
            attempt_ref_index,
            authorized_project_id,
            None,
            None,
        )
    }

    /// Direct transactional edits require an already enrolled Project.
    /// A synchronous reply can settle the pin; a lost reply cannot.
    pub fn reserve_agent_task_edit_operation(
        &self,
        principal: &CommunicationPrincipal,
        selector: u64,
        project: &str,
        request: AgentTaskEditRequest<'_>,
    ) -> Result<AgentTaskOperationPin, CommunicationStoreError> {
        if request.expected_json.len() > 1024 * 1024
            || request.partition.len() > 1024
            || [
                request.request_id,
                request.client_id,
                request.runner_instance_id,
            ]
            .iter()
            .any(|s| s.is_empty() || s.len() > 128 || s.contains('\0'))
        {
            return Err(CommunicationStoreError::new(
                "invalid_edit_receipt_binding",
                "Invalid edit request binding",
            ));
        }
        self.reserve_agent_task_operation_inner(principal, selector, project, None, Some(request))
    }

    /// The exact Job identity and pin are committed in the same transaction
    /// before the Runner can observe the request. No caller-provided Job ID.
    pub fn reserve_agent_task_job_operation(
        &self,
        principal: &CommunicationPrincipal,
        attempt_ref_index: u64,
        authorized_project_id: &str,
        job: AgentTaskOperationJob<'_>,
    ) -> Result<AgentTaskOperationPin, CommunicationStoreError> {
        if [
            job.job_id,
            job.request_id,
            job.client_id,
            job.runner_instance_id,
            job.kind,
        ]
        .iter()
        .any(|s| s.is_empty() || s.len() > 128 || s.contains('\0'))
            || !matches!(job.kind, "shell" | "run_process" | "run_script")
        {
            return Err(CommunicationStoreError::new(
                "invalid_agent_task_operation_job",
                "Invalid canonical non-detached execution Job identity",
            ));
        }
        self.reserve_agent_task_operation_inner(
            principal,
            attempt_ref_index,
            authorized_project_id,
            Some(job),
            None,
        )
    }

    fn reserve_agent_task_operation_inner(
        &self,
        principal: &CommunicationPrincipal,
        attempt_ref_index: u64,
        authorized_project_id: &str,
        job: Option<AgentTaskOperationJob<'_>>,
        edit: Option<AgentTaskEditRequest<'_>>,
    ) -> Result<AgentTaskOperationPin, CommunicationStoreError> {
        // The immutable reference cannot retarget between lookup and validation.
        let record = self
            .lookup_agent_task_attempt_reference(principal, attempt_ref_index)?
            .ok_or_else(|| {
                CommunicationStoreError::new(
                    "unknown_agent_task_attempt_ref",
                    "Attempt reference is not owned by this caller",
                )
            })?;
        let authority = AttemptAuthority::validated(
            principal,
            &record.task_id,
            &record.attempt_id,
            &record.assignee_agent_id,
            &record.attempt_fence,
            record.attempt_controller_generation,
        )?;
        let mut conn = self.lock_connection(crate::StoreDomain::AgentTask);
        let transaction = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(store_error)?;
        let now = now_unix_ms();
        let task = load_owned_task(&transaction, principal, &record.task_id, now)?;
        require_current_attempt(&transaction, &task, authority, now)?;
        if task.referenced_project_id.as_deref() != Some(authorized_project_id) {
            return Err(CommunicationStoreError::new(
                "agent_task_project_mismatch",
                "Authorized Project differs from Attempt Project",
            ));
        }
        if !load_endpoint_execution_for_attempt(&transaction, &record.task_id, &record.attempt_id)?
            .is_some_and(|execution| execution.wake_state == AgentWakeState::Consumed)
        {
            return Err(CommunicationStoreError::new(
                "agent_task_operation_not_consumed",
                "Project operation requires a consumed Endpoint Attempt",
            ));
        }
        require_no_unresolved_operation(&transaction, &record.task_id)?;
        let enrollment: Option<String> = transaction
            .query_row(
                "SELECT s.task_id FROM wc_agent_task_scoped_projects s
             JOIN wc_agent_tasks t ON t.task_id = s.task_id
             WHERE s.project_id = ?1 AND t.state IN ('ready','active')",
                [authorized_project_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(store_error)?;
        if enrollment
            .as_deref()
            .is_some_and(|task| task != record.task_id)
        {
            return Err(CommunicationStoreError::new(
                "agent_task_project_scope_conflict",
                "Project is enrolled to a different nonterminal Task",
            ));
        }
        if edit.is_some() && enrollment.as_deref() != Some(record.task_id.as_str()) {
            return Err(CommunicationStoreError::new(
                "agent_task_project_scope_required",
                "Direct scoped Edit requires prior receipt-backed Job enrollment",
            ));
        }
        let occupied = transaction
            .query_row(
                "SELECT task_id FROM wc_agent_task_operation_pins WHERE project_id = ?1",
                [authorized_project_id],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(store_error)?;
        if occupied.is_some() {
            return Err(CommunicationStoreError::new(
                "agent_task_project_operation_unresolved",
                "Another admitted operation on this Project is unresolved",
            ));
        }
        let pin_id = new_proof("wc_agent_operation_pin_");
        transaction
            .execute(
                "INSERT INTO wc_agent_task_operation_pins
             (task_id, attempt_id, controller_generation, project_id, pin_id, created_at_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    record.task_id,
                    record.attempt_id,
                    record.attempt_controller_generation,
                    authorized_project_id,
                    pin_id,
                    now
                ],
            )
            .map_err(store_error)?;
        if let Some(job) = job {
            transaction
                .execute(
                    "INSERT INTO wc_agent_task_scoped_projects (project_id, task_id)
                 VALUES (?1, ?2) ON CONFLICT(project_id) DO UPDATE SET task_id = excluded.task_id",
                    params![authorized_project_id, record.task_id],
                )
                .map_err(store_error)?;
            transaction
                .execute(
                    "INSERT INTO wc_agent_task_operation_jobs
                 (pin_id, job_id, request_id, client_id, runner_instance_id, kind)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        pin_id,
                        job.job_id,
                        job.request_id,
                        job.client_id,
                        job.runner_instance_id,
                        job.kind
                    ],
                )
                .map_err(store_error)?;
        }
        if let Some(edit) = edit {
            transaction
                .execute(
                    "DELETE FROM wc_agent_task_edit_receipts WHERE pin_id IS NULL
                AND (received_at_ms IS NULL OR received_at_ms < ?1)",
                    [now.saturating_sub(86_400_000)],
                )
                .map_err(store_error)?;
            transaction
                .execute(
                    "INSERT INTO wc_agent_task_edit_receipts
                (request_id,pin_id,project_id,client_id,runner_instance_id,partition,expected_json)
                VALUES (?1,?2,?3,?4,?5,?6,?7)",
                    params![
                        edit.request_id,
                        pin_id,
                        authorized_project_id,
                        edit.client_id,
                        edit.runner_instance_id,
                        edit.partition,
                        edit.expected_json
                    ],
                )
                .map_err(store_error)?;
        }
        transaction.commit().map_err(store_error)?;
        Ok(AgentTaskOperationPin {
            task_id: record.task_id,
            attempt_id: record.attempt_id,
            generation: record.attempt_controller_generation,
            pin_id,
        })
    }

    /// Settle only from the trusted execution adapter after it establishes
    /// that this exact operation never started or is terminal. In particular,
    /// a returned asynchronous Job handle does not authorize settlement.
    /// A stale receipt cannot delete a newer pin. Controller rotation or lease
    /// expiry does not prevent settlement of the original admitted effect.
    pub fn settle_verified_agent_task_operation(
        &self,
        pin: &AgentTaskOperationPin,
    ) -> Result<bool, CommunicationStoreError> {
        let conn = self.lock_connection(crate::StoreDomain::AgentTask);
        let changed = conn
            .execute(
                "DELETE FROM wc_agent_task_operation_pins
             WHERE task_id = ?1 AND attempt_id = ?2 AND controller_generation = ?3 AND pin_id = ?4",
                params![pin.task_id, pin.attempt_id, pin.generation, pin.pin_id],
            )
            .map_err(store_error)?;
        Ok(changed == 1)
    }
}

impl Database {
    /// Mark delivery intent before the registry hands the request to transport.
    /// This is not proof of actual execution.
    pub fn mark_agent_task_edit_dispatch(
        &self,
        request_id: &str,
        client_id: &str,
        instance: &str,
        partition: &str,
    ) -> anyhow::Result<()> {
        let conn = self.lock_connection(crate::StoreDomain::AgentTask);
        let row: Option<(Option<String>, String, String, String, i64)> = conn
            .query_row(
                "SELECT pin_id,client_id,runner_instance_id,partition,dispatch_intent
             FROM wc_agent_task_edit_receipts WHERE request_id=?1",
                [request_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        anyhow::ensure!(row.is_some(),"Scoped Edit dispatch binding missing");
        if let Some((pin, c, i, p, intent)) = row {
            anyhow::ensure!(
                pin.is_some() && c == client_id && i == instance && p == partition && intent == 0,
                "Scoped Edit dispatch binding is stale"
            );
            conn.execute(
                "UPDATE wc_agent_task_edit_receipts SET dispatch_intent=1 WHERE request_id=?1",
                [request_id],
            )?;
        }
        Ok(())
    }

    /// Accept a receipt only for the exact admitted request and authenticated
    /// active Runner partition. The trusted adapter supplies the existing edit
    /// result validator; it is not model-controlled.
    pub fn reconcile_agent_task_edit_result(
        &self,
        payload: &webcodex_core::runner_protocol::RunnerResultPayload,
        partition: &str,
        validate: impl FnOnce(&str, &str) -> bool,
    ) -> anyhow::Result<bool> {
        let body = &payload.result;
        let mut conn = self.lock_connection(crate::StoreDomain::AgentTask);
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row: Option<(Option<String>,String,String,String,String,String,i64,Option<String>)> = tx.query_row(
            "SELECT pin_id,project_id,client_id,runner_instance_id,partition,expected_json,dispatch_intent,result_digest
             FROM wc_agent_task_edit_receipts WHERE request_id=?1",[&body.request_id],
            |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?)),
        ).optional()?;
        let Some((pin, project, c, i, p, expected, dispatched, previous)) = row else {
            return Ok(false);
        };
        anyhow::ensure!(
            c == body.client_id
                && i == body.runner_instance_id
                && p == partition
                && dispatched == 1,
            "Scoped Edit result binding mismatch"
        );
        let digest = crate::store_primitives::digest_json("scoped-edit-result-v1", payload)?;
        if let Some(previous) = previous {
            anyhow::ensure!(previous == digest, "Conflicting scoped Edit receipt replay");
            return Ok(true);
        }
        let Some(pin) = pin else {
            anyhow::bail!("Scoped Edit reservation retired without a receipt");
        };
        let conclusive = validate(&project, &expected);
        tx.execute("UPDATE wc_agent_task_edit_receipts SET result_digest=?2,conclusive=?3,received_at_ms=?4,
            expected_json='' WHERE request_id=?1",params![body.request_id,digest,conclusive,now_unix_ms()])?;
        if conclusive {
            tx.execute(
                "DELETE FROM wc_agent_task_operation_pins WHERE pin_id=?1",
                [pin],
            )?;
        }
        tx.commit()?;
        Ok(true)
    }
}
