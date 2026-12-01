//! Ledger-derived validation event summaries.
//!
//! This module deliberately records facts already present in the session
//! ledger. It does not expose stdout/stderr, infer root causes, or change tool
//! execution behavior. Diagnostics are parsed only from safe bounded validation
//! output metadata captured by session events.

use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use webcodex_core::audit_preview::command_preview;
use webcodex_core::validation_evidence::{
    ValidationDiagnostics, PARSER_KIND, PARSER_LIMITATIONS, PARSER_VERSION,
    VALIDATION_OUTPUT_METADATA_ABSENT_REASON,
};
use webcodex_core::validation_identity::{
    assertion_validation_identity, is_structured_validation_target_identity,
    is_validation_execution_identity, structured_validation_target_identity,
};
use webcodex_core::workflow_session_contract::is_validation_like_execution_purpose;
use webcodex_tool_contracts::{runtime_tool_session_evidence_policy, ToolValidationIdentityKind};
use webcodex_workflow_session::{
    canonical_tool_call_finished_events, current_attempt_event_view,
    safe_model_facing_assertion_name, tool_supports_model_facing_assertion_name, SessionEvent,
    SessionSummary,
};

const VALIDATION_SOURCE: &str = "session_ledger";
const VALIDATION_PARSER_SOURCE: &str = "bounded_validation_metadata";

