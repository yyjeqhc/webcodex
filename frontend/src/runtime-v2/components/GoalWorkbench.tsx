import { useFlowingSelection } from "../../ui/useFlowingSelection.js";
import { displayProjectPath } from "../../ui/projectPresentation.js";
import {
  Activity,
  ArrowRight,
  ArrowUpRight,
  Bot,
  Check,
  CircleDot,
  Clock3,
  Flag,
  GitMerge,
  ListChecks,
  Monitor,
  RefreshCw,
  Search,
  TerminalSquare,
  Users,
} from "lucide-react";
import { Progress, SegmentedControl, Stepper, TextInput } from "@mantine/core";
import { useMemo, useRef, useState } from "react";
import type { RuntimeLanguage } from "../../runtime_i18n.js";
import { translate } from "../../runtime_i18n.js";
import type { RuntimeV2Client } from "../api/client.js";
import { absoluteTime, projectDisplayName, relativeTime, shortId } from "../model/format.js";
import type { GoalDetailResponse, GoalListItem, GoalTask, GoalWait } from "../model/goals.js";
import type { ProjectRow } from "../model/types.js";
import { ProjectPicker } from "../../ui/ProjectPicker.js";
import { useGoalWorkspace } from "../state/useGoalWorkspace.js";
import { IconButton } from "./ui/IconButton.js";
import type { SessionLocation } from "../state/useSessionWorkspace.js";

export type WorkSurface = "goals" | "windows" | "session";
type WorkSurfaceTab = "goals" | "windows";

type Props = {
  client: RuntimeV2Client;
  language: RuntimeLanguage;
  projects: ProjectRow[];
  onOpenSession: (location: SessionLocation) => void;
  onOpenAgent: (agentId: string) => void;
  onOpenWindow: (windowKey: string) => void;
  onUnauthorized: () => void;
};

function lifecycleClass(lifecycle: string): string {
  return lifecycle === "active" ? "active" : lifecycle === "completed" ? "completed" : "cancelled";
}

function taskTone(task: GoalTask): string {
  const state = task.summary.state.toLowerCase();
  if (/succeed|complete/.test(state)) return "good";
  if (/fail|expire|cancel/.test(state)) return "warn";
  if (/active|running|leased|ready/.test(state)) return "active";
  return "quiet";
}

function continuationConditionsLabel(continuity: GoalDetailResponse["goal_plan"]["continuity"]): string {
  if (continuity.state === "not_applicable") return "Not applicable";
  if (continuity.state === "not_configured") return "Not configured";
  return continuity.production_auto_resume_available ? "Ready · not a guarantee" : "Not ready · continue manually";
}

function executionObservationLabel(state: string | null | undefined): string {
  switch (state) {
    case "consumed_attempt_expired": return "Consumed Attempt expired · handoff unconfirmed";
    case "unconsumed_recovery_exhausted": return "Wake retry limit reached · owner action required";
    case "consumed_recovery_exhausted": return "Consumed turn retry limit reached · reconcile before resuming";
    case "external_dependency_blocked": return "External dependency blocked · verify before resuming";
    case "project_admission_blocked": return "Project admission blocked";
    case "attempt_expired": return "Attempt lease expired";
    case "wake_unconsumed": return "Wake consumption unconfirmed";
    case "awaiting_host": return "Awaiting Host";
    case "checkpoint_overdue": return "Checkpoint overdue · execution end unconfirmed";
    case "no_observed_start": return "No observed execution start";
    case "no_recent_execution_evidence": return "No recent execution evidence";
    case "recent_execution_evidence": return "Recent execution evidence";
    case "active_project_jobs": return "Active project jobs · not Attempt-specific";
    case "awaiting_evidence": return "Awaiting execution evidence";
    default: return "Execution evidence unavailable";
  }
}

function waitLabel(wait: GoalWait): string {
  return `${wait.mode.toUpperCase()} ${wait.match_count} / ${wait.source_count}`;
}

