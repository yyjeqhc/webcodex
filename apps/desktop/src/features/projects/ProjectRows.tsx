import { useEffect, useRef, useState } from "react";
import { ActionIcon, Badge, Checkbox, Table, Tooltip } from "@mantine/core";
import { useMediaQuery } from "@mantine/hooks";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { useConfigurationData } from "../../i18n/configuration-data";
import { Copy, FolderClosed, GitBranch, Trash2 } from "lucide-react";
import { useLocale } from "../../i18n/locale";
import { useProduct } from "../../i18n/product";
import type { GitSummary, WorkspaceProject } from "../../models/workspace";
import { displayProjectPath, projectName, useWorkspace, workspaceQuery } from "../workspace/WorkspaceContext";
import { projectRunnerId } from "./project-device";
import { observationTime } from "../workspace/WorkspaceStatus";

export function ProjectRows({ projects, onSessions, onUnregister, selected = [], onSelect, busy = false }: { projects: WorkspaceProject[]; onSessions?: (id: string) => void; onUnregister?: (project: WorkspaceProject) => void; selected?: string[]; onSelect?: (id: string, checked: boolean) => void; busy?: boolean }) {
  const p = useProduct();
  const compact = useMediaQuery("(max-width: 900px)", undefined, { getInitialValueInEffect: false });
  if (compact) return <div className="workspace-project-mobile-list">
    {projects.map(project => <ProjectRow key={project.id || project.path} project={project} onSessions={onSessions} onUnregister={onUnregister} selected={selected.includes(project.id)} onSelect={onSelect} busy={busy} compact />)}  </div>;
  return <Table.ScrollContainer minWidth={onUnregister ? 680 : 560} className="workspace-project-table" type="native">
    <Table striped={false} highlightOnHover={false} verticalSpacing="sm" horizontalSpacing="sm" layout="fixed" aria-label={p("projects")}>
      <Table.Thead><Table.Tr>{onSelect && <Table.Th style={{ width: 44 }} aria-label={p("selectVisibleProjects")} />}<Table.Th>{p("projects")}</Table.Th><Table.Th className="project-column-branch">{p("branch")}</Table.Th><Table.Th className="project-column-activity">{p("activeSessions")}</Table.Th><Table.Th className="project-column-updated">{p("lastUsed")}</Table.Th>{onUnregister && <Table.Th className="project-column-action"><span className="ui-sr-only">{p("manage")}</span></Table.Th>}</Table.Tr></Table.Thead>
      <Table.Tbody>{projects.map(project => <ProjectRow key={project.id || project.path} project={project} onSessions={onSessions} onUnregister={onUnregister} selected={selected.includes(project.id)} onSelect={onSelect} busy={busy} />)}</Table.Tbody>
    </Table>
  </Table.ScrollContainer>;
}
function ProjectRow({ project, onSessions, compact = false, onUnregister, selected = false, onSelect, busy }: { project: WorkspaceProject; onSessions?: (id: string) => void; compact?: boolean; onUnregister?: (project: WorkspaceProject) => void; selected?: boolean; onSelect?: (id: string, checked: boolean) => void; busy?: boolean }) {  const p = useProduct(); const { locale } = useLocale();
  const [git, setGit] = useState<GitSummary | null>(null);
  const [gitStatus, setGitStatus] = useState<"idle" | "loading" | "ready" | "unconfirmed">("idle");
  const { revision, busy: workspaceBusy, state } = useWorkspace();
  // A large project inventory should not dispatch Git probes for off-screen rows.
  const rowRef = useRef<HTMLElement | null>(null);
  const [visible, setVisible] = useState(() => typeof IntersectionObserver === "undefined");
  useEffect(() => {
    if (visible || typeof IntersectionObserver === "undefined" || !rowRef.current) return;
    const observer = new IntersectionObserver(entries => {
      if (entries.some(entry => entry.isIntersecting)) {
        setVisible(true);
        observer.disconnect();
      }
    });
    observer.observe(rowRef.current);
    return () => observer.disconnect();
  }, [visible, compact]);
  useEffect(() => { setGit(null); setGitStatus("idle"); }, [project.id, project.connected]);
  useEffect(() => {
    if (workspaceBusy || !visible) return;
    let cancelled = false;

    if (project.id && project.connected) {
      // Refresh is a fresh observation boundary. Do not keep showing a branch
      // from an older successful probe while the current workspace is missing
      // or otherwise unavailable.
      setGit(null);
      setGitStatus("loading");
      void workspaceQuery<GitSummary>({ kind: "project_git", project: project.id })
        .then(value => { if (!cancelled) { setGit(value); setGitStatus("ready"); } })
        .catch(() => { if (!cancelled) { setGit(null); setGitStatus("unconfirmed"); } });
    } else {
      setGit(null);
      setGitStatus("idle");
    }
    return () => { cancelled = true; };
  }, [project.id, project.connected, revision, workspaceBusy, visible]);
  const name = projectName(project);
  const title = onSessions && project.id ? <button type="button" className="project-sessions-link"
    title={p("sessions")} aria-label={`${name} · ${p("sessions")}`} onClick={() => onSessions(project.id)}>{name}</button> : name;
  const branch = !project.id ? p("setup") : !project.connected ? p("offline") : gitStatus === "unconfirmed" ? p("projectStatusUnconfirmed") : git?.branch || (git?.non_git_project ? p("notGit") : "—");
  const changes = <ProjectGitChanges git={git} loading={gitStatus === "loading"} />;
  const activityValue = project.sessions ? `${project.sessions.active_sessions}${project.sessions.sessions_truncated ? "+" : ""}` : "—";
  const activity = project.sessions ? p("openSessionsCount").replace("{count}", activityValue) : p(project.id ? "unavailable" : "setup");
  const path = displayProjectPath(project.path);
  const runner = projectRunnerId(project);
  const origin = runner ? <span className="project-table-meta" title={`${p("executionDevice")} · ${runner}`}>{runner === state.workspace_runner?.client_id ? p("thisComputer") : runner}</span> : null;
  const updated = project.sessions ? observationTime(project.sessions.latest_updated_at ? project.sessions.latest_updated_at * 1000 : null, locale) : p("unavailable");
  const remove = onUnregister && runner === state.workspace_runner?.client_id && <Tooltip label={p("unregisterProject")} openDelay={400}>
    <ActionIcon className="project-remove-action" variant="subtle" color="gray" size={36} disabled={busy || !project.id || !project.connected}
      aria-label={`${p("unregisterProject")} ${name}`} onClick={() => onUnregister(project)}><Trash2 size={16} /></ActionIcon>
  </Tooltip>;
  const selection = onSelect && runner === state.workspace_runner?.client_id && project.id && project.connected
    ? <Checkbox aria-label={p("selectProject").replace("{name}", name)} checked={selected} disabled={busy} onChange={event => onSelect(project.id, event.currentTarget.checked)} /> : null;
  if (compact) return <article ref={node => { rowRef.current = node; }} className="workspace-project-mobile-row" aria-label={name}>
    <div className="project-mobile-heading">{selection}<h3 title={name}>{title}</h3>{remove}</div><ProjectPath key={path} path={path} />{origin}
    <div className="project-row-meta"><span>{branch}</span><span>{activity}</span><time>{updated}</time></div>{changes}
  </article>;
  return <Table.Tr ref={node => { rowRef.current = node; }} aria-label={name}>
    {onSelect && <Table.Td>{selection}</Table.Td>}
    <Table.Td>
      <div className="project-table-name">
        <div className="project-avatar" aria-hidden="true"><FolderClosed size={17} strokeWidth={1.75} /></div>
        <div className="project-row-main"><div className="project-row-title"><h3 title={name}>{title}</h3></div><ProjectPath key={path} path={path} />{origin}</div>
      </div>
    </Table.Td>
    <Table.Td className="project-column-branch"><span className="project-table-meta"><GitBranch size={14} aria-hidden="true" /><span className="project-branch-name" title={branch}>{branch}</span></span>{changes}</Table.Td>
    <Table.Td className="project-column-activity"><Badge className="project-activity-badge" size="sm" variant="light"
      color={project.sessions?.active_sessions ? "brand" : "gray"} aria-label={activity} title={activity}>{activityValue}</Badge></Table.Td>
    <Table.Td className="project-column-updated"><time className="project-table-time">{updated}</time></Table.Td>
    {onUnregister && <Table.Td className="project-column-action">{remove}</Table.Td>}
  </Table.Tr>;
}