#[derive(Debug, Clone, Serialize)]
pub struct ValidationEvent {
    pub tool_name: String,
    #[serde(skip)]
    adapter_tool_identity: Option<&'static str>,
    pub identity: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assertion_name: Option<String>,
    pub purpose: String,
    pub validation_kind: String,
    /// Immutable raw ToolResult truth recorded by the Workflow Session ledger.
    pub success: bool,
    /// Semantic validator/correctness result, independent from request-scoped
    /// evidence assertions such as cargo_test min_tests/require_tests.
    pub validation_passed: bool,
    pub source_state: webcodex_core::validation_source::ValidationSourceState,
    /// Canonical closeout class derived from immutable execution/evidence facts.
    pub failure_class: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expectation_satisfied: Option<bool>,
    pub failure_kind: &'static str,
    pub unresolved_failure: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command_summary: Option<String>,
    pub cwd: String,
    pub shell: String,
    pub execution_state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub affected_paths: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diagnostics: Option<ValidationDiagnostics>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detected_summary: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tests_detected: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tests_run_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tests_passed: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tests_failed: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zero_tests_run: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub require_tests: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub no_run: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub test_count_assertion: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stdout_lines: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stderr_lines: Option<u64>,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stdout_evidence: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stderr_evidence: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct ValidationParserSummary {
    available: bool,
    kind: &'static str,
    version: u8,
    source: &'static str,
    raw_output_exposed: bool,
    limitations: [&'static str; 3],
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
struct ValidationSummary {
    available: bool,
    status: &'static str,
    reason: Option<&'static str>,
    latest: Option<ValidationEvent>,
    latest_status: &'static str,
    historical_failures: ValidationHistoricalFailures,
    resolved_failures: ValidationFailureSet,
    unresolved_failures: ValidationFailureSet,
    evidence_gaps: ValidationFailureSet,
    source: &'static str,
    events_total: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    successes: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    failures: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    expected_results: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    latest_success: Option<ValidationEvent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    latest_failure: Option<ValidationEvent>,
    events: Vec<ValidationEvent>,
    parser: ValidationParserSummary,
    cargo_test_zero_tests_run: bool,
    #[serde(skip_serializing_if = "is_false")]
    skipped: bool,
}

#[derive(Debug, Clone, Serialize)]
struct ValidationHistoricalFailures {
    count: usize,
    resolved: bool,
    unresolved: bool,
}

#[derive(Debug, Clone, Serialize)]
struct ValidationFailureSet {
    count: usize,
    events: Vec<ValidationEvent>,
}

#[derive(Debug, Clone)]
struct ExtractedValidationEvent {
    source_event_id: String,
    event: ValidationEvent,
}

/// Current-source evidence is not the historical validator verdict. There is
/// deliberately no `Passed` variant: the current fence cannot prove external
/// writers absent. Serialize only at the public projection boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum CurrentEvidenceStatus {
    Unknown,
    NotRun,
    Failed,
    Unproven,
    Expected,
    Inconclusive,
    Stale,
}

#[derive(Debug, Clone)]
pub struct CurrentValidationEvidenceProjection {
    pub evidence: Value,
    pub current_validation: Value,
    /// Raw failed ToolCall events that validation-domain semantics prove are not
    /// current correctness blockers. This includes resolved/stale validation
    /// failures and request-scoped evidence assertion failures, but never
    /// outcome_unknown.
    pub non_actionable_tool_failure_event_ids: HashSet<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValidationStatus {
    Passed,
    Failed,
    NotRun,
    Stale,
    Unproven,
    Inconclusive,
    Mixed,
    Unknown,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ValidationFacts {
    pub status: Option<ValidationStatus>,
    pub current_evidence_status: Option<ValidationStatus>,
    pub successes: u64,
    pub failures: u64,
    pub resolved_failure_count: u64,
    pub unresolved_failure_count: u64,
    pub current_unresolved_failure_count: u64,
    pub historical_failures_resolved: bool,
    pub historical_failures_unresolved: bool,
    pub evidence_gap_count: u64,
    pub cargo_test_zero_tests: bool,
    pub skipped: bool,
}

impl ValidationFacts {
    pub fn current_status(&self) -> Option<ValidationStatus> {
        self.current_evidence_status.or(self.status)
    }
    pub fn validation_skipped(&self) -> bool {
        matches!(
            self.current_status(),
            Some(ValidationStatus::NotRun | ValidationStatus::Stale)
        ) || self.skipped
    }
}

/// Typed evidence owned by the validation domain. Projection is deliberately
/// delayed so closeout decisions never recover counts from model-facing JSON.
#[derive(Debug, Clone)]
pub struct ValidationReport {
    historical: ValidationSummary,
    current: CurrentValidationEvidence,
}

#[derive(Debug, Clone, Serialize)]
struct CurrentEvidence {
    status: CurrentEvidenceStatus,
    reason: Option<String>,
    latest_status: &'static str,
    events_total: usize,
    successes: usize,
    failures: usize,
    resolved_failure_count: usize,
    expected_results: usize,
    unresolved_failure_count: usize,
    evidence_gap_event_count: usize,
    stale_failure_count: usize,
    evidence_after_latest_content_change: bool,
    boundary_reason: &'static str,
}

#[derive(Debug, Clone)]
struct CurrentValidationEvidence {
    evidence: CurrentEvidence,
    current_validation: ValidationSummary,
    non_actionable_tool_failure_event_ids: HashSet<String>,
}

impl CurrentEvidence {
    fn unavailable(reason: &'static str) -> Self {
        Self {
            status: CurrentEvidenceStatus::Unknown,
            reason: Some(reason.to_string()),
            latest_status: "unknown",
            events_total: 0,
            successes: 0,
            failures: 0,
            resolved_failure_count: 0,
            expected_results: 0,
            unresolved_failure_count: 0,
            evidence_gap_event_count: 0,
            stale_failure_count: 0,
            evidence_after_latest_content_change: false,
            boundary_reason: "attempt_boundary_unavailable",
        }
    }
}

impl CurrentValidationEvidence {
    fn projection(&self) -> CurrentValidationEvidenceProjection {
        CurrentValidationEvidenceProjection {
            evidence: serde_json::to_value(&self.evidence).expect("validation evidence serializes"),
            current_validation: to_value(self.current_validation.clone()),
            non_actionable_tool_failure_event_ids: self
                .non_actionable_tool_failure_event_ids
                .clone(),
        }
    }
}

impl ValidationReport {
    pub fn from_events(summary: &SessionSummary, events: &[SessionEvent], limit: usize) -> Self {
        Self {
            historical: build_validation_summary(events, limit),
            current: current_validation_evidence_for_events(summary, events, limit),
        }
    }

    pub fn to_value(&self) -> Value {
        self.bounded_value(self.historical.events.len())
    }

    pub fn bounded_value(&self, limit: usize) -> Value {
        let mut summary = self.historical.clone();
        let remove = summary.events.len().saturating_sub(limit);
        summary.events.drain(..remove);
        let mut historical = to_value(summary);
        historical["current_evidence"] =
            serde_json::to_value(&self.current.evidence).expect("validation evidence serializes");
        historical
    }

    pub fn historical_value(&self) -> Value {
        to_value(self.historical.clone())
    }

    pub fn current_projection(&self) -> CurrentValidationEvidenceProjection {
        self.current.projection()
    }

    pub fn continuation_snapshot(
        &self,
        requested: bool,
    ) -> webcodex_workflow_session::ContinuationValidationSnapshot {
        let current = &self.current.evidence;
        let latest = self.current.current_validation.latest.as_ref();
        webcodex_workflow_session::ContinuationValidationSnapshot {
            requested,
            status: match current.status {
                CurrentEvidenceStatus::Unknown => "unknown",
                CurrentEvidenceStatus::NotRun => "not_run",
                CurrentEvidenceStatus::Failed => "failed",
                CurrentEvidenceStatus::Unproven => "unproven",
                CurrentEvidenceStatus::Expected => "expected",
                CurrentEvidenceStatus::Inconclusive => "inconclusive",
                CurrentEvidenceStatus::Stale => "stale",
            }
            .to_string(),
            latest_status: current.latest_status.to_string(),
            resolved_failure_count: current.resolved_failure_count,
            unresolved_failure_count: current.unresolved_failure_count,
            evidence_gap_event_count: current.evidence_gap_event_count,
            events_total: current.events_total,
            stale_failure_count: current.stale_failure_count,
            latest_kind: latest.map(|event| event.validation_kind.clone()),
            latest_at: latest.and_then(|event| event.completed_at.or(event.started_at)),
            current_validation: to_value(self.current.current_validation.clone()),
        }
    }

    pub fn non_actionable_tool_failure_event_ids(&self) -> &HashSet<String> {
        &self.current.non_actionable_tool_failure_event_ids
    }

    pub fn facts(&self) -> ValidationFacts {
        let historical = &self.historical;
        let successes = historical.successes.unwrap_or(0) as u64;
        ValidationFacts {
            status: Some(validation_fact_status(historical.status)),
            current_evidence_status: Some(match self.current.evidence.status {
                CurrentEvidenceStatus::Unknown => ValidationStatus::Unknown,
                CurrentEvidenceStatus::NotRun => ValidationStatus::NotRun,
                CurrentEvidenceStatus::Failed => ValidationStatus::Failed,
                CurrentEvidenceStatus::Unproven => ValidationStatus::Unproven,
                CurrentEvidenceStatus::Expected => ValidationStatus::Other,
                CurrentEvidenceStatus::Inconclusive => ValidationStatus::Inconclusive,
                CurrentEvidenceStatus::Stale => ValidationStatus::Stale,
            }),
            successes,
            failures: historical.failures.unwrap_or(0) as u64,
            resolved_failure_count: historical.resolved_failures.count as u64,
            unresolved_failure_count: historical.unresolved_failures.count as u64,
            current_unresolved_failure_count: self.current.evidence.unresolved_failure_count as u64,
            historical_failures_resolved: successes > 0
                && historical.historical_failures.resolved
                && !historical.historical_failures.unresolved,
            historical_failures_unresolved: historical.historical_failures.unresolved,
            evidence_gap_count: historical.evidence_gaps.count as u64,
            cargo_test_zero_tests: historical.latest_status == "inconclusive"
                && historical.cargo_test_zero_tests_run,
            skipped: historical.skipped,
        }
    }
}

fn validation_fact_status(status: &str) -> ValidationStatus {
    match status {
        "passed" => ValidationStatus::Passed,
        "failed" => ValidationStatus::Failed,
        "not_run" => ValidationStatus::NotRun,
        "stale" => ValidationStatus::Stale,
        "unproven" => ValidationStatus::Unproven,
        "inconclusive" => ValidationStatus::Inconclusive,
        "mixed" => ValidationStatus::Mixed,
        "unknown" => ValidationStatus::Unknown,
        _ => ValidationStatus::Other,
    }
}

use crate::adapters::{
    execution_purpose_for_validation_kind, validation_evidence_profile_for_tool,
    ValidationEvidenceProfile, ValidationFailureEvidence,
};

pub fn skipped_validation_summary() -> Value {
    ValidationReport::skipped().to_value()
}

impl ValidationReport {
    pub fn skipped() -> Self {
        Self {
            historical: ValidationSummary {
                available: false,
                status: "unknown",
                reason: Some("validation_summary_not_requested"),
                latest: None,
                latest_status: "unknown",
                historical_failures: no_historical_failures(),
                resolved_failures: no_failures(),
                unresolved_failures: no_failures(),
                evidence_gaps: no_failures(),
                source: VALIDATION_SOURCE,
                events_total: 0,
                successes: None,
                failures: None,
                expected_results: None,
                latest_success: None,
                latest_failure: None,
                events: Vec::new(),
                parser: parser_unavailable(),
                cargo_test_zero_tests_run: false,
                skipped: true,
            },
            current: CurrentValidationEvidence {
                evidence: CurrentEvidence::unavailable("validation_summary_not_requested"),
                current_validation: build_validation_summary(&[], 0),
                non_actionable_tool_failure_event_ids: HashSet::new(),
            },
        }
    }
}

pub fn validation_summary_for_session_events(
    summary: &SessionSummary,
    events: &[SessionEvent],
    limit: usize,
) -> Value {
    ValidationReport::from_events(summary, events, limit).to_value()
}

pub fn current_validation_evidence_for_session(
    summary: &SessionSummary,
    limit: usize,
) -> CurrentValidationEvidenceProjection {
    current_validation_evidence_for_events(summary, &summary.events, limit).projection()
}

#[path = "required_evidence.rs"]
mod required_evidence;
pub use required_evidence::{
    required_project_validation_evidence, required_project_validation_evidence_from_retained,
    RequiredValidationStatus,
};

fn latest_material_workspace_change(
    summary: &SessionSummary,
    attempt_start: usize,
) -> Option<usize> {
    let canonical_finished_ids = canonical_tool_call_finished_events(&summary.events)
        .into_iter()
        .map(|event| event.event_id.as_str())
        .collect::<HashSet<_>>();
    summary
        .events
        .iter()
        .enumerate()
        .skip(attempt_start)
        .filter(|(_, event)| {
            event.kind != "tool_call_finished"
                || canonical_finished_ids.contains(event.event_id.as_str())
        })
        .filter(|(_, event)| material_workspace_content_change(event))
        .map(|(index, _)| index)
        .next_back()
}

fn current_validation_evidence_for_events(
    summary: &SessionSummary,
    events: &[SessionEvent],
    limit: usize,
) -> CurrentValidationEvidence {
    let attempt = current_attempt_event_view(summary);
    if !attempt.complete {
        return CurrentValidationEvidence {
            evidence: CurrentEvidence::unavailable("attempt_boundary_unavailable"),
            current_validation: build_validation_summary(&[], limit),
            non_actionable_tool_failure_event_ids: HashSet::new(),
        };
    }

    // Ledger ordering selects candidates in this attempt, NOT current source
    // proof. A source fence can reject a candidate, but v1 cannot rule out
    // external/other-Control writes even when no canonical mutation crossed it.
    let reset_index = latest_material_workspace_change(summary, attempt.attempt_start);
    let effective_boundary_index = reset_index.or(attempt.boundary_event_index);

    let validation_records = extract_validation_event_records(events);
    let all_validation_events = validation_records
        .iter()
        .map(|record| record.event.clone())
        .collect::<Vec<_>>();
    let resolved_failure_indexes = resolved_validation_failure_indexes(&all_validation_events);
    let mut current_source_event_ids = HashSet::new();
    let mut current_failure_ids = HashSet::new();
    let mut stale_failure_count = 0usize;
    let mut stale_validation_count = 0usize;

    for record in &validation_records {
        let start_index = authoritative_validation_start_event_index(&summary.events, record);
        let started_in_attempt = start_index.is_some_and(|index| index >= attempt.attempt_start);
        let started_after_boundary = start_index.is_some_and(|index| {
            started_in_attempt && effective_boundary_index.is_none_or(|boundary| index > boundary)
        });
        let source_stale = record.event.source_state.freshness
            == webcodex_core::validation_source::ValidationFreshness::Stale;
        if started_after_boundary && !source_stale {
            current_source_event_ids.insert(record.source_event_id.clone());
            if validation_event_is_failure(&record.event) {
                current_failure_ids.insert(record.source_event_id.clone());
            }
        } else if (started_in_attempt && source_stale)
            || reset_index.is_some_and(|boundary| {
                start_index.is_some_and(|index| index >= attempt.attempt_start && index <= boundary)
            })
        {
            stale_validation_count += 1;
            if validation_event_is_failure(&record.event) {
                stale_failure_count += 1;
            }
        }
    }

    // Keep all starts so exact call_id correlation and validation identity
    // extraction remain unchanged, but admit only validation outcomes whose
    // source execution was proven to start after the effective boundary.
    let current_events = events
        .iter()
        .filter(|event| {
            event.kind == "tool_call_started"
                || current_source_event_ids.contains(event.event_id.as_str())
        })
        .cloned()
        .collect::<Vec<_>>();
    let mut current_validation = build_validation_summary(&current_events, limit);
    let current_events_total = current_validation.events_total;
    let successes = current_validation.successes.unwrap_or(0);
    let failures = current_validation.failures.unwrap_or(0);
    let expected_results = current_validation.expected_results.unwrap_or(0);
    let resolved_failure_count = current_validation.resolved_failures.count;
    let unresolved_failure_count = current_validation.unresolved_failures.count;
    let evidence_gap_event_count = current_validation.evidence_gaps.count;
    let current_summary_status = current_validation.status;
    use CurrentEvidenceStatus as Status;
    let (status, reason) = if current_events_total > 0 && unresolved_failure_count > 0 {
        (Status::Failed, Some("current_validation_failures"))
    } else if current_events_total > 0 && successes > 0 {
        (Status::Unproven, Some("validation_source_unproven"))
    } else if current_events_total > 0 && expected_results > 0 {
        (
            Status::Expected,
            Some("declared_result_expectation_satisfied_without_validation_pass"),
        )
    } else if current_events_total > 0 && current_summary_status == "inconclusive" {
        (
            Status::Inconclusive,
            current_validation
                .reason
                .or(Some("validation_evidence_inconclusive")),
        )
    } else if stale_validation_count > 0 {
        (
            Status::Stale,
            Some(if reset_index.is_some() {
                "validation_stale_after_changes"
            } else {
                "validation_source_fence_crossed"
            }),
        )
    } else if current_events_total == 0 {
        (Status::NotRun, Some("no_validation_in_current_attempt"))
    } else {
        (Status::Unknown, Some("current_validation_evidence_unknown"))
    };
    let reason = reason.map(str::to_string);
    // Historical execution successes remain in the ledger. They must not leak
    // back into a current-workspace proof through the closeout projection.
    if successes > 0 {
        current_validation.successes = Some(0);
        if status == Status::Unproven {
            current_validation.status = "inconclusive";
            current_validation.reason = Some("validation_source_unproven");
        }
        if current_validation.latest_status == "passed" {
            current_validation.latest_status = "inconclusive";
        }
        current_validation.latest_success = None;
    }
    let latest_status = current_validation.latest_status;
    let boundary_reason = if reset_index.is_some() {
        "workspace_content_changed"
    } else {
        "attempt_start"
    };

    let non_actionable_tool_failure_event_ids = validation_records
        .iter()
        .enumerate()
        .filter(|(_, record)| !validation_event_is_outcome_unknown(&record.event))
        .filter(|(index, record)| {
            validation_event_is_inconclusive(&record.event)
                || (validation_event_is_failure(&record.event)
                    && (!current_failure_ids.contains(&record.source_event_id)
                        || resolved_failure_indexes.contains(index)))
        })
        .map(|(_, record)| record.source_event_id.clone())
        .collect();

    CurrentValidationEvidence {
        evidence: CurrentEvidence {
            status,
            reason,
            latest_status,
            events_total: current_events_total,
            successes: 0,
            failures,
            resolved_failure_count,
            expected_results,
            unresolved_failure_count,
            evidence_gap_event_count,
            stale_failure_count,
            evidence_after_latest_content_change: reset_index.is_some() && current_events_total > 0,
            boundary_reason,
        },
        current_validation,
        non_actionable_tool_failure_event_ids,
    }
}

fn authoritative_validation_start_event_index(
    ledger_events: &[SessionEvent],
    record: &ExtractedValidationEvent,
) -> Option<usize> {
    let (source_index, source) = ledger_events
        .iter()
        .enumerate()
        .find(|(_, event)| event.event_id == record.source_event_id)?;
    match source.kind.as_str() {
        "tool_call_finished" => exact_tool_start_event_index(ledger_events, source_index, source),
        "validation_job_terminal" => {
            let job_id = source.job_id.as_deref()?;
            let (acceptance_index, acceptance) = ledger_events[..source_index]
                .iter()
                .enumerate()
                .rev()
                .find(|(_, event)| {
                    event.kind == "tool_call_finished"
                        && event.job_id.as_deref() == Some(job_id)
                        && same_job_execution(event, source)
                        && (event_is_job_acceptance_only(event)
                            || event_is_unknown_job_handoff(event))
                })?;
            exact_tool_start_event_index(ledger_events, acceptance_index, acceptance)
        }
        _ => None,
    }
}

fn exact_tool_start_event_index(
    ledger_events: &[SessionEvent],
    finish_index: usize,
    finished: &SessionEvent,
) -> Option<usize> {
    let call_id = finished.call_id.as_deref()?;
    ledger_events[..finish_index]
        .iter()
        .enumerate()
        .rev()
        .find(|(_, event)| {
            event.kind == "tool_call_started"
                && event.call_id.as_deref() == Some(call_id)
                && event.session_id == finished.session_id
                && event.tool_name == finished.tool_name
        })
        .map(|(index, _)| index)
}

fn material_workspace_content_change(event: &SessionEvent) -> bool {
    event.kind == "tool_call_finished"
        && event
            .effect_evidence
            .as_ref()
            .and_then(|evidence| evidence.state_changed)
            == Some(true)
        && !event.changed_paths.is_empty()
}

pub fn validation_summary_from_events(events: &[SessionEvent], limit: usize) -> Value {
    to_value(build_validation_summary(events, limit))
}

/// Domain evaluation consumes fields, never reparses its own serialized JSON.
fn build_validation_summary(events: &[SessionEvent], limit: usize) -> ValidationSummary {
    let validation_events = extract_validation_events(events);
    let events_total = validation_events.len();
    if events_total == 0 {
        return ValidationSummary {
            available: false,
            status: "not_run",
            reason: Some("no_validation_tool_invoked"),
            latest: None,
            latest_status: "not_run",
            historical_failures: no_historical_failures(),
            resolved_failures: no_failures(),
            unresolved_failures: no_failures(),
            evidence_gaps: no_failures(),
            source: VALIDATION_SOURCE,
            events_total,
            successes: None,
            failures: None,
            expected_results: None,
            latest_success: None,
            latest_failure: None,
            events: Vec::new(),
            parser: parser_unavailable(),
            cargo_test_zero_tests_run: false,
            skipped: false,
        };
    }

    let mut validation_events = validation_events;
    let (historical_failures, resolved_failures, unresolved_failures) =
        classify_validation_failures(&mut validation_events);
    let successes = validation_events
        .iter()
        .filter(|event| validation_event_is_proven_success(event))
        .count();
    let inconclusive_results = validation_events
        .iter()
        .filter(|event| validation_event_is_inconclusive(event))
        .count();
    let evidence_gaps = ValidationFailureSet {
        count: inconclusive_results,
        events: validation_events
            .iter()
            .filter(|event| validation_event_is_inconclusive(event))
            .cloned()
            .collect(),
    };
    let failures = historical_failures.count;
    let expected_results = validation_events
        .iter()
        .filter(|event| validation_event_is_expected_result(event))
        .count();
    let status = validation_status(successes, failures, expected_results, inconclusive_results);
    let parser = parser_summary_for_events(&validation_events);
    let latest = validation_events.last().cloned();
    let cargo_test_zero_tests_run = latest.as_ref().is_some_and(cargo_test_zero_tests_success);
    let latest_status = validation_latest_status(latest.as_ref());
    let reason = (status == "inconclusive")
        .then(|| latest.as_ref().map(validation_inconclusive_reason))
        .flatten();
    let latest_success = validation_events
        .iter()
        .rev()
        .find(|event| validation_event_is_proven_success(event))
        .cloned();
    let latest_failure = validation_events
        .iter()
        .rev()
        .find(|event| validation_event_is_failure(event))
        .cloned();
    let skip = events_total.saturating_sub(limit);
    let events = validation_events.into_iter().skip(skip).collect();

    ValidationSummary {
        available: true,
        status,
        reason,
        latest,
        latest_status,
        historical_failures,
        resolved_failures,
        unresolved_failures,
        evidence_gaps,
        source: VALIDATION_SOURCE,
        events_total,
        successes: Some(successes),
        failures: Some(failures),
        expected_results: Some(expected_results),
        latest_success,
        latest_failure,
        events,
        parser,
        cargo_test_zero_tests_run,
        skipped: false,
    }
}

fn validation_status(
    successes: usize,
    failures: usize,
    expected_results: usize,
    inconclusive_results: usize,
) -> &'static str {
    match (
        successes > 0,
        failures > 0,
        expected_results > 0,
        inconclusive_results > 0,
    ) {
        (true, true, _, _) => "mixed",
        (true, false, _, _) => "passed",
        (false, true, _, _) => "failed",
        (false, false, true, _) => "expected",
        (false, false, false, true) => "inconclusive",
        (false, false, false, false) => "unknown",
    }
}

fn validation_latest_status(latest: Option<&ValidationEvent>) -> &'static str {
    match latest {
        Some(event) if validation_event_is_proven_success(event) => "passed",
        Some(event) if validation_event_is_expected_result(event) => "expected",
        Some(event) if validation_event_is_inconclusive(event) => "inconclusive",
        Some(_) => "failed",
        None => "not_run",
    }
}

fn validation_event_is_expected_result(event: &ValidationEvent) -> bool {
    !validation_event_is_outcome_unknown(event)
        && !event.success
        && event.expectation_satisfied == Some(true)
}

fn validation_event_is_failure(event: &ValidationEvent) -> bool {
    !event.validation_passed && !validation_event_is_expected_result(event)
}

fn validation_event_is_outcome_unknown(event: &ValidationEvent) -> bool {
    event.execution_state == "outcome_unknown"
}

fn resolved_validation_failure_indexes(events: &[ValidationEvent]) -> HashSet<usize> {
    let mut latest_success_by_identity = HashMap::<(Option<String>, String, String), usize>::new();
    for (index, event) in events.iter().enumerate() {
        if validation_event_is_proven_success(event)
            && validation_event_decides_historical_failure_status(event)
        {
            latest_success_by_identity.insert(validation_reconciliation_key(event), index);
        }
    }
    events
        .iter()
        .enumerate()
        .filter(|(_, event)| {
            validation_event_is_failure(event) && !validation_event_is_outcome_unknown(event)
        })
        .filter_map(|(index, event)| {
            latest_success_by_identity
                .get(&validation_reconciliation_key(event))
                .is_some_and(|success_index| *success_index > index)
                .then_some(index)
        })
        .collect()
}

fn classify_validation_failures(
    events: &mut [ValidationEvent],
) -> (
    ValidationHistoricalFailures,
    ValidationFailureSet,
    ValidationFailureSet,
) {
    // Identity is meaningful only inside the exact resolved project. Workflow
    // Sessions can explicitly record cross-project tool calls, so a successful
    // validation in project B must never resolve a same-shaped failure from
    // project A merely because cwd/package/filter/features match.
    let resolved_indexes = resolved_validation_failure_indexes(events);
    let mut resolved = Vec::new();
    let mut unresolved = Vec::new();
    for (index, event) in events.iter_mut().enumerate() {
        if !validation_event_is_failure(event) {
            continue;
        }
        let is_resolved = resolved_indexes.contains(&index);
        event.unresolved_failure = !is_resolved;
        if is_resolved {
            resolved.push(event.clone());
        } else {
            unresolved.push(event.clone());
        }
    }
    let failures = resolved.len() + unresolved.len();
    (
        ValidationHistoricalFailures {
            count: failures,
            resolved: !resolved.is_empty() && unresolved.is_empty(),
            unresolved: !unresolved.is_empty(),
        },
        ValidationFailureSet {
            count: resolved.len(),
            events: resolved,
        },
        ValidationFailureSet {
            count: unresolved.len(),
            events: unresolved,
        },
    )
}

fn validation_reconciliation_key(event: &ValidationEvent) -> (Option<String>, String, String) {
    let assertion_domain = if event.identity.starts_with("assertion:") {
        if tool_supports_model_facing_assertion_name(&event.tool_name) {
            // P1 intentionally keeps one assertion namespace across the four
            // public generic execution tools so a logical check can move between
            // run_process/run_script/run_shell/run_job after a fix.
            "generic_execution".to_string()
        } else {
            // Hidden recorder assertion metadata predates the public P1 contract.
            // Preserve same-tool internal reconciliation without allowing a
            // generic model-facing assertion (or another structured tool) to
            // become proof for this tool's validation failure.
            format!("tool:{}", event.tool_name)
        }
    } else {
        // Non-assertion identities already carry their existing command/target
        // domain and keep the exact pre-P1 reconciliation semantics.
        String::new()
    };
    (
        event.project.clone(),
        event.identity.clone(),
        assertion_domain,
    )
}

fn validation_event_decides_historical_failure_status(event: &ValidationEvent) -> bool {
    // A caller-declared expected/observed failure is useful expectation evidence,
    // but it is not proof that the validator passed and therefore can never
    // resolve an earlier real validation failure for the same identity.
    validation_event_is_proven_success(event)
}

// `validation_kind = test` is only an intent/category for generic execution.
// Only an actual first-class structured test tool opts into count/zero-test proof.
fn structured_test_requires_execution_proof(event: &ValidationEvent) -> bool {
    validation_evidence_profile_for_tool(&event.tool_name).is_some_and(|adapter| {
        adapter.validation_kind() == "test" && adapter.reports_test_run_metadata()
    })
}

fn generic_cargo_test_has_reliable_zero_test_evidence(event: &ValidationEvent) -> bool {
    event.tool_name != "cargo_test"
        && event.adapter_tool_identity == Some("cargo_test")
        && event.tests_run_count == Some(0)
        && event.zero_tests_run == Some(true)
}

fn validation_event_is_proven_success(event: &ValidationEvent) -> bool {
    if !event.validation_passed
        || validation_event_is_expected_result(event)
        || request_scoped_evidence_assertion_insufficient(event)
    {
        return false;
    }
    // Generic validation preserves its historical proof behavior when count
    // metadata is unavailable. Once the existing execution adapter positively
    // identifies Cargo test and bounded metadata proves that zero tests ran,
    // however, process success is not validation proof.
    if generic_cargo_test_has_reliable_zero_test_evidence(event) {
        return false;
    }
    if !structured_test_requires_execution_proof(event) {
        return true;
    }
    if event.tool_name == "cargo_test" && event.no_run == Some(true) {
        return true;
    }
    match (event.tests_run_count, event.zero_tests_run) {
        (Some(count), Some(zero_tests_run)) if zero_tests_run == (count == 0) => {
            count > 0
                || (event.tool_name == "cargo_test"
                    && event.require_tests == Some(false)
                    && event.test_count_assertion.is_none())
        }
        _ => false,
    }
}

fn validation_event_is_inconclusive(event: &ValidationEvent) -> bool {
    event.validation_passed
        && !validation_event_is_expected_result(event)
        && !validation_event_is_proven_success(event)
}

fn validation_inconclusive_reason(event: &ValidationEvent) -> &'static str {
    if request_scoped_evidence_assertion_insufficient(event) {
        if event
            .test_count_assertion
            .as_ref()
            .and_then(|assertion| assertion.get("reason_code"))
            .and_then(Value::as_str)
            == Some("test_count_unproven")
        {
            "test_count_assertion_unproven"
        } else {
            "validation_evidence_assertion_insufficient"
        }
    } else if event.zero_tests_run == Some(true) {
        "zero_tests_not_validation_proof"
    } else if structured_test_requires_execution_proof(event)
        && (event.tests_run_count.is_none() || event.zero_tests_run.is_none())
    {
        "test_count_metadata_unavailable"
    } else {
        "validation_evidence_inconclusive"
    }
}

fn request_scoped_evidence_assertion_insufficient(event: &ValidationEvent) -> bool {
    request_scoped_evidence_assertion_value_insufficient(event.test_count_assertion.as_ref())
}

fn request_scoped_evidence_assertion_value_insufficient(assertion: Option<&Value>) -> bool {
    assertion
        .and_then(Value::as_object)
        .is_some_and(|assertion| {
            matches!(
                assertion.get("status").and_then(Value::as_str),
                Some("failed" | "unproven")
            ) && matches!(
                assertion.get("reason_code").and_then(Value::as_str),
                Some("minimum_not_met" | "test_count_unproven")
            )
        })
}

fn no_historical_failures() -> ValidationHistoricalFailures {
    ValidationHistoricalFailures {
        count: 0,
        resolved: false,
        unresolved: false,
    }
}

fn no_failures() -> ValidationFailureSet {
    ValidationFailureSet {
        count: 0,
        events: Vec::new(),
    }
}

pub fn extract_validation_events(events: &[SessionEvent]) -> Vec<ValidationEvent> {
    extract_validation_event_records(events)
        .into_iter()
        .map(|record| record.event)
        .collect()
}

fn extract_validation_event_records(events: &[SessionEvent]) -> Vec<ExtractedValidationEvent> {
    let mut started = Vec::new();
    let mut validation_events: Vec<ExtractedValidationEvent> = Vec::new();
    let mut terminal_jobs = HashSet::new();
    let canonical_finished_ids = canonical_tool_call_finished_events(events)
        .into_iter()
        .map(|event| event.event_id.as_str())
        .collect::<HashSet<_>>();

    for event in events {
        match event.kind.as_str() {
            "tool_call_started" if execution_purpose(event).is_some() => {
                started.push(event.clone());
            }
            "tool_call_finished" => {
                if !canonical_finished_ids.contains(event.event_id.as_str()) {
                    continue;
                }
                // A `run_job` acceptance or a promoted structured validation
                // handoff (still queued/running) is not a terminal validation
                // outcome. The Job's terminal status feeds the summary
                // separately through `validation_summary_for_session_with_jobs`.
                if event_is_job_acceptance_only(event) {
                    continue;
                }
                let start = matching_start(&mut started, event);
                if let Some(validation_event) =
                    validation_event_from_finished(event, start.as_ref())
                {
                    validation_events.push(ExtractedValidationEvent {
                        source_event_id: event.event_id.clone(),
                        event: validation_event,
                    });
                }
            }
            "validation_job_terminal" => {
                let Some(job_id) = event.job_id.as_deref() else {
                    continue;
                };
                if !terminal_jobs.insert(job_id) {
                    continue;
                }
                if let Some(validation_event) = validation_event_from_finished(event, Some(event)) {
                    // Reconcile a failed handoff snapshot only with a terminal
                    // observation of that exact Job execution. A successful new
                    // Job with the same validation target is not proof about an
                    // earlier unknown execution. The ledger itself stays intact;
                    // only its bounded evidence projection replaces the snapshot.
                    if !validation_event_is_outcome_unknown(&validation_event)
                        && (validation_event.exit_code.is_some()
                            || matches!(
                                validation_event.execution_state.as_str(),
                                "timed_out" | "cancelled"
                            ))
                    {
                        validation_events.retain(|record| {
                            !(validation_event_is_outcome_unknown(&record.event)
                                && record.event.identity == validation_event.identity
                                && events
                                    .iter()
                                    .find(|source| source.event_id == record.source_event_id)
                                    .is_some_and(|source| {
                                        event_is_unknown_job_handoff(source)
                                            && same_job_execution(source, event)
                                    }))
                        });
                    }
                    validation_events.push(ExtractedValidationEvent {
                        source_event_id: event.event_id.clone(),
                        event: validation_event,
                    });
                }
            }
            _ => {}
        }
    }

    validation_events
}

fn event_is_unknown_job_handoff(event: &SessionEvent) -> bool {
    event.kind == "tool_call_finished"
        && event.job_id.as_deref().is_some_and(|id| !id.is_empty())
        && event.exit_code.is_none()
        && event
            .validation_output_summary
            .as_ref()
            .and_then(|summary| summary.get("execution_state"))
            .and_then(Value::as_str)
            == Some("outcome_unknown")
}

fn same_job_execution(source: &SessionEvent, terminal: &SessionEvent) -> bool {
    source
        .job_id
        .as_deref()
        .is_some_and(|id| !id.is_empty() && terminal.job_id.as_deref() == Some(id))
        && source.session_id == terminal.session_id
        && source.tool_name == terminal.tool_name
        && source
            .resolved_project
            .as_deref()
            .or(source.project.as_deref())
            .is_some_and(|project| {
                terminal
                    .resolved_project
                    .as_deref()
                    .or(terminal.project.as_deref())
                    == Some(project)
            })
}

/// True for a finished tool event that merely accepted a Job (or promoted a
/// validation to a Job) without a terminal result. Such events carry a
/// `job_id` and a non-terminal `execution_state`, and never contribute a
/// pass/fail verdict by themselves.
pub fn event_is_job_acceptance_only(event: &SessionEvent) -> bool {
    if event.exit_code.is_some() {
        return false;
    }
    if event.job_id.as_deref().is_none_or(str::is_empty) {
        return false;
    }
    let execution_state = event
        .validation_output_summary
        .as_ref()
        .and_then(|summary| summary.get("execution_state"))
        .and_then(Value::as_str)
        .or_else(|| {
            event
                .effect_evidence
                .as_ref()
                .and_then(|effect| effect.execution_state.as_deref())
        });
    matches!(
        execution_state,
        Some("started") | Some("queued") | Some("running")
    )
}

pub fn validation_kind_for_tool(tool_name: &str) -> Option<&'static str> {
    if let Some(adapter) = validation_evidence_profile_for_tool(tool_name) {
        return Some(adapter.validation_kind());
    }
    None
}

