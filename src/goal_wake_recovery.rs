//! Shared recovery boundary for the periodic watchdog and exact Host reconnect.
use crate::{agent_wake::AgentContinuationController, Database, RunnerRegistry};
use webcodex_store::{ExecutionProgressObservation, ExecutionProgressState};

pub(crate) async fn recover_expired_attempt(
    _db: &Database,
    registry: &RunnerRegistry,
    controller: Option<&AgentContinuationController>,
    row: &ExecutionProgressObservation,
) -> bool {
    let consumed=row.state==ExecutionProgressState::ConsumedAttemptExpired
        && row.wake_consumed_at_ms.is_some();
    if !consumed && (!matches!(row.state,
        ExecutionProgressState::AttemptExpired | ExecutionProgressState::UnconsumedRecoveryExhausted)
        || row.wake_consumed_at_ms.is_some()) {
        return false;
    }
    let Some(project) = row.project_id.as_deref() else {
        return false;
    };
    let Some(controller) = controller else {
        return false;
    };
    let decide=|quiescent: bool| -> Result<Option<String>, webcodex_store::CommunicationStoreError> {
        if !quiescent {return Ok(None);}
        controller.recover_goal_with_live_carrier(row,chrono::Utc::now().timestamp_millis())
    };
    let recovery=if consumed {
        registry.with_goal_consumed_recovery_quiescence(project,decide).await
    } else {
        registry.with_goal_project_quiescence(None,project,decide).await
    };
    match recovery {
        Ok(Some(agent)) => {
            tracing::info!(goal_id=%row.goal_id, task_id=%row.task_id, "Requeued expired Goal Attempt");
            controller.schedule_agent(&agent);
            true
        }
        Ok(None) => false,
        Err(error) => {
            tracing::warn!("Goal Wake recovery rejected: {error}");
            false
        }
    }
}
