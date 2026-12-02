//! Required execution evidence is narrower than proof of current source.
use super::*;
use webcodex_core::project_validation::{ProjectValidationAction, ProjectValidationAdapter};
use webcodex_core::validation_source::{ObservedMutationFence, ValidationFreshness};

/// Satisfaction of a required execution-evidence condition, not source freshness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequiredValidationStatus {
    Satisfied,
    Missing,
    Unavailable,
    Stale,
    UnknownFence,
    Failed,
    InsufficientTestCount,
}

fn event_project(event: &SessionEvent) -> Option<&str> {
    event
        .resolved_project
        .as_deref()
        .or(event.project.as_deref())
}

// These are the canonical typed ProjectValidate request audit fields. Their
// presence proves selection; missing legacy metadata is not the default.
fn default_target(
    start: &SessionEvent,
    project: &str,
    session: &str,
    adapter: &str,
    action: &str,
) -> bool {
    if start.kind != "tool_call_started"
        || start.tool_name != "project_validate"
        || start.session_id != session
        || event_project(start) != Some(project)
    {
        return false;
    }
    start.input_summary.as_ref().is_some_and(|input| {
        input.get("action").and_then(Value::as_str) == Some(action)
            && input.get("adapter").and_then(Value::as_str) == Some(adapter)
            && input
                .get("cwd")
                .is_some_and(|cwd| cwd.is_null() || cwd.as_str() == Some("."))
            && input.get("packages_present").and_then(Value::as_bool) == Some(false)
            && input.get("package_count").and_then(Value::as_u64) == Some(0)
            && input.get("all_packages").and_then(Value::as_bool) == Some(false)
            && input.get("filter_present").and_then(Value::as_bool) == Some(false)
    })
}

fn same_invocation(left: &SessionEvent, right: &SessionEvent) -> bool {
    left.event_id == right.event_id
        || left
            .logical_invocation_id
            .as_deref()
            .is_some_and(|id| !id.is_empty() && right.logical_invocation_id.as_deref() == Some(id))
}

/// Inspect canonical ledger records before display truncation or historical
/// successes are masked in the current-source summary. Require an exact
/// current-attempt call/terminal record, not a model report or generic shell.
pub fn required_project_validation_evidence(
    summary: &SessionSummary,
    adapter: ProjectValidationAdapter,
    action: ProjectValidationAction,
    min_tests: Option<u64>,
) -> RequiredValidationStatus {
    let attempt = current_attempt_event_view(summary);
    required_project_validation_evidence_at(
        summary,
        attempt.complete.then_some(attempt.attempt_start),
        adapter,
        action,
        min_tests,
    )
}

/// Evaluate the store's revision-fenced bounded suffix without treating
/// display truncation as evidence loss or claiming full attempt completeness.
pub fn required_project_validation_evidence_from_retained(
    evidence: &webcodex_workflow_session::RetainedAttemptEvidence,
    adapter: ProjectValidationAdapter,
    action: ProjectValidationAction,
    min_tests: Option<u64>,
) -> RequiredValidationStatus {
    required_project_validation_evidence_at(
        evidence.summary(),
        evidence.attempt_start(),
        adapter,
        action,
        min_tests,
    )
}

fn required_project_validation_evidence_at(
    summary: &SessionSummary,
    attempt_start: Option<usize>,
    adapter: ProjectValidationAdapter,
    action: ProjectValidationAction,
    min_tests: Option<u64>,
) -> RequiredValidationStatus {
    use RequiredValidationStatus as Status;
    let Some(project) = summary.project.as_deref() else {
        return Status::Unavailable;
    };
    let adapter = match adapter {
        ProjectValidationAdapter::Rust => "rust",
        ProjectValidationAdapter::Go => "go",
        ProjectValidationAdapter::Python => "python",
        ProjectValidationAdapter::Node => "node",
        ProjectValidationAdapter::Auto => return Status::Unavailable,
    };
    let action_name = match (action, min_tests) {
        (ProjectValidationAction::Check, None) => "check",
        (ProjectValidationAction::Test, Some(1..=1_000_000)) => "test",
        _ => return Status::Unavailable,
    };
    let Some(attempt_start) = attempt_start else {
        return Status::Unavailable;
    };
    if summary.unclosed_mutating_call {
        return Status::Unavailable;
    }
    let latest_change = latest_material_workspace_change(summary, attempt_start);
    let Some((latest_index, latest)) = summary
        .events
        .iter()
        .enumerate()
        .skip(attempt_start)
        .filter(|(_, start)| {
            default_target(start, project, &summary.session_id, adapter, action_name)
        })
        .next_back()
    else {
        return Status::Missing;
    };
    if latest_change.is_some_and(|change| latest_index <= change) {
        return Status::Stale;
    }
    // Same-call or same logical invocation correlation handles recorder/business
    // duplicates and the existing exact durable Job acceptance/terminal join.
    let records = extract_validation_event_records(&summary.events);
    let Some((start_index, record)) = records
        .iter()
        .filter_map(|record| {
            let start_index = authoritative_validation_start_event_index(&summary.events, record)?;
            let start = &summary.events[start_index];
            (default_target(start, project, &summary.session_id, adapter, action_name)
                && same_invocation(start, latest))
            .then_some((start_index, record))
        })
        .max_by_key(|(index, _)| *index)
    else {
        return Status::Unavailable;
    };
    if start_index < attempt_start {
        return Status::Unavailable;
    }
    if latest_change.is_some_and(|change| start_index <= change) {
        return Status::Stale;
    }
    let Some(source) = summary
        .events
        .iter()
        .find(|source| source.event_id == record.source_event_id)
    else {
        return Status::Unavailable;
    };
    let event = &record.event;
    if source.session_id != summary.session_id
        || event_project(source) != Some(project)
        || event.project.as_deref() != Some(project)
        || event.tool_name != "project_validate"
        || event.validation_kind != action_name
        || !is_structured_validation_target_identity(&event.identity)
        || !source
            .validation_output_summary
            .as_ref()
            .is_some_and(|output| {
                output.get("backend").and_then(Value::as_str) == Some(adapter)
                    && output.get("action").and_then(Value::as_str) == Some(action_name)
                    && output.get("cwd").and_then(Value::as_str) == Some(".")
            })
    {
        return Status::Unavailable;
    }
    if event.source_state.freshness == ValidationFreshness::Stale
        || event.source_state.observed_mutation_fence == ObservedMutationFence::Crossed
    {
        return Status::Stale;
    }
    if !event.validation_passed
        || event.exit_code != Some(0)
        || event.execution_state != "completed"
        || source.expected_failure == Some(true)
        || source.result_expectation.is_some()
        || !source.accepted_exit_codes.is_empty()
        || event.no_run == Some(true)
    {
        return Status::Failed;
    }
    if let Some(minimum) = min_tests {
        if event.tests_run_count.is_none_or(|count| count < minimum)
            || event.zero_tests_run != Some(false)
        {
            return Status::InsufficientTestCount;
        }
    }
    if !event.success || !validation_event_is_proven_success(event) {
        return Status::Failed;
    }
    if event.source_state.observed_mutation_fence != ObservedMutationFence::Uncrossed
        || !event
            .source_state
            .start_fence
            .as_ref()
            .is_some_and(|fence| fence.is_valid() && fence.quiescent)
    {
        return Status::UnknownFence;
    }
    Status::Satisfied
}