fn execution_purpose(event: &SessionEvent) -> Option<String> {
    if event.tool_name == "project_validate" {
        let action = event
            .input_summary
            .as_ref()
            .and_then(|v| v.get("action"))
            .or_else(|| {
                event
                    .validation_output_summary
                    .as_ref()
                    .and_then(|v| v.get("action"))
            })
            .and_then(Value::as_str)?;
        return Some(
            match action {
                "format_check" => "format",
                "check" | "lint" => "validation",
                "test" => "test",
                _ => return None,
            }
            .into(),
        );
    }
    if let Some(kind) = validation_kind_for_tool(&event.tool_name) {
        return Some(
            execution_purpose_for_validation_kind(kind)
                .as_str()
                .to_string(),
        );
    }
    if !matches!(
        event.tool_name.as_str(),
        "run_process" | "run_script" | "run_shell" | "run_job"
    ) {
        return None;
    }
    let purpose = event
        .input_summary
        .as_ref()
        .and_then(|input| input.get("purpose"))
        .and_then(Value::as_str)
        .or_else(|| {
            event
                .validation_output_summary
                .as_ref()
                .and_then(|summary| summary.get("purpose"))
                .and_then(Value::as_str)
        })?;
    is_validation_like_execution_purpose(purpose).then(|| purpose.to_string())
}