function WorkSurfaceSwitch({
  surface,
  onSurfaceChange,
  language,
}: {
  surface: WorkSurface;
  onSurfaceChange: (surface: WorkSurface) => void;
  language: RuntimeLanguage;
}) {
  const t = (value: string) => translate(value, language);
  const surfaceRef = useRef<HTMLDivElement | null>(null);
  useFlowingSelection(surfaceRef, surface, {
    variant: "filled",
    itemSelector: ".mantine-SegmentedControl-label",
    selectedSelector: ".mantine-SegmentedControl-label[data-active]",
  });
  return <SegmentedControl<WorkSurfaceTab>
    ref={surfaceRef}
    styles={{ indicator: { display: "none" } }}
    className="work-surface-control"
    aria-label={t("Work level")}
    value={surface === "goals" ? "goals" : "windows"}
    onChange={(value) => onSurfaceChange(value)}
    data={[
      { value: "goals", label: <span className="work-surface-label"><Flag size={13} />{t("Goals")}</span> },
      { value: "windows", label: <span className="work-surface-label"><Activity size={13} />{t("Activity")}</span> },
    ]}
    size="xs"
    radius="md"
    withItemsBorders={false}
  />;
}

export { WorkSurfaceSwitch };

export function GoalWorkbench({
  client,
  language,
  projects,
  onOpenSession,
  onOpenAgent,
  onOpenWindow,
  onUnauthorized,
}: Props) {
  const t = (value: string) => translate(value, language);
  const state = useGoalWorkspace(client, true, onUnauthorized);
  const [search, setSearch] = useState("");
  const [projectFilter, setProjectFilter] = useState("");
  const filtered = useMemo(() => {
    const query = search.trim().toLowerCase();
    return state.goals.filter((goal) => {
      if (projectFilter && !goal.project_ids.includes(projectFilter)) return false;
      if (!query) return true;
      return [
        goal.title,
        goal.goal_id,
        goal.current_step_title || "",
        goal.progress_summary || "",
        ...goal.project_ids,
      ].some((value) => value.toLowerCase().includes(query));
    });
  }, [projectFilter, search, state.goals]);
  const active = filtered.filter((goal) => goal.lifecycle === "active");
  const history = filtered.filter((goal) => goal.lifecycle !== "active");
  const detail = state.detail;
  const controllerId = detail?.goal.controller_agent_id || detail?.goal_plan.controller_agent_id || "";
  const controller = controllerId ? detail?.agents.find((agent) => agent.agent_id === controllerId) : undefined;

  const renderGoalRow = (goal: GoalListItem) => (
    <button
      type="button"
      className={"goal-list-row " + (state.selectedGoalId === goal.goal_id ? "selected" : "")}
      data-testid={"goal-row-" + goal.goal_id}
      aria-current={state.selectedGoalId === goal.goal_id ? "true" : undefined}
      onClick={() => state.selectGoal(goal.goal_id)}
      key={goal.goal_id}
    >
      <span className={"goal-list-icon " + lifecycleClass(goal.lifecycle)}><Flag size={14} /></span>
      <span className="goal-list-copy">
        <strong>{goal.title}</strong>
        <small>{goal.current_step_title || goal.progress_summary || t(goal.lifecycle)}</small>
        <span className="goal-list-projects">
          {goal.project_ids.slice(0, 2).map((projectId) => (
            <em key={projectId}>{projectDisplayName(projects.find((project) => project.id === projectId)?.name, projectId)}</em>
          ))}
          {goal.project_ids.length > 2 && <em>+{goal.project_ids.length - 2}</em>}
        </span>
      </span>
      <span className="goal-list-progress">
        <strong>{goal.completed_step_count}/{goal.total_step_count}</strong>
        <small>{relativeTime(goal.updated_at_unix_ms)}</small>
      </span>
    </button>
  );

  return (
    <div className="work-layout goal-work-layout">
      <aside className="work-list-panel goal-list-panel">
        <div className="work-list-header goal-list-header">
          <div><span className="eyebrow">{t("Durable work")}</span><h1>{t("Work")}</h1></div>
          <IconButton label={t("Refresh")} onClick={state.refresh}><RefreshCw size={16} /></IconButton>
        </div>
        <div className="goal-list-filters">
          <TextInput type="search" aria-label={t("Search Goals")} leftSection={<Search size={14} />}
            value={search} onChange={(event) => setSearch(event.currentTarget.value)} placeholder={t("Search Goals…")} />
          <ProjectPicker label={t("Filter Goals by Project")} allLabel={t("All Projects")} emptyLabel={t("No matching projects")} searchLabel={t("Search projects")}
            value={projectFilter} onChange={setProjectFilter} options={projects.map((project) => ({ value: project.id, label: projectDisplayName(project.name, project.id, project.path), detail: displayProjectPath(project.path) }))} />
        </div>
        <div className="work-list-scroll goal-list-scroll">
          {state.truncated && <div className="inventory-note">{t("Goal inventory is bounded by the durable store.")}</div>}
          {!!active.length && <section className="work-group"><div className="work-group-heading"><span>{t("Active Goals")}</span><small>{active.length}</small></div><div className="work-group-list">{active.map(renderGoalRow)}</div></section>}
          {!!history.length && <section className="work-group"><div className="work-group-heading"><span>{t("Goal history")}</span><small>{history.length}</small></div><div className="work-group-list">{history.map(renderGoalRow)}</div></section>}
          {state.availability === "loading" && <div className="empty-inline">{t("Loading Goals…")}</div>}
          {(state.availability === "error" || state.availability === "stale") && <div className="inventory-note" role="status">{t(state.availability === "stale" ? "Goal refresh failed; previous data retained." : "Goals could not be loaded. Refresh to retry.")}</div>}
          {state.availability === "denied" && <div className="empty-inline">{t("Goals require communication and Project read access.")}</div>}
          {state.availability === "available" && !filtered.length && <div className="empty-panel"><Flag size={18} /><strong>{t("No matching Goals")}</strong></div>}
        </div>
      </aside>

      <main className="goal-main ui-workbench-surface">
        {detail ? (
          <GoalDetail
            detail={detail}
            language={language}
            controller={controller}
            onOpenSession={onOpenSession}
            onOpenAgent={onOpenAgent}
            onOpenWindow={onOpenWindow}
          />
        ) : (
          <div className="empty-work">
            <Flag size={23} />
            <h2>{t(state.detailAvailability === "loading" ? "Loading Goal…" : state.detailAvailability === "denied" ? "Goal details are not available with this access key." : state.detailAvailability === "error" ? "Goal details could not be loaded." : "Select a Goal")}</h2>
            {state.detailAvailability === "error" && <button type="button" className="text-button" onClick={state.refresh}>{t("Refresh")}</button>}
          </div>
        )}
      </main>

      <aside className="inspector goal-inspector">
        <div className="inspector-header"><div><strong>{t("Goal context")}</strong></div></div>
        <div className="inspector-content">
          {detail && <GoalInspector detail={detail} controller={controller} language={language} onOpenAgent={onOpenAgent} />}
        </div>
      </aside>
    </div>
  );
}

