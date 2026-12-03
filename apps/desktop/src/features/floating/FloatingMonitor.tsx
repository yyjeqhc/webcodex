import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ArrowUpRight, LoaderCircle, PictureInPicture2, RefreshCw, X } from "lucide-react";
import { desktopApi } from "../../lib/desktop-api";
import type { DesktopState } from "../../models/topology";
import type { WorkflowSession } from "../../models/workspace";
import { useLocale } from "../../i18n/locale";
import { useProduct } from "../../i18n/product";
import { operationLabel } from "../../i18n/presentation";
import { WorkspaceProvider, sessionTitle, useWorkspace } from "../workspace/WorkspaceContext";

const VISIBLE_POLL_MS = 2_500;
const HIDDEN_POLL_MS = 15_000;

export function FloatingMonitorApp() {
  const p = useProduct();
  const [state, setState] = useState<DesktopState | null>(null);
  const [failed, setFailed] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const refreshingRef = useRef(false);
  const mountedRef = useRef(true);

  const refresh = useCallback(async () => {
    if (refreshingRef.current) return;
    refreshingRef.current = true;
    setRefreshing(true);
    try {
      const next = await desktopApi.getState();
      if (mountedRef.current) {
        setState(next);
        setFailed(false);
      }
    } catch {
      if (mountedRef.current) setFailed(true);
    } finally {
      refreshingRef.current = false;
      if (mountedRef.current) setRefreshing(false);
    }
  }, []);

  useEffect(() => {
    mountedRef.current = true;
    let disposed = false;
    let timer: number | undefined;
    const tick = async () => {
      if (disposed) return;
      if (document.visibilityState === "visible") await refresh();
      if (!disposed) {
        timer = window.setTimeout(tick, document.visibilityState === "visible" ? VISIBLE_POLL_MS : HIDDEN_POLL_MS);
      }
    };
    const onVisibilityChange = () => {
      if (document.visibilityState !== "visible") return;
      if (timer !== undefined) window.clearTimeout(timer);
      void tick();
    };
    void tick();
    document.addEventListener("visibilitychange", onVisibilityChange);
    return () => {
      disposed = true;
      mountedRef.current = false;
      if (timer !== undefined) window.clearTimeout(timer);
      document.removeEventListener("visibilitychange", onVisibilityChange);
    };
  }, [refresh]);

  const hide = async () => {
    try {
      await desktopApi.hideFloatingMonitor();
    } catch {
      setFailed(true);
    }
  };
  const openMain = async () => {
    try {
      await desktopApi.showMainWindow();
      await desktopApi.hideFloatingMonitor();
    } catch {
      setFailed(true);
    }
  };

  if (!state) {
    return (
      <main className="floating-monitor-shell floating-monitor-startup">
        <div className="floating-monitor-brand"><PictureInPicture2 size={20} /><strong>WebCodex</strong></div>
        <span role="status">{failed ? p("floatingMonitorLoadError") : p("floatingMonitorLoading")}</span>
        <button type="button" className="floating-monitor-primary" onClick={() => void refresh()}>{p("refresh")}</button>
      </main>
    );
  }

  return (
    <WorkspaceProvider state={state}>
      <FloatingMonitorPanel
        state={state}
        failed={failed}
        refreshing={refreshing}
        onRefresh={() => void refresh()}
        onHide={() => void hide()}
        onOpenMain={() => void openMain()}
      />
    </WorkspaceProvider>
  );
}