pub fn event_observes_validation_activity(event: &SessionEvent) -> bool {
    execution_purpose(event).is_some()
}

/// Complete structured failure identity for read-only recovery diagnostics.
/// Reuses the canonical adapter/parser; excludes timing, logs and command previews.
/// Missing/truncated/unsupported evidence never becomes an identical-failure claim.
pub fn complete_failure_identity_for_session_event(event: &SessionEvent) -> Option<Value> {
    let adapter = validation_evidence_profile_for_execution(event, Some(event))?;
    let diagnostics = validation_diagnostics_from_summary(event, adapter)?;
    if !diagnostics.available
        || diagnostics.diagnostics_truncated
        || diagnostics.failed_test_details_truncated
        || diagnostics.invalid_diagnostics_omitted > 0
        || diagnostics.truncated == Some(true)
    {
        return None;
    }
    let mut identities = diagnostics
        .failed_test_details
        .iter()
        .map(|test| {
            json!([
                "test",
                test.name,
                test.failure_kind,
                test.file,
                test.line,
                test.column
            ])
        })
        .collect::<Vec<_>>();
    for diagnostic in diagnostics
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == "error")
    {
        if diagnostic.code.is_none() && (diagnostic.file.is_none() || diagnostic.line.is_none()) {
            return None;
        }
        identities.push(json!([
            "diagnostic",
            diagnostic.code,
            diagnostic.file,
            diagnostic.line,
            diagnostic.column
        ]));
    }
    if identities.is_empty() {
        return None;
    }
    identities.sort_by_key(Value::to_string);
    identities.dedup();
    Some(json!({"parser":diagnostics.parser,"failures":identities}))
}