function GoalDetail({
  detail,
  language,
  controller,
  onOpenSession,
  onOpenAgent,
  onOpenWindow,
}: {
  detail: GoalDetailResponse;
  language: RuntimeLanguage;
  controller: GoalDetailResponse["agents"][number] | undefined;
  onOpenSession: (location: SessionLocation) => void;
  onOpenAgent: (agentId: string) => void;
  onOpenWindow: (windowKey: string) => void;
}) {
  const t = (value: string) => translate(value, language);
  const plan = detail.goal_plan;
  const firstUnfinishedStep = plan.steps.findIndex((step) => step.status !== "completed");
  const activeStep = firstUnfinishedStep === -1 ? plan.steps.length : firstUnfinishedStep;
  const continuity = plan.continuity;
  const activity = plan.activity;
  return (
    <>
      <header className="goal-detail-header">
        <div className="goal-detail-heading">
          <div className="breadcrumbs"><span>{t("Goal")}</span><span>/</span><span>{shortId(plan.goal_id)}</span></div>
          <h2>{plan.title}</h2>
        </div>
        <div className="goal-header-meta">
          <span className={"goal-lifecycle-pill " + lifecycleClass(plan.lifecycle)}><CircleDot size={11} /> {t(plan.lifecycle)}</span>
          <time>{absoluteTime(plan.updated_at_unix_ms)}</time>
        </div>
      </header>
      <div className="goal-detail-scroll">
        <div className="goal-detail-measure">
          <section className="goal-progress-card">
            <div className="goal-progress-head">
              <span><ListChecks size={17} /></span>
              <div><strong>{t("Plan")}</strong><small>{plan.completed_step_count} / {plan.total_step_count} {t("steps completed")}</small></div>
              <strong>{plan.total_step_count ? Math.round(plan.completed_step_count / plan.total_step_count * 100) : 0}%</strong>
            </div>
            <Progress className="goal-plan-progress" aria-label={t("Plan")}
              value={plan.total_step_count ? plan.completed_step_count / plan.total_step_count * 100 : 0}
              size={4} radius="xl" transitionDuration={200} />
            <Stepper className="goal-plan-stepper" orientation="vertical" active={activeStep}
              iconSize={30} size="sm" allowNextStepsSelect={false}
              completedIcon={<Check size={16} strokeWidth={2} aria-hidden="true" />}
              progressIcon={<ArrowRight size={16} strokeWidth={2} aria-hidden="true" />}>
              {plan.steps.map((step, index) => (
                <Stepper.Step key={step.id} data-testid={"goal-step-" + step.id}
                  data-goal-status={step.status}
                  color={step.status === "completed" ? "var(--ui-success)" : "var(--ui-accent)"}
                  icon={index + 1} progressIcon={step.status === "in_progress" ? <ArrowRight size={16} strokeWidth={2} aria-hidden="true" /> : index + 1}
                  label={step.title} description={`${step.id} · ${t(step.status)}`}
                  aria-disabled="true" />
              ))}
            </Stepper>
            {plan.progress_summary && <p className="goal-progress-summary">{plan.progress_summary}</p>}
          </section>

          <div className="goal-status-grid" aria-label={t("Goal activity")}>
            <section className="goal-status-card">
              <div className="goal-section-title"><Bot size={16} /><strong>{t("Controller")}</strong></div>
              {controller ? (
                <button className="goal-link-card" type="button" onClick={() => onOpenAgent(controller.agent_id)}>
                  <span><strong>{controller.display_name || controller.handle}</strong><small>@{controller.handle} · {shortId(controller.agent_id)}</small></span><ArrowUpRight size={14} />
                </button>
              ) : plan.controller_agent_id ? (
                <button className="goal-link-card" type="button" onClick={() => onOpenAgent(plan.controller_agent_id!)}><span><strong>{shortId(plan.controller_agent_id)}</strong><small>{t("Controller identity")}</small></span><ArrowUpRight size={14} /></button>
              ) : <div className="empty-inline compact">{t("No controller configured")}</div>}
              <div className="goal-status-facts">
                <span>{t("Continuation conditions")}</span><strong>{t(continuationConditionsLabel(continuity))}</strong>
              </div>
              <p>{t("The chat application may require confirmation or delay continuation. Only a confirmed fresh turn proves this continuation ran.")}</p>
            </section>
            <section className="goal-status-card">
              <div className="goal-section-title"><Clock3 size={16} /><strong>{t("Continuity")}</strong></div>
              <strong className={"goal-continuity-state " + continuity.state}>{t(continuity.state)}</strong>
              <p>{t("Host delivery")} · {t(continuity.host_delivery)} &nbsp; {t("Fresh turn")} · {t(continuity.fresh_turn)}</p>
              <div className="goal-status-facts"><span>{t("Last resume")}</span><strong>{absoluteTime(continuity.last_resume_at_unix_ms || undefined)}</strong></div>
            </section>
            <section className="goal-status-card">
              <div className="goal-section-title"><Activity size={16} /><strong>{t("Goal activity")}</strong></div>
              <strong className="goal-continuity-state">{t(activity.state)}</strong>
              <p>{activity.linked_window_count ?? 0} {t("observed Windows")} · {activity.active_meaningful_request_count ?? 0} {t("active requests")}</p>
              <div className="goal-status-facts"><span>{t("Last meaningful work")}</span><strong>{absoluteTime(activity.last_meaningful_activity_at_ms || undefined)}</strong></div>
              {plan.lifecycle === "active" && <div className="goal-status-facts" data-testid="goal-execution-observation">
                <span>{t("Execution observation")}</span><strong>{t(executionObservationLabel(plan.execution_progress))}</strong>
              </div>}
              {plan.lifecycle === "active" && <p>{t("Goal lifecycle and Host delivery do not prove current execution. Missing evidence does not authorize recovery.")}</p>}
            </section>
          </div>

          <GoalSection title={t("Sessions")} icon={<Activity size={16} />} count={detail.sessions.length}>
            <div className="goal-resource-list">
              {detail.sessions.map((session) => (
                <button className="goal-resource-row" type="button" key={session.session_id} onClick={() => onOpenSession({ projectId: session.project_id, projectName: session.project_name || session.project_id, runner: session.client_id, sessionId: session.session_id })}>
                  <span className={"goal-resource-icon " + (session.running_jobs ? "active" : "")}><Activity size={15} /></span>
                  <span><strong>{session.title}</strong><small>{projectDisplayName(session.project_name || undefined, session.project_id)} · {shortId(session.session_id)}</small></span>
                  <span className="goal-resource-state">{session.running_jobs ? `${session.running_jobs} ${t("jobs running")}` : t(session.lifecycle)}</span>
                  <time>{relativeTime(session.updated_at)}</time><ArrowUpRight size={14} />
                </button>
              ))}
              {!detail.sessions.length && <div className="empty-inline">{t("No correlated Sessions")}</div>}
            </div>
          </GoalSection>

          {!!detail.tasks.length && <GoalSection title={t("Workers")} icon={<Users size={16} />} count={detail.tasks.length}>
            <div className="goal-resource-list">
              {detail.tasks.map((task) => <GoalTaskRow key={task.summary.task_id} task={task} language={language} onOpenAgent={onOpenAgent} />)}
            </div>
          </GoalSection>}

          {(detail.waits.length > 0 || detail.waits_truncated) && <GoalSection title={t("Join / fan-in")} icon={<GitMerge size={16} />} count={detail.waits.length}>
            <div className="goal-wait-list">
              {detail.waits.map((wait) => <GoalWaitRow key={wait.wait_id} wait={wait} language={language} />)}
              {detail.waits_truncated && <div className="inventory-note">{t("Goal Wait inventory is bounded.")}</div>}
            </div>
          </GoalSection>}

          {!!detail.windows.length && <GoalSection title={t("Windows")} icon={<Monitor size={16} />} count={detail.windows.length}>
            <div className="goal-resource-list">
              {detail.windows.map((window) => (
                <button className="goal-resource-row" type="button" key={window.client_window_key} onClick={() => onOpenWindow(window.client_window_key)}>
                  <span className={"goal-resource-icon " + (window.active_count ? "active" : "")}><Monitor size={15} /></span>
                  <span><strong>Window {shortId(window.client_window_key)}</strong><small>{window.source} · {window.session_ids.length} {t("linked Sessions")}</small></span>
                  <span className="goal-resource-state">{window.active_count ? `${window.active_count} ${t("active requests")}` : t("Observed")}</span>
                  <time>{absoluteTime(window.last_meaningful_activity_at_ms || window.last_seen_at_ms)}</time><ArrowUpRight size={14} />
                </button>
              ))}
            </div>
          </GoalSection>}
        </div>
      </div>
    </>
  );
}