function ProjectPath({ path }: { path: string }) {
  const c = useConfigurationData();
  const { t } = useLocale();
  const [result, setResult] = useState<"copied" | "failed" | null>(null);
  useEffect(() => {
    if (!result) return;
    const timer = setTimeout(() => setResult(null), 2500);
    return () => clearTimeout(timer);
  }, [result]);
  if (!path) return null;
  return <>
    <div className="project-path-row">
      <span className="project-path" title={path}>{path}</span>
      <ActionIcon size={28} variant="subtle" color="gray" title={c("copy")} aria-label={c("copy")}
        onClick={() => void writeText(path).then(() => setResult("copied"), () => setResult("failed"))}>
        <Copy size={14} aria-hidden="true" />
      </ActionIcon>
    </div>
    {result && <span role="status" className="project-table-meta">{result === "copied" ? c("copied") : t("completion.copyFailed")}</span>}
  </>;
}

function ProjectGitChanges({ git, loading }: { git: GitSummary | null; loading: boolean }) {
  const p = useProduct();
  if (loading) return <span className="project-git-state">{p("loading")}</span>;
  // Failed/offline rows already expose their unconfirmed branch observation.
  if (!git || git.non_git_project) return null;
  if (!git.git_available || git.clean == null) return <span className="project-git-state">{p("projectStatusUnconfirmed")}</span>;
  if (git.clean) return <span className="project-git-state">{p("clean")}</span>;
  const count = git.files_total;
  const label = typeof count === "number" && count > 0
    ? p("projectGitChangeCount").replace("{count}", String(count)) : p("projectGitHasChanges");
  const files = git.files || [];
  return <div className="project-git-state">
    {files.length ? <details className="project-git-changes"><summary>{label}</summary>
      <ul aria-label={p("files")}>{files.map((file, index) => <li key={`${file.path}:${index}`}>
        {file.status && <code className="project-git-file-status">{file.status}</code>}<span>{file.path}</span>
      </li>)}</ul>
    </details> : <span>{label}</span>}
    {git.files_truncated && <p className="field-help">{p("projectGitPartialFiles")}</p>}
  </div>;
}