fn validation_event_from_finished(
    finished: &SessionEvent,
    started: Option<&SessionEvent>,
) -> Option<ValidationEvent> {
    let adapter = validation_evidence_profile_for_execution(finished, started);
    let purpose = started
        .and_then(execution_purpose)
        .or_else(|| execution_purpose(finished))?;
    let validation_kind = adapter
        .map(|adapter| adapter.validation_kind().to_string())
        .or_else(|| validation_kind_for_tool(&finished.tool_name).map(str::to_string))
        .unwrap_or_else(|| purpose.clone());
    let tool_result_success = match finished.status.as_deref() {
        Some("succeeded") => true,
        Some("failed") => false,
        _ => return None,
    };
    // Pre-execution rejections (invalid arguments, offline agent, scope/guard
    // denial, schema reject) must not become validation evidence. Only calls
    // that actually entered validation execution — exit code and/or bounded
    // validation output metadata — feed the ledger summary.
    if !validation_execution_started(finished)
        && (!tool_result_success || finished.tool_name == "run_job")
    {
        return None;
    }
    let started_at = finished
        .started_at
        .or_else(|| started.and_then(|event| event.started_at));
    let completed_at = finished.finished_at;
    let project = finished
        .resolved_project
        .clone()
        .or_else(|| finished.project.clone())
        .or_else(|| started.and_then(|event| event.resolved_project.clone()))
        .or_else(|| started.and_then(|event| event.project.clone()));
    let affected_paths = if finished.changed_paths.is_empty() {
        started
            .map(|event| event.changed_paths.clone())
            .unwrap_or_default()
    } else {
        finished.changed_paths.clone()
    };
    let diagnostics =
        adapter.and_then(|adapter| validation_diagnostics_from_summary(finished, adapter));
    let failure_kind =
        validation_failure_kind(finished, tool_result_success, diagnostics.as_ref(), adapter);
    let public_result_expectation =
        finished.result_expectation.is_some() || !finished.accepted_exit_codes.is_empty();
    let expectation_satisfied = public_result_expectation.then_some(
        matches!(
            finished.failure_expectation_result.as_deref(),
            Some("matched_expected_failure" | "matched_expected_result")
        ) || (tool_result_success
            && finished.failure_expectation_result.as_deref() == Some("none")),
    );
    // Validation pass/fail remains an execution fact. A pre-declared negative
    // or observation expectation is represented separately and must never turn
    // a real validator failure into pass evidence or a historical resolver.
    let success = tool_result_success;
    let command_summary = execution_string(started, finished, "command_summary").or_else(|| {
        started
            .and_then(|event| event.input_summary.as_ref())
            .and_then(|input| input.get("command"))
            .and_then(Value::as_str)
            .map(first_line_summary)
    });
    let cwd = execution_string(started, finished, "cwd").unwrap_or_else(|| ".".to_string());
    let shell =
        execution_string(started, finished, "shell").unwrap_or_else(|| "configured".to_string());
    let execution_state = execution_string(started, finished, "execution_state")
        .unwrap_or_else(|| "completed".to_string());
    let identity = execution_identity(
        started,
        finished,
        &purpose,
        command_summary.as_deref(),
        &finished.tool_name,
    );
    let assertion_name = public_validation_assertion_name(started, finished, &identity);
    let (
        stdout_evidence,
        stderr_evidence,
        stdout_truncated,
        stderr_truncated,
        stdout_lines,
        stderr_lines,
    ) = execution_output_evidence(finished);
    let (tests_detected, tests_run_count, tests_passed, tests_failed, zero_tests_run) =
        validation_test_run_metadata(finished, adapter, diagnostics.as_ref());
    let test_count_assertion = finished
        .validation_output_summary
        .as_ref()
        .and_then(|summary| summary.get("test_count_assertion"))
        .cloned();
    let require_tests = finished
        .validation_output_summary
        .as_ref()
        .and_then(|summary| summary.get("require_tests"))
        .and_then(Value::as_bool);
    let no_run = finished
        .validation_output_summary
        .as_ref()
        .and_then(|summary| summary.get("no_run"))
        .and_then(Value::as_bool);
    let validation_passed = validation_execution_succeeded(
        finished,
        success,
        &execution_state,
        test_count_assertion.as_ref(),
    );
    let detected_summary = adapter.map(|adapter| {
        json!({
            "kind": adapter.validation_kind(),
            "parser_available": diagnostics.as_ref().is_some_and(|value| value.available),
            "tests_detected": tests_detected,
            "tests_run_count": tests_run_count,
            "tests_passed": tests_passed,
            "tests_failed": tests_failed,
            "zero_tests_run": zero_tests_run,
        })
    });
    let mut event = ValidationEvent {
        tool_name: finished.tool_name.clone(),
        adapter_tool_identity: adapter.map(|adapter| adapter.tool_identity()),
        identity,
        assertion_name,
        purpose,
        validation_kind,
        success,
        validation_passed,
        failure_class: "none",
        source_state: finished
            .validation_output_summary
            .as_ref()
            .and_then(|summary| summary.get("source_state"))
            .and_then(|value| serde_json::from_value(value.clone()).ok())
            .unwrap_or_default(),
        expectation_satisfied,
        failure_kind,
        unresolved_failure: false,
        exit_code: finished.exit_code,
        command_summary,
        cwd,
        shell,
        execution_state,
        project,
        started_at,
        completed_at,
        duration_ms: finished.duration_ms,
        affected_paths,
        diagnostics,
        detected_summary,
        tests_detected,
        tests_run_count,
        tests_passed,
        tests_failed,
        zero_tests_run,
        require_tests,
        no_run,
        test_count_assertion,
        stdout_lines,
        stderr_lines,
        stdout_truncated,
        stderr_truncated,
        stdout_evidence,
        stderr_evidence,
    };
    event.failure_class = validation_event_failure_class(&event);
    event.unresolved_failure = validation_event_is_failure(&event);
    Some(event)
}