function GoalSection({ title, icon, count, children }: { title: string; icon: React.ReactNode; count: number; children: React.ReactNode }) {
  return <section className="goal-section"><div className="goal-section-heading"><span>{icon}<strong>{title}</strong></span><small>{count}</small></div>{children}</section>;
}

function GoalTaskRow({ task, language, onOpenAgent }: { task: GoalTask; language: RuntimeLanguage; onOpenAgent: (agentId: string) => void }) {
  const t = (value: string) => translate(value, language);
  return (
    <details className="goal-task-row">
      <summary>
        <span className={"goal-resource-icon " + taskTone(task)}><TerminalSquare size={15} /></span>
        <span><strong>{task.summary.title}</strong><small>{shortId(task.summary.task_id)} · {task.summary.execution_kind || t("No execution binding")}</small></span>
        <span className={"goal-resource-state " + taskTone(task)}>{t(task.summary.state)}</span>
        <time>{relativeTime(task.summary.updated_at_unix_ms)}</time>
      </summary>
      <div className="goal-task-detail">
        <p>{task.instruction}</p>
        <dl>
          <div><dt>{t("Task ID")}</dt><dd><code>{task.summary.task_id}</code></dd></div>
          <div><dt>{t("Execution")}</dt><dd>{task.summary.execution_status || task.summary.execution_kind || "—"}</dd></div>
          <div><dt>{t("Recovery")}</dt><dd>{task.summary.recovery_kind}</dd></div>
        </dl>
        {task.summary.assignee_agent_id && <button className="text-button" type="button" onClick={() => onOpenAgent(task.summary.assignee_agent_id!)}><Bot size={13} /> {t("Open worker Agent")} <ArrowUpRight size={13} /></button>}
      </div>
    </details>
  );
}