function FloatingMonitorPanel({
  state,
  failed,
  refreshing,
  onRefresh,
  onHide,
  onOpenMain,
}: {
  state: DesktopState;
  failed: boolean;
  refreshing: boolean;
  onRefresh: () => void;
  onHide: () => void;
  onOpenMain: () => void;
}) {
  const p = useProduct();
  const { t } = useLocale();
  const workspace = useWorkspace();
  const sessions = useMemo(() => [...workspace.sessions].sort((a, b) =>
    Number(isRunning(b)) - Number(isRunning(a)) || b.updated_at - a.updated_at), [workspace.sessions]);
  const runningSessions = sessions.filter(isRunning);
  const visibleSessions = (runningSessions.length ? runningSessions : sessions).slice(0, 4);
  const serverStatus = statusLabel(state.readiness.server, p, t);
  const runnerStatus = statusLabel(state.readiness.runner, p, t);

  return (
    <main className="floating-monitor-shell">
      <header className="floating-monitor-header">
        <div className="floating-monitor-brand">
          <PictureInPicture2 size={20} aria-hidden="true" />
          <div><strong>WebCodex</strong><span>{p("floatingMonitorTitle")}</span></div>
        </div>
        <div className="floating-monitor-actions">
          <button type="button" aria-label={p("refresh")} title={p("refresh")} onClick={onRefresh} disabled={refreshing}>
            {refreshing ? <LoaderCircle size={16} className="floating-monitor-spin" /> : <RefreshCw size={16} />}
          </button>
          <button type="button" aria-label={p("close")} title={p("close")} onClick={onHide}><X size={17} /></button>
        </div>
      </header>

      <p className="floating-monitor-hint">{p("floatingMonitorAlwaysOnTop")}</p>

      <section className="floating-monitor-status" aria-label={p("floatingMonitorStatus")}>
        <StatusCard label="Server" value={serverStatus} tone={tone(state.readiness.server)} />
        <StatusCard label="Runner" value={runnerStatus} tone={tone(state.readiness.runner)} />
      </section>

      <div className={`floating-monitor-readiness ${state.readiness.runtime_ready ? "ready" : "warning"}`}>
        <span className="floating-monitor-status-dot" aria-hidden="true" />
        <strong>{state.readiness.runtime_ready ? p("floatingMonitorReady") : p("floatingMonitorNeedsAttention")}</strong>
        {state.project?.path && <span className="floating-monitor-project" title={state.project.path}>{state.project.path.split(/[\\/]/).filter(Boolean).pop()}</span>}
      </div>

      {state.current_operation && (
        <section className={`floating-monitor-operation ${state.current_operation.phase}`} aria-live="polite">
          <span>{t(`operation.${state.current_operation.phase}`)}</span>
          <strong>{operationLabel(state.current_operation.kind, t)}</strong>
        </section>
      )}

      <section className="floating-monitor-sessions" aria-label={p("floatingMonitorSessions")}>
        <div className="floating-monitor-section-heading">
          <h2>{p("floatingMonitorSessions")}</h2>
          <span>{runningSessions.length}</span>
        </div>
        {visibleSessions.length === 0 ? (
          <p className="floating-monitor-empty">{workspace.loading ? p("loading") : p("noSessions")}</p>
        ) : visibleSessions.map(session => (
          <SessionRow key={session.session_id} session={session} active={isRunning(session)} />
        ))}
        {(failed || workspace.error) && <p className="floating-monitor-error" role="status">{p("floatingMonitorLoadError")}</p>}
      </section>

      <footer className="floating-monitor-footer">
        <button type="button" className="floating-monitor-primary" onClick={onOpenMain}>
          <ArrowUpRight size={16} aria-hidden="true" />{p("floatingMonitorOpenApp")}
        </button>
      </footer>
    </main>
  );
}

function isRunning(session: WorkflowSession): boolean {
  return session.running_call || session.running_jobs > 0;
}

function tone(status: string): "ready" | "warning" | "unknown" {
  if (status === "ready") return "ready";
  if (status === "stopped" || status === "error") return "warning";
  return "unknown";
}

function statusLabel(status: string, p: ReturnType<typeof useProduct>, t: ReturnType<typeof useLocale>["t"]): string {
  if (status === "ready") return p("running");
  if (status === "stopped") return p("stopped");
  if (status === "error") return t("common.error");
  return t("common.checking");
}

function StatusCard({ label, value, tone: statusTone }: { label: string; value: string; tone: "ready" | "warning" | "unknown" }) {
  return (
    <div className="floating-monitor-status-card">
      <span>{label}</span>
      <strong><i className={`floating-monitor-status-dot ${statusTone}`} aria-hidden="true" />{value}</strong>
    </div>
  );
}

function SessionRow({ session, active }: { session: WorkflowSession; active: boolean }) {
  const p = useProduct();
  const progress = session.overview.reported_progress?.text
    || session.current_activity?.summary
    || session.current_activity?.tool
    || session.last_activity?.summary;
  const attention = session.overview.attention;
  const attentionCount = attention.open_todos + attention.open_questions + attention.open_risks;
  return (
    <article className={`floating-monitor-session ${active ? "active" : ""}`}>
      <div className="floating-monitor-session-heading">
        <strong title={session.title}>{sessionTitle(session.title)}</strong>
        <span>{active ? (session.running_jobs > 0 ? `${session.running_jobs} ${p("jobs")}` : p("inProgress")) : p("observed")}</span>
      </div>
      <div className="floating-monitor-session-meta">{session.project_name || session.project_id || p("noProjects")}</div>
      {progress && <p>{progress}</p>}
      {attentionCount > 0 && <small>{attentionCount} {p("todos")}</small>}
    </article>
  );
}