fn validation_execution_succeeded(
    finished: &SessionEvent,
    tool_result_success: bool,
    execution_state: &str,
    test_count_assertion: Option<&Value>,
) -> bool {
    if matches!(
        execution_state,
        "not_started" | "started" | "outcome_unknown" | "cancelled" | "timed_out"
    ) {
        return false;
    }
    if tool_result_success {
        return true;
    }
    // A failed raw ToolResult may still carry a successful validator execution
    // only for a recognized request-scoped evidence assertion mismatch. Never
    // infer correctness success from exit_code=0 alone: other fail-closed tool
    // reasons must remain real failures unless their semantic class is explicit.
    finished.exit_code == Some(0)
        && request_scoped_evidence_assertion_value_insufficient(test_count_assertion)
}

fn validation_event_failure_class(event: &ValidationEvent) -> &'static str {
    if validation_event_is_expected_result(event) {
        "expected_result"
    } else if validation_event_is_outcome_unknown(event) {
        "outcome_unknown"
    } else if request_scoped_evidence_assertion_insufficient(event) {
        "evidence_assertion"
    } else if validation_event_is_inconclusive(event) {
        "evidence_insufficient"
    } else if validation_event_is_failure(event) {
        "execution_or_correctness"
    } else {
        "none"
    }
}

