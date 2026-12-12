use super::RunnerCapabilityRequirement::CodingAgentRuns;
use super::ToolVisibility::ModelVisible;
use super::{
    control_def, model_spec, permission_risk, require_all_scopes, ToolDeclaration, ToolDefinition,
    PERMISSION_RISK_JOB, PERMISSION_RISK_WRITE, TOOL_CATEGORY_AGENT_TASK,
};
use crate::metadata::{
    ToolPathHint::None as NoPath,
    ToolRisk::{JobRun, Read, WorkflowManage},
    CODING_AGENT_RUN, COMMUNICATION_MANAGE, COMMUNICATION_READ, TOOL_PROVIDER_RUNNER,
};
use webcodex_core::authority::{COMMUNICATION_MANAGE_SCOPES, COMMUNICATION_READ_SCOPES};

const TASK_MUTATION_AUDIT: super::ToolAuditPolicy = super::ToolAuditPolicy::typed_fields(&[
    super::ToolAuditResultField::pointer("task_id", "/task/summary/task_id"),
    super::ToolAuditResultField::pointer("state", "/task/summary/state"),
    super::ToolAuditResultField::pointer("assignee_agent_id", "/task/summary/assignee_agent_id"),
    super::ToolAuditResultField::value("created"),
    super::ToolAuditResultField::value("replayed"),
    super::ToolAuditResultField::value("state_changed"),
    super::ToolAuditResultField::value("error_kind"),
]);

const ATTEMPT_MUTATION_AUDIT: super::ToolAuditPolicy = super::ToolAuditPolicy::typed_fields(&[
    super::ToolAuditResultField::pointer("task_id", "/task/task_id"),
    super::ToolAuditResultField::pointer("task_state", "/task/state"),
    super::ToolAuditResultField::pointer("attempt_id", "/attempt/attempt_id"),
    super::ToolAuditResultField::pointer("attempt_number", "/attempt/attempt_number"),
    super::ToolAuditResultField::pointer("attempt_state", "/attempt/state"),
    super::ToolAuditResultField::pointer(
        "controller_generation",
        "/attempt/attempt_controller_generation",
    ),
    super::ToolAuditResultField::value("replayed"),
    super::ToolAuditResultField::value("state_changed"),
    super::ToolAuditResultField::value("error_kind"),
]);

const CODING_RUN_AUDIT: super::ToolAuditPolicy = super::ToolAuditPolicy::typed_fields(&[
    super::ToolAuditResultField::value("task_id"),
    super::ToolAuditResultField::value("attempt_id"),
    super::ToolAuditResultField::value("run_id"),
    super::ToolAuditResultField::value("project"),
    super::ToolAuditResultField::value("provider_id"),
    super::ToolAuditResultField::value("dispatch_state"),
    super::ToolAuditResultField::value("run_state"),
    super::ToolAuditResultField::value("execution_state"),
    super::ToolAuditResultField::value("execution_status"),
    super::ToolAuditResultField::value("execution_recovery"),
    super::ToolAuditResultField::value("task_state"),
    super::ToolAuditResultField::value("attempt_state"),
    super::ToolAuditResultField::value("replayed"),
    super::ToolAuditResultField::value("state_changed"),
    super::ToolAuditResultField::value("error_kind"),
]);

