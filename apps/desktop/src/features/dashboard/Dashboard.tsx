import type { ActivityEntry, DesktopState } from "../../models/topology";
import type { TunnelConnection } from "../../models/connections-tools";
import { Button } from "@mantine/core";
import { ArrowRight, Folder, History, MessageSquare, Sparkles } from "lucide-react";
import { useProduct } from "../../i18n/product";
import { useLocale } from "../../i18n/locale";
import { activityMessage } from "../../i18n/presentation";
import { ChatgptObservationText, observationTime } from "../workspace/WorkspaceStatus";
import type { ChatgptActivityQueryStatus } from "../../lib/desktop-observation";
import type { ActivityTarget } from "../../models/workspace";
import { projectRunnerId } from "../projects/project-device";
import { needsAttention } from "../activity/session-attention";
import { projectName, useWorkspace } from "../workspace/WorkspaceContext";
import { useCloudflareControl } from "../connection/useCloudflareControl";
import { defaultGeminiProfile, verifiedPublicOrigin } from "../connection/gemini-status";

function GeminiStatus({ profile, ready }: { profile: TunnelConnection; ready: boolean }) {
  const { t } = useLocale();
  const { status, failure } = useCloudflareControl(profile, ready);
  if (failure || status?.lifecycle === "error" || status?.lifecycle === "disconnected") return t("common.error");
  if (!ready || status?.lifecycle === "stopped") return t("appLink.off");
  if (!status) return t("common.checking");
  if (status.lifecycle === "starting") return t("appLink.start");
  return t(verifiedPublicOrigin(profile, status, true) ? "appLink.ready" : "appLink.check");
}

interface DashboardProps {
  state: DesktopState;
  chatgptActivityQueryStatus?: ChatgptActivityQueryStatus;
  activity: ActivityEntry[];
  refreshing: boolean;
  onRefresh: () => Promise<void>;
  onNavigate: (page: "projects" | "activity", target?: ActivityTarget) => void;
  onConnection: (client: "chatgpt" | "gemini") => void;
  onStopQuickShare: () => void;
}
export function Dashboard({ state, chatgptActivityQueryStatus, activity, refreshing, onRefresh, onNavigate, onConnection, onStopQuickShare }: DashboardProps) {
  const p = useProduct();
  const { t, formatTime, locale } = useLocale();
  const workspace = useWorkspace();
  const profiles = state.connections?.profiles ?? [];
  const openai = profiles.filter(profile => !profile.provider || profile.provider.kind === "openai");
  const gemini = defaultGeminiProfile(profiles);
  const chatgpt = state.connections?.config_error ? "common.error"
    : openai.some(profile => profile.ready) && state.readiness.runtime_ready ? "appLink.ready"
    : openai.some(profile => profile.lifecycle === "starting") ? "appLink.start"
    : openai.some(profile => profile.lifecycle === "error" || profile.health === "degraded") ? "common.error"
    : state.topology?.server.kind === "remote" || !state.connections ? "appLink.check" : "appLink.off";
  const latest = [...activity].reverse().find(entry => entry.level !== "info" || !entry.event_kind.startsWith("process_"));
  const recent = workspace.fleetStale ? [] : workspace.projects
    .filter(row => row.id && row.sessions?.latest_updated_at)
    .slice(0, 3)
    .map(row => {
      const runner = projectRunnerId(row);
      return {
        id: row.id, name: projectName(row),
        device: runner && runner === state.workspace_runner?.client_id ? p("thisComputer") : runner,
        updated: observationTime((row.sessions?.latest_updated_at ?? 0) * 1000, locale),
      };
    });
  const attention = !workspace.fleetStale && workspace.sessions.some(needsAttention);
  return <section className="page-section workspace-page dashboard-page" aria-labelledby="home-title" data-webcodex-page="home">
    <header className="page-heading-row">
      <div><h1 id="home-title">{p("overview")}</h1>
      </div>
      <Button variant="default" className="secondary-button" disabled={Boolean(state.current_operation) || refreshing} onClick={() => void onRefresh()}>{p("refresh")}</Button>
    </header>
    <div className="dashboard-shortcuts">
      <button type="button" onClick={() => onConnection("chatgpt")}><MessageSquare aria-hidden="true" /><strong>ChatGPT</strong><span>{t(chatgpt)}<br /><ChatgptObservationText state={state} queryStatus={chatgptActivityQueryStatus} /></span><ArrowRight aria-hidden="true" /></button>
      <button type="button" onClick={() => onConnection("gemini")}><Sparkles aria-hidden="true" /><strong>Gemini</strong><span>{gemini ? <GeminiStatus key={JSON.stringify([gemini.configuration_id, gemini.revision])} profile={gemini} ready={Boolean(state.persistent_environment && state.readiness.server === "ready")} /> : t(state.connections?.config_error ? "common.error" : "appLink.off")}</span><ArrowRight aria-hidden="true" /></button>
      <button type="button" onClick={() => onNavigate("projects")}><Folder aria-hidden="true" /><strong>{p("projects")}</strong><span>{workspace.projects.length}</span><ArrowRight aria-hidden="true" /></button>
      <button type="button" onClick={() => onNavigate("activity", "system")}><History aria-hidden="true" /><strong>{p("serviceEvents")}</strong><span>{latest ? activityMessage(latest, t) + " · " + formatTime(latest.timestamp_ms) : p("noDesktopEvents")}</span><ArrowRight aria-hidden="true" /></button>
    </div>
    {(recent.length > 0 || attention) && <section className="home-recent">
      <header className="workspace-section-heading">
        <h2>{p("recentActivity")}</h2>
        {attention && <button className="secondary-button" type="button" onClick={() => onNavigate("activity", "attention")}>
          {p("sessionsNeedAttention")} <ArrowRight size={15} aria-hidden="true" />
        </button>}
      </header>
      {recent.map(row => <button key={row.id} className="home-project" type="button"
        onClick={() => onNavigate("activity", { contextKey: workspace.contextKey, projectId: row.id })}>
        <Folder size={17} aria-hidden="true" />
        <strong title={row.name}>{row.name}</strong>
        <span title={row.device}>{row.device}</span>
        <time>{row.updated}</time>
        <ArrowRight size={16} aria-hidden="true" />
      </button>)}
    </section>}
    {state.topology?.experience === "quick_share" && state.quick_share && <button className="secondary-button" onClick={onStopQuickShare} disabled={Boolean(state.current_operation)}>{p("stop")} Quick Share</button>}
  </section>;
}