fn validation_evidence_profile_for_execution(
    finished: &SessionEvent,
    started: Option<&SessionEvent>,
) -> Option<&'static dyn ValidationEvidenceProfile> {
    validation_evidence_profile_for_tool(&finished.tool_name)
        .or_else(|| {
            finished
                .validation_output_summary
                .as_ref()
                .and_then(|v| v.get("adapter"))
                .and_then(Value::as_str)
                .and_then(validation_evidence_profile_for_tool)
        })
        .or_else(|| {
            started
                .and_then(|event| event.input_summary.as_ref())
                .and_then(|input| input.get("validation_tool"))
                .and_then(Value::as_str)
                .or_else(|| {
                    finished
                        .input_summary
                        .as_ref()
                        .and_then(|input| input.get("validation_tool"))
                        .and_then(Value::as_str)
                })
                .or_else(|| {
                    finished
                        .validation_output_summary
                        .as_ref()
                        .and_then(|summary| summary.get("validation_tool"))
                        .and_then(Value::as_str)
                })
                .and_then(validation_evidence_profile_for_tool)
        })
        .or_else(|| {
            let command = started
                .and_then(|event| event.input_summary.as_ref())
                .and_then(|input| {
                    input
                        .get("command_summary")
                        .or_else(|| input.get("command"))
                })
                .and_then(Value::as_str)
                .or_else(|| {
                    finished
                        .validation_output_summary
                        .as_ref()
                        .and_then(|summary| summary.get("command_summary"))
                        .and_then(Value::as_str)
                })?;
            let mut words = command.split_whitespace();
            match (words.next(), words.next()) {
                (Some("cargo"), Some("fmt")) => validation_evidence_profile_for_tool("cargo_fmt"),
                (Some("cargo"), Some("check")) => {
                    validation_evidence_profile_for_tool("cargo_check")
                }
                (Some("cargo"), Some("test")) => validation_evidence_profile_for_tool("cargo_test"),
                _ => None,
            }
        })
}

fn execution_string(
    started: Option<&SessionEvent>,
    finished: &SessionEvent,
    field: &str,
) -> Option<String> {
    finished
        .validation_output_summary
        .as_ref()
        .and_then(|summary| summary.get(field))
        .and_then(Value::as_str)
        .or_else(|| {
            started
                .and_then(|event| event.input_summary.as_ref())
                .and_then(|input| input.get(field))
                .and_then(Value::as_str)
        })
        .map(str::to_string)
}

fn public_validation_assertion_name(
    started: Option<&SessionEvent>,
    finished: &SessionEvent,
    identity: &str,
) -> Option<String> {
    for raw in [
        started.and_then(|event| event.assertion_name.as_deref()),
        finished.assertion_name.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        let Some(assertion_name) = safe_model_facing_assertion_name(&finished.tool_name, raw)
        else {
            continue;
        };
        if assertion_validation_identity(&assertion_name) == identity {
            return Some(assertion_name);
        }
    }
    None
}

fn execution_identity(
    started: Option<&SessionEvent>,
    finished: &SessionEvent,
    purpose: &str,
    command_summary: Option<&str>,
    tool_name: &str,
) -> String {
    if let Some(assertion) = started
        .and_then(|event| event.assertion_name.as_deref())
        .or(finished.assertion_name.as_deref())
        .filter(|value| !value.is_empty())
    {
        return assertion_validation_identity(assertion);
    }
    if let Some(identity) = started
        .and_then(|event| event.input_summary.as_ref())
        .and_then(|input| input.get("execution_identity"))
        .and_then(Value::as_str)
        .or_else(|| {
            finished
                .input_summary
                .as_ref()
                .and_then(|input| input.get("execution_identity"))
                .and_then(Value::as_str)
        })
        .filter(|value| is_validation_execution_identity(value))
    {
        return identity.to_string();
    }
    if tool_name == "project_validate" {
        if let Some(id) = finished
            .validation_output_summary
            .as_ref()
            .and_then(|v| v.get("validation_target_id"))
            .and_then(Value::as_str)
            .filter(|id| is_structured_validation_target_identity(id))
        {
            return id.into();
        }
    }
    let validation_identity_kind =
        runtime_tool_session_evidence_policy(tool_name).validation_identity;
    if validation_identity_kind != ToolValidationIdentityKind::None {
        if let Some(input) = started
            .and_then(|event| event.input_summary.as_ref())
            .or(finished.input_summary.as_ref())
        {
            if let Some(identity) = input
                .get("validation_target_id")
                .and_then(Value::as_str)
                .filter(|value| is_structured_validation_target_identity(value))
            {
                return identity.to_string();
            }
            if let Some(identity) =
                structured_validation_target_identity(validation_identity_kind, input)
            {
                return identity;
            }
        }
    }
    let command = started
        .and_then(|event| event.input_summary.as_ref())
        .and_then(|input| input.get("command"))
        .and_then(Value::as_str)
        .or(command_summary)
        .unwrap_or(tool_name);
    let normalized = command.split_whitespace().collect::<Vec<_>>().join(" ");
    let digest = format!(
        "{:x}",
        Sha256::digest(format!("{purpose}\0{normalized}").as_bytes())
    );
    format!("command:{}", &digest[..24])
}

fn first_line_summary(command: &str) -> String {
    command_preview(command)
}

type OutputEvidence = (
    Option<String>,
    Option<String>,
    bool,
    bool,
    Option<u64>,
    Option<u64>,
);

fn execution_output_evidence(finished: &SessionEvent) -> OutputEvidence {
    let Some(summary) = finished.validation_output_summary.as_ref() else {
        return (None, None, false, false, None, None);
    };
    (
        summary
            .get("stdout_tail_excerpt")
            .and_then(Value::as_str)
            .map(str::to_string),
        summary
            .get("stderr_tail_excerpt")
            .and_then(Value::as_str)
            .map(str::to_string),
        summary
            .get("stdout_truncated")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        summary
            .get("stderr_truncated")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        summary.get("stdout_lines").and_then(Value::as_u64),
        summary.get("stderr_lines").and_then(Value::as_u64),
    )
}

/// True when the finished tool call actually entered validation execution.
/// Parameter / schema / permission / enqueue rejections leave neither an exit
/// code nor validation output metadata and must not pollute the ledger.
fn validation_execution_started(finished: &SessionEvent) -> bool {
    finished.exit_code.is_some() || finished.validation_output_summary.is_some()
}

fn validation_failure_kind(
    finished: &SessionEvent,
    success: bool,
    diagnostics: Option<&ValidationDiagnostics>,
    adapter: Option<&dyn ValidationEvidenceProfile>,
) -> &'static str {
    if let Some(adapter) = adapter {
        let (stdout_excerpt, stderr_excerpt, _) =
            validation_output_excerpts(finished).unwrap_or_default();
        return adapter.map_failure_kind(ValidationFailureEvidence {
            success,
            reported_failure_kind: finished
                .failure_kind
                .as_deref()
                .or(finished.error_kind.as_deref()),
            exit_code: finished.exit_code,
            diagnostics,
            stdout_excerpt,
            stderr_excerpt,
        });
    }

    if success {
        return "unknown";
    }
    if matches!(
        finished
            .failure_kind
            .as_deref()
            .or(finished.error_kind.as_deref()),
        Some("timeout" | "timed_out" | "command_timeout")
    ) {
        return "timeout";
    }

    if finished.exit_code.is_some_and(|exit_code| exit_code != 0)
        || matches!(
            finished
                .failure_kind
                .as_deref()
                .or(finished.error_kind.as_deref()),
            Some(
                "command_exit_nonzero"
                    | "command_spawn_failed"
                    | "command_wait_failed"
                    | "command_output_failed"
            )
        )
    {
        return "process_exit";
    }
    "unknown"
}