pub(super) const DEFINITIONS: &[ToolDefinition] = &[
    require_all_scopes(
        model_spec(
            control_def(
                "create_agent_task",
                TASK_MUTATION_AUDIT,
                ModelVisible,
                TOOL_CATEGORY_AGENT_TASK,
                super::ToolSemanticContract {
                    effect: super::ToolEffect::Mutate,
                    risk: WorkflowManage,
                    approval: super::ToolApprovalPolicy::Standard,
                    idempotency: super::ToolIdempotency::Keyed,
                },
                Some(COMMUNICATION_MANAGE),
                false,
            ),
            "Create explicit durable Agent work independent from windows, Endpoints, Conversation Messages, Workflow Sessions, Connector Tasks, Projects, and execution backends. Optional source/project fields are correlation only. Exact keyed replay returns the same Task.",
        ),
        COMMUNICATION_MANAGE_SCOPES,
    ),
    require_all_scopes(
        model_spec(
            control_def(
                "list_agent_tasks",
                super::ToolAuditPolicy::typed_fields(&[
                    super::ToolAuditResultField::value("total_count"),
                    super::ToolAuditResultField::array_len("returned_count", "tasks"),
                    super::ToolAuditResultField::value("offset"),
                    super::ToolAuditResultField::value("next_offset"),
                    super::ToolAuditResultField::value("truncated"),
                    super::ToolAuditResultField::value("error_kind"),
                ]),
                ModelVisible,
                TOOL_CATEGORY_AGENT_TASK,
                super::ToolSemanticContract {
                    effect: super::ToolEffect::Observe,
                    risk: Read,
                    approval: super::ToolApprovalPolicy::None,
                    idempotency: super::ToolIdempotency::PureRead,
                },
                Some(COMMUNICATION_READ),
                false,
            ),
            "List bounded AgentTasks owned by the current communication principal, optionally filtered by assignee. Returns latest Attempt state without instruction bodies or attempt fences; a live latest Attempt may include its principal-scoped attempt_ref so heartbeat/completion recovery does not require retaining the fence. Lease state is derived from durable Server-time truth.",
        ),
        COMMUNICATION_READ_SCOPES,
    ),
    require_all_scopes(
        model_spec(
            control_def(
                "read_agent_task",
                super::ToolAuditPolicy::typed_fields(&[
                    super::ToolAuditResultField::pointer("task_id", "/task/summary/task_id"),
                    super::ToolAuditResultField::pointer("state", "/task/summary/state"),
                    super::ToolAuditResultField::pointer("assignee_agent_id", "/task/summary/assignee_agent_id"),
                    super::ToolAuditResultField::pointer("latest_attempt_id", "/task/summary/latest_attempt/attempt_id"),
                    super::ToolAuditResultField::pointer("latest_attempt_state", "/task/summary/latest_attempt/state"),
                    super::ToolAuditResultField::pointer("latest_attempt_number", "/task/summary/latest_attempt/attempt_number"),
                    super::ToolAuditResultField::pointer("controller_generation", "/task/summary/latest_attempt/attempt_controller_generation"),
                    super::ToolAuditResultField::value("error_kind"),
                ]),
                ModelVisible,
                TOOL_CATEGORY_AGENT_TASK,
                super::ToolSemanticContract {
                    effect: super::ToolEffect::Observe,
                    risk: Read,
                    approval: super::ToolApprovalPolicy::None,
                    idempotency: super::ToolIdempotency::PureRead,
                },
                Some(COMMUNICATION_READ),
                false,
            ),
            "Read one exact owned durable AgentTask with its bounded instruction and latest Attempt metadata. A live latest Attempt may include its principal-scoped attempt_ref for heartbeat/completion recovery; the response never returns attempt_fence, credentials, Conversation bodies, or Project authority.",
        ),
        COMMUNICATION_READ_SCOPES,
    ),
    require_all_scopes(
        permission_risk(
            model_spec(
            control_def(
                "assign_agent_task",
                TASK_MUTATION_AUDIT,
                ModelVisible,
                TOOL_CATEGORY_AGENT_TASK,
                super::ToolSemanticContract {
                    effect: super::ToolEffect::Mutate,
                    risk: WorkflowManage,
                    approval: super::ToolApprovalPolicy::Standard,
                    idempotency: super::ToolIdempotency::DesiredState,
                },
                Some(COMMUNICATION_MANAGE),
                true,
            ),
            "Explicitly assign or reassign an owned AgentTask to an owned durable Agent. A live unexpired Attempt fences reassignment; lease expiry never transfers work automatically. Assignment grants no Project or executor authority.",
            ),
            PERMISSION_RISK_WRITE,
        ),
        COMMUNICATION_MANAGE_SCOPES,
    ),
    require_all_scopes(
        model_spec(
            control_def(
                "start_agent_task_attempt",
                ATTEMPT_MUTATION_AUDIT,
                ModelVisible,
                TOOL_CATEGORY_AGENT_TASK,
                super::ToolSemanticContract {
                    effect: super::ToolEffect::Mutate,
                    risk: WorkflowManage,
                    approval: super::ToolApprovalPolicy::Standard,
                    idempotency: super::ToolIdempotency::Keyed,
                },
                Some(COMMUNICATION_MANAGE),
                false,
            ),
            "Atomically claim execution ownership for the explicit current AgentTask assignee. Creates one leased fenced AgentTaskAttempt only; it does not dispatch CodingAgentRun, Job, shell, model, Wake, Endpoint, or Workflow Session work. Exact keyed retry returns the original Attempt, fence, and attempt_ref.",
        ),
        COMMUNICATION_MANAGE_SCOPES,
    ),
    require_all_scopes(
        permission_risk(
            model_spec(
                control_def(
                    "start_agent_task_endpoint_continuation",
                    super::ToolAuditPolicy::typed_fields(&[
                        super::ToolAuditResultField::pointer("task_id", "/execution/task_id"),
                        super::ToolAuditResultField::pointer("attempt_id", "/execution/attempt_id"),
                        super::ToolAuditResultField::pointer("wake_id", "/execution/wake_id"),
                        super::ToolAuditResultField::pointer("wake_state", "/execution/wake_state"),
                        super::ToolAuditResultField::pointer("endpoint_id", "/execution/endpoint_id"),
                        super::ToolAuditResultField::pointer("endpoint_controller_generation", "/execution/endpoint_controller_generation"),
                        super::ToolAuditResultField::value("replayed"),
                        super::ToolAuditResultField::value("state_changed"),
                        super::ToolAuditResultField::value("error_kind"),
                    ]),
                    ModelVisible,
                    TOOL_CATEGORY_AGENT_TASK,
                    super::ToolSemanticContract {
                        effect: super::ToolEffect::Execute,
                        risk: WorkflowManage,
                        approval: super::ToolApprovalPolicy::Standard,
                        idempotency: super::ToolIdempotency::FencedReplay,
                    },
                    Some(COMMUNICATION_MANAGE),
                    true,
                ),
                "Select the Agent Endpoint continuation backend for the exact latest unexpired fenced AgentTaskAttempt. Pass attempt_ref or the exact task, attempt, assignee, fence, and controller generation. This call never chooses an Endpoint: it durably creates/replays one Task-origin Wake with a nullable carrier, then the existing event-driven continuation controller dispatches only when a current wake-capable Endpoint later claims it. TaskAttempt and Endpoint leases remain independent; no synthetic Conversation Message or Inbox Delivery is created. The ref is not authority. Coding-run, heartbeat, and completion accept this ref or the explicit tuple. For a standalone Task or independently assigned Goal worker, after Jobs finish and effects reconcile, handoff=true yields its exact current consumed unpinned Attempt. Protected Goal workers must pass their original attempt_ref and the runtime checks exact Project authorization and quiescence; worker handoff does not change the Goal plan. An active Goal's controller Task MUST instead use checkpoint_goal with handoff_attempt_ref before ending every unfinished turn. This atomically revokes the old Attempt, creates its sole successor and queues a fresh Wake without completing the Task. Exact replay returns the same successor. Stop issuing work after successful handoff; a new model turn must consume the new Wake before acting. A pending Wake is not a Host receipt.",
            ),
            PERMISSION_RISK_WRITE,
        ),
        COMMUNICATION_MANAGE_SCOPES,
    ),
    permission_risk(
        model_spec(
            require_all_scopes(
                ToolDeclaration {
                    name: "start_agent_task_coding_run",
                    audit: CODING_RUN_AUDIT,
                    visibility: ModelVisible,
                    category: TOOL_CATEGORY_AGENT_TASK,
                    runner_capability: Some(CodingAgentRuns),
                    provider_id: TOOL_PROVIDER_RUNNER,
                    semantic: super::ToolSemanticContract {
                        effect: super::ToolEffect::Execute,
                        risk: JobRun,
                        approval: super::ToolApprovalPolicy::Standard,
                        idempotency: super::ToolIdempotency::FencedReplay,
                    },
                    required_scope: Some(CODING_AGENT_RUN),
                    requires_project: true,
                    path_hint: NoPath,
                    destructive: true,
                    shell_like: false,
                    session_evidence: super::ToolSessionEvidencePolicy::NONE,
                }.define(),
                &[
                    COMMUNICATION_READ,
                    COMMUNICATION_MANAGE,
                    CODING_AGENT_RUN,
                    webcodex_core::authority::SCOPE_PROJECT_WRITE,
                ],
            ),
            "Explicitly dispatch the exact latest unexpired fenced AgentTaskAttempt to its one durable CodingAgentRun backend. Pass attempt_ref or the full task, attempt, assignee, fence, and controller generation tuple, never both. Project and provider remain explicit and independently authorized; the ref grants no authority and never retargets. The Server derives the backend replay identity from the Attempt and uses AgentTask.instruction; the supplied Project must match referenced_project_id and is independently re-authorized through normal CodingAgent admission. Durable binding and outcome-unknown fencing precede external dispatch, so uncertain retries never mint replacement work.",
        ),
        PERMISSION_RISK_JOB,
    ),
    permission_risk(
        model_spec(
            require_all_scopes(
                ToolDeclaration {
                    name: "reconcile_agent_task_coding_run",
                    audit: CODING_RUN_AUDIT,
                    visibility: ModelVisible,
                    category: TOOL_CATEGORY_AGENT_TASK,
                    runner_capability: None,
                    provider_id: TOOL_PROVIDER_RUNNER,
                    semantic: super::ToolSemanticContract {
                        effect: super::ToolEffect::Mutate,
                        risk: WorkflowManage,
                        approval: super::ToolApprovalPolicy::None,
                        idempotency: super::ToolIdempotency::DesiredState,
                    },
                    required_scope: Some(COMMUNICATION_MANAGE),
                    requires_project: false,
                    path_hint: NoPath,
                    destructive: true,
                    shell_like: false,
                    session_evidence: super::ToolSessionEvidencePolicy::NONE,
                }.define(),
                &[COMMUNICATION_READ, COMMUNICATION_MANAGE, CODING_AGENT_RUN],
            ),
            "Reconcile only the exact CodingAgentRun already durably bound to one owned AgentTaskAttempt. It never starts execution, chooses a provider, changes intent, or requires the old browser's Attempt fence. Authoritative Completed/Failed/Cancelled truth can terminalize the exact latest bound Attempt even after its ordinary lease expires; Lost remains outcome_unknown.",
        ),
        PERMISSION_RISK_WRITE,
    ),
    require_all_scopes(
        permission_risk(
            model_spec(
            control_def(
                "heartbeat_agent_task_attempt",
                ATTEMPT_MUTATION_AUDIT,
                ModelVisible,
                TOOL_CATEGORY_AGENT_TASK,
                super::ToolSemanticContract {
                    effect: super::ToolEffect::Mutate,
                    risk: WorkflowManage,
                    approval: super::ToolApprovalPolicy::Standard,
                    idempotency: super::ToolIdempotency::NonIdempotent,
                },
                Some(COMMUNICATION_MANAGE),
                true,
            ),
            "Renew only the exact latest unexpired AgentTaskAttempt. Pass attempt_ref or the exact task, attempt, assignee, fence, and controller generation, not both. The ref is not authority. Without active-turn proof this is the ordinary Server-owned 60-second heartbeat window. Supplying the paired exact consumed A4b Wake id + consume token proves the same online model-turn lineage and permits only another bounded Server-owned 30-minute reservation; callers cannot choose duration or expiry. Long A4b work must explicitly renew before expiry: App polling, Window activity, Endpoint heartbeat, Goal liveness, and ordinary model/tool traffic never renew the Attempt automatically. The proof grants no authority, and expired, superseded, wrong-generation, wrong-fence, unconsumed, or mismatched proofs fail closed without revival.",
            ),
            PERMISSION_RISK_WRITE,
        ),
        COMMUNICATION_MANAGE_SCOPES,
    ),
    require_all_scopes(
        permission_risk(
            model_spec(
            control_def(
                "complete_agent_task_attempt",
                ATTEMPT_MUTATION_AUDIT,
                ModelVisible,
                TOOL_CATEGORY_AGENT_TASK,
                super::ToolSemanticContract {
                    effect: super::ToolEffect::Mutate,
                    risk: WorkflowManage,
                    approval: super::ToolApprovalPolicy::Standard,
                    idempotency: super::ToolIdempotency::Keyed,
                },
                Some(COMMUNICATION_MANAGE),
                true,
            ),
            "Commit terminal success or failure only from the exact latest unexpired AgentTaskAttempt. Pass attempt_ref or the exact task, attempt, assignee, fence, and controller generation, not both. The ref is not authority. Completion is independently keyed: exact retry replays once, changed reuse conflicts, and stale Attempts cannot write Task truth.",
            ),
            PERMISSION_RISK_WRITE,
        ),
        COMMUNICATION_MANAGE_SCOPES,
    ),
];