function GoalWaitRow({ wait, language }: { wait: GoalWait; language: RuntimeLanguage }) {
  const t = (value: string) => translate(value, language);
  return (
    <details className="goal-wait-row">
      <summary><GitMerge size={15} /><span><strong>{waitLabel(wait)}</strong><small>{shortId(wait.wait_id)} · {t(wait.state)}</small></span><span className="goal-resource-state">{t(wait.mode)}</span></summary>
      <div className="goal-wait-detail">
        <Progress aria-label={t("Join / fan-in")}
          value={wait.source_count ? Math.min(100, wait.match_count / wait.source_count * 100) : 0}
          size={4} radius="xl" transitionDuration={200} />
        {wait.sources.map((source) => {
          const match = wait.matches.find((entry) => entry.task_id === source.task_id);
          return <div className="goal-wait-source" key={source.task_id}><span>{match ? <Check size={13} /> : <CircleDot size={13} />}</span><code>{shortId(source.task_id)}</code><small>{match ? t(match.terminal_task_state) : t("Waiting")}</small></div>;
        })}
      </div>
    </details>
  );
}

function GoalInspector({ detail, controller, language, onOpenAgent }: { detail: GoalDetailResponse; controller: GoalDetailResponse["agents"][number] | undefined; language: RuntimeLanguage; onOpenAgent: (agentId: string) => void }) {
  const t = (value: string) => translate(value, language);
  const goal = detail.goal;
  const plan = detail.goal_plan;
  return (
    <>
      {goal.objective && <p className="goal-context-objective">{goal.objective}</p>}
      <section className="inspector-section"><h3>{t("Goal identity")}</h3><div className="fact-list"><div><span>{t("Goal")}</span><strong><code>{goal.summary.goal_id}</code></strong></div><div><span>{t("Revision")}</span><strong>{plan.revision}</strong></div><div><span>{t("Checkpoint")}</span><strong>{absoluteTime(plan.checkpoint_at_unix_ms || undefined)}</strong></div><div><span>{t("Updated")}</span><strong>{absoluteTime(plan.updated_at_unix_ms)}</strong></div></div></section>
      <section className="inspector-section"><h3>{t("Projects")}</h3><div className="goal-inspector-list">{detail.projects.map((project) => <div key={project.id}><strong>{projectDisplayName(project.name, project.id, project.path)}</strong><small>{displayProjectPath(project.path) || project.id}</small></div>)}{!detail.projects.length && <div className="empty-inline">{t("No authorized Project correlation")}</div>}</div></section>
      <section className="inspector-section"><h3>{t("Completion conditions")}</h3><ol className="goal-condition-list">{goal.plan.completion_conditions.map((condition, index) => <li key={index}>{condition}</li>)}</ol></section>
      <section className="inspector-section"><h3>{t("Controller")}</h3>{controller ? <button className="goal-inspector-agent" type="button" onClick={() => onOpenAgent(controller.agent_id)}><Bot size={15} /><span><strong>{controller.display_name || controller.handle}</strong><small>{t(continuationConditionsLabel(plan.continuity))}</small></span><ArrowUpRight size={13} /></button> : <div className="empty-inline">{t("No controller configured")}</div>}</section>
    </>
  );
}