fn matching_start(
    started: &mut Vec<SessionEvent>,
    finished: &SessionEvent,
) -> Option<SessionEvent> {
    let pos = if let Some(call_id) = finished.call_id.as_deref() {
        // call_id is the exact pair-level correlation. In particular, a
        // same-Session logical invocation has recorder and business starts with
        // the same tool/timestamp but distinct call ids; falling back in that
        // case could attach recorder input to the canonical business finish.
        started
            .iter()
            .position(|event| event.call_id.as_deref() == Some(call_id))?
    } else {
        // Legacy ledger rows predate call_id. Preserve their conservative
        // historical matcher without inventing correlation.
        started.iter().position(|event| {
            event.call_id.is_none()
                && event.session_id == finished.session_id
                && event.tool_name == finished.tool_name
                && event.started_at == finished.started_at
        })?
    };
    Some(started.remove(pos))
}

fn parser_unavailable() -> ValidationParserSummary {
    ValidationParserSummary {
        available: false,
        kind: PARSER_KIND,
        version: PARSER_VERSION,
        source: VALIDATION_PARSER_SOURCE,
        raw_output_exposed: false,
        limitations: PARSER_LIMITATIONS,
        reason: Some(VALIDATION_OUTPUT_METADATA_ABSENT_REASON),
    }
}

fn parser_available() -> ValidationParserSummary {
    ValidationParserSummary {
        available: true,
        kind: PARSER_KIND,
        version: PARSER_VERSION,
        source: VALIDATION_PARSER_SOURCE,
        raw_output_exposed: false,
        limitations: PARSER_LIMITATIONS,
        reason: None,
    }
}

fn parser_summary_for_events(events: &[ValidationEvent]) -> ValidationParserSummary {
    if events.iter().any(|event| event.diagnostics.is_some()) {
        parser_available()
    } else {
        parser_unavailable()
    }
}

fn validation_diagnostics_from_summary(
    finished: &SessionEvent,
    adapter: &dyn ValidationEvidenceProfile,
) -> Option<ValidationDiagnostics> {
    let (stdout_excerpt, stderr_excerpt, truncated) = validation_output_excerpts(finished)?;
    Some(adapter.parse(stdout_excerpt, stderr_excerpt, truncated))
}

fn validation_output_excerpts(finished: &SessionEvent) -> Option<(&str, &str, bool)> {
    let summary = finished.validation_output_summary.as_ref()?.as_object()?;
    let stdout_excerpt = summary
        .get("stdout_tail_excerpt")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let stderr_excerpt = summary
        .get("stderr_tail_excerpt")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let truncated = summary
        .get("stdout_truncated")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || summary
            .get("stderr_truncated")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    Some((stdout_excerpt, stderr_excerpt, truncated))
}

fn validation_test_run_metadata(
    finished: &SessionEvent,
    adapter: Option<&dyn ValidationEvidenceProfile>,
    diagnostics: Option<&ValidationDiagnostics>,
) -> (
    Option<bool>,
    Option<u64>,
    Option<u64>,
    Option<u64>,
    Option<bool>,
) {
    let summary = finished.validation_output_summary.as_ref();
    let explicit_test_metadata = summary.is_some_and(|value| {
        [
            "tests_detected",
            "tests_run_count",
            "tests_passed",
            "tests_failed",
            "zero_tests_run",
        ]
        .into_iter()
        .any(|field| value.get(field).is_some())
    });
    if !adapter.is_some_and(ValidationEvidenceProfile::reports_test_run_metadata)
        && !explicit_test_metadata
    {
        return (None, None, None, None, None);
    }
    let parsed_test_summary = diagnostics.and_then(|value| value.test_summary.as_ref());
    let truncated = summary
        .and_then(|value| value.get("stdout_truncated"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || summary
            .and_then(|value| value.get("stderr_truncated"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
    let parsed_passed = (!truncated)
        .then(|| parsed_test_summary.and_then(|value| value.passed))
        .flatten();
    let parsed_failed = (!truncated)
        .then(|| parsed_test_summary.and_then(|value| value.failed))
        .flatten();
    let parsed_ignored = (!truncated)
        .then(|| parsed_test_summary.and_then(|value| value.ignored))
        .flatten();
    // Go's structured test count includes skipped tests, while Cargo's canonical
    // count intentionally remains passed + failed. Reconcile each tool against
    // the same semantics used by its structured Job projection.
    let include_ignored = finished.tool_name == "go_test";
    let component_tests_run = |passed: Option<u64>, failed: Option<u64>| match (passed, failed) {
        (Some(passed), Some(failed)) => {
            let run = passed.saturating_add(failed);
            if include_ignored {
                parsed_ignored.map(|ignored| run.saturating_add(ignored))
            } else {
                Some(run)
            }
        }
        _ => None,
    };
    let parsed_tests_run = component_tests_run(parsed_passed, parsed_failed);
    let tests_detected = summary
        .and_then(|value| value.get("tests_detected"))
        .and_then(Value::as_bool)
        .or_else(|| Some(parsed_test_summary.is_some()));

    let explicit_tests_run_field = summary.and_then(|value| value.get("tests_run_count"));
    let explicit_tests_passed_field = summary.and_then(|value| value.get("tests_passed"));
    let explicit_tests_failed_field = summary.and_then(|value| value.get("tests_failed"));
    let explicit_zero_tests_field = summary.and_then(|value| value.get("zero_tests_run"));
    if [
        explicit_tests_run_field,
        explicit_tests_passed_field,
        explicit_tests_failed_field,
        explicit_zero_tests_field,
    ]
    .into_iter()
    .flatten()
    .any(Value::is_null)
    {
        return (tests_detected, None, None, None, None);
    }

    let explicit_tests_run = explicit_tests_run_field.and_then(Value::as_u64);
    let explicit_tests_passed = explicit_tests_passed_field.and_then(Value::as_u64);
    let explicit_tests_failed = explicit_tests_failed_field.and_then(Value::as_u64);
    let explicit_zero_tests = explicit_zero_tests_field.and_then(Value::as_bool);
    let explicit_component_run = component_tests_run(explicit_tests_passed, explicit_tests_failed);
    let explicit_coherent = match (explicit_tests_run, explicit_component_run) {
        (Some(run), Some(component_run)) => run == component_run,
        _ => true,
    } && match (
        explicit_tests_run.or(explicit_component_run),
        explicit_zero_tests,
    ) {
        (Some(run), Some(zero)) => zero == (run == 0),
        _ => true,
    } && !(explicit_zero_tests == Some(true)
        && (explicit_tests_passed.is_some_and(|count| count > 0)
            || explicit_tests_failed.is_some_and(|count| count > 0)));

    let sources_agree = [
        (explicit_tests_run, parsed_tests_run),
        (explicit_tests_passed, parsed_passed),
        (explicit_tests_failed, parsed_failed),
    ]
    .into_iter()
    .all(|(explicit, parsed)| match (explicit, parsed) {
        (Some(explicit), Some(parsed)) => explicit == parsed,
        _ => true,
    });
    if !explicit_coherent || !sources_agree {
        return (tests_detected, None, None, None, None);
    }

    let tests_passed = explicit_tests_passed.or(parsed_passed);
    let tests_failed = explicit_tests_failed.or(parsed_failed);
    let tests_run_count = explicit_tests_run
        .or(explicit_component_run)
        .or(parsed_tests_run);
    let zero_tests_run = explicit_zero_tests.or_else(|| tests_run_count.map(|count| count == 0));
    let component_run = component_tests_run(tests_passed, tests_failed);
    if matches!((tests_run_count, component_run), (Some(run), Some(component_run)) if run != component_run)
        || (zero_tests_run == Some(true)
            && (tests_run_count.is_some_and(|count| count > 0)
                || tests_passed.is_some_and(|count| count > 0)
                || tests_failed.is_some_and(|count| count > 0)))
    {
        return (tests_detected, None, None, None, None);
    }
    (
        tests_detected,
        tests_run_count,
        tests_passed,
        tests_failed,
        zero_tests_run,
    )
}

fn cargo_test_zero_tests_success(event: &ValidationEvent) -> bool {
    event.adapter_tool_identity == Some("cargo_test")
        && event.validation_passed
        && event.tests_run_count == Some(0)
        && event.zero_tests_run == Some(true)
}

fn to_value(summary: ValidationSummary) -> Value {
    // Every field uses an infallible JSON representation. A programming error
    // must not become a successful-looking report with zero failure counts.
    serde_json::to_value(summary).expect("typed validation summary serializes")
}

fn is_false(value: &bool) -> bool {
    !*value
}
