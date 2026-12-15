import { useEffect, useRef, useState } from "react";
import type { DesktopState } from "../../models/topology";
import type { MachineBuildInfo, RuntimeSettings } from "../../models/runtime-shell";
import type { RuntimeUpdates } from "../../hooks/useRuntimeUpdates";
import { useProduct } from "../../i18n/product";
import { useShellText } from "../../i18n/runtime-shell";
import { desktopApi } from "../../lib/desktop-api";
import { desktopIdentity, readDesktopObservation } from "../../lib/desktop-observation";
import { useUpdateText } from "../../i18n/update-text";
import { UpdateComponents } from "./UpdateComponents";
import { UpdateWorkflow } from "./UpdateWorkflow";

type AboutPanelProps = { state: DesktopState; updates?: RuntimeUpdates };
export function AboutPanel(props: AboutPanelProps) {
  return <AboutPanelContent key={desktopIdentity(props.state)} {...props} />;
}

function AboutPanelContent({ state, updates }: AboutPanelProps) {
  const s = useShellText(); const p = useProduct(); const u = useUpdateText();
  const [desktop, setDesktop] = useState<MachineBuildInfo | null>(null);
  const [desktopUnavailable, setDesktopUnavailable] = useState(false);
  const [runtime, setRuntime] = useState<RuntimeSettings | null>(null);
  const [runtimeBusy, setRuntimeBusy] = useState(false);
  const [runtimeError, setRuntimeError] = useState(false);
  const runtimeRequest = useRef(0);
  const runtimeAction = useRef(false);
  const observation = useRef<AbortController | null>(null);
  const identity = desktopIdentity(state);
  const showWorkflow = Boolean(updates?.local?.view.upgrade || updates?.local?.view.restart_required || updates?.status?.update_available || updates?.status?.download?.pending_install || updates?.status?.download?.error_kind === "recovery_required");
  const [linkError, setLinkError] = useState(false);
  useEffect(() => {
    const controller = new AbortController(); observation.current = controller;
    const request = ++runtimeRequest.current;
    setDesktop(null); setDesktopUnavailable(false);
    setRuntime(null); setRuntimeError(false); setRuntimeBusy(true);
    void readDesktopObservation(identity, controller.signal, () => desktopApi.desktopBuildInfo()).then(value => {
      if (!controller.signal.aborted) setDesktop(value);
    }).catch(() => {
      if (!controller.signal.aborted) setDesktopUnavailable(true);
    });
    void readDesktopObservation(identity, controller.signal, () => desktopApi.runtimeSettings()).then(value => {
      if (!controller.signal.aborted && request === runtimeRequest.current) setRuntime(value);
    }).catch(() => {
      if (!controller.signal.aborted && request === runtimeRequest.current) setRuntimeError(true);
    }).finally(() => {
      if (!controller.signal.aborted && request === runtimeRequest.current) setRuntimeBusy(false);
    });
    return () => { controller.abort(); ++runtimeRequest.current; };
  }, [identity]);
  const recheck = async () => {
    const signal = observation.current?.signal;
    if (!signal || signal.aborted || runtimeBusy || runtimeAction.current || state.current_operation) return;
    runtimeAction.current = true;
    const request = ++runtimeRequest.current;
    const valid = () => !signal.aborted && request === runtimeRequest.current;
    setRuntimeBusy(true); setRuntimeError(false); setRuntime(null);
    try {
      const next = await desktopApi.recheckRuntime();
      if (valid()) setRuntime(next);
    } catch {
      if (valid()) setRuntimeError(true);
    } finally {
      if (valid()) { runtimeAction.current = false; setRuntimeBusy(false); }
    }
  };
  const selected = runtime?.selected;
  const runtimeUnconfirmed = runtimeError || Boolean(runtime?.unavailable_code || selected?.error_code || (selected?.compatibility === "unknown" && selected.checked_at_ms > 0));
  const runtimeVersions = selected?.binaries.map(binary => `${binary.name} ${binary.metadata?.version ?? p(binary.error_code ? "runtimeVersionUnavailable" : "runtimeStartupNotChecked")}`).join(" · ");
  const compatibility = selected?.compatibility === "incompatible" ? p("runtimeIncompatible") : runtimeUnconfirmed ? p("runtimeVersionUnavailable") : selected?.compatibility === "compatible" ? p("runtimeCompatible") : p("runtimeStartupNotChecked");
  const updateMessage = updates?.checking ? u("Checking for updates…") : updates?.manualError ? u("Update check unavailable; Runtime is unaffected.") : updates?.status?.update_available ? u("A new stable WebCodex release is available.") : updates?.status?.state === "up_to_date" ? p("noNewerStableRelease") : u("Update status unknown");
  const link = (kind: "documentation" | "github" | "report_issue" | "contributing" | "desktop_development") => { const signal = observation.current?.signal; setLinkError(false); void desktopApi.openDiagnosticResource(kind).catch(() => { if (signal && !signal.aborted) setLinkError(true); }); };
  return <section className="settings-section" aria-labelledby="about-webcodex-title"><h2 id="about-webcodex-title">{s("About WebCodex")}</h2>
    <dl className="runtime-facts"><div><dt>{p("desktopBuildVersion")}</dt><dd>{desktop?.version ?? (desktopUnavailable ? p("runtimeVersionUnavailable") : s("Unknown"))}</dd></div><div><dt>{p("desktopBuildRevision")}</dt><dd><code>{desktop?.git_commit ?? (desktopUnavailable ? p("runtimeVersionUnavailable") : s("Unknown"))}</code>{desktop?.git_dirty ? ` · ${s("Dirty build")}` : ""}</dd></div>
      <div><dt>{p(updates?.manualError || updates?.status?.cached ? "latestKnownStableRelease" : "latestStableRelease")}</dt><dd>{updates?.status?.latest?.version ?? p(updates?.manualError ? "runtimeVersionUnavailable" : "runtimeStartupNotChecked")}</dd></div>
      <div><dt>{p("localRuntimeVersions")}</dt><dd>{runtimeVersions || p(runtimeUnconfirmed ? "runtimeVersionUnavailable" : "runtimeStartupNotChecked")}</dd></div>
      <div><dt>{p("localRuntimeCompatibility")}</dt><dd>{compatibility}</dd></div></dl>
    {updates && <><UpdateComponents local={updates.local} /><button type="button" className="secondary-button" disabled={updates.actionBusy || Boolean(state.current_operation)} onClick={() => void updates.refreshLocal(true)}>{u("Inspect installed files")}</button>{updates.localError && <p role="status">{u("Local update status could not be confirmed.")}</p>}</>}
    <p className="field-help">{p("localRuntimeVersionsHelp")}</p>
    <button type="button" className="secondary-button" disabled={runtimeBusy || Boolean(state.current_operation)} onClick={() => void recheck()}>{p("recheckLocalRuntime")}</button>
    {runtimeBusy && <p role="status">{p("checkingLocalRuntime")}</p>}
    {runtimeUnconfirmed && <p role="alert">{p(selected?.compatibility === "incompatible" ? "runtimeMismatchHelp" : "localRuntimeCheckFailed")}</p>}
    <p className="field-help">{u("Stable updates can download automatically. Installation and closing Desktop always require your confirmation.")}</p>
    {updates && <><p role="status">{updateMessage}</p>
      <button type="button" className="secondary-button" disabled={updates.checking || updates.actionBusy} onClick={() => void updates.check()}>{u("Check for updates")}</button>
      <label className="update-preference"><input type="checkbox" checked={updates.status?.automatic_download ?? true} disabled={!updates.status || updates.actionBusy} onChange={event => void updates.setAutomaticDownload(event.currentTarget.checked)} />{u("Automatically download stable updates")}</label>
      {updates.actionError && !showWorkflow && <p role="status">{u("The update action could not be completed. Review the update status.")}</p>}
      {showWorkflow && <UpdateWorkflow updates={updates} />}</>}
    <div className="shell-actions"><button type="button" className="text-button" onClick={() => link("documentation")}>{s("Documentation")}</button><button type="button" className="text-button" onClick={() => link("report_issue")}>{s("Report issue")}</button><button type="button" className="text-button" onClick={() => link("desktop_development")}>{s("Build from source")}</button><button type="button" className="text-button" onClick={() => link("contributing")}>{s("Contribute")}</button><button type="button" className="text-button" onClick={() => link("github")}>{s("GitHub")}</button></div>
    {linkError && <p role="status">{s("Unable to open this location.")}</p>}
  </section>;
}
export function UpdateBanner({ updates }: { updates: RuntimeUpdates }) {
  const s = useUpdateText(); const notice = updates.status?.latest;
  const pending = updates.status?.download?.pending_install;
  const recovery = updates.status?.download?.error_kind === "recovery_required";
  const durable = updates.local?.view.upgrade || updates.local?.view.restart_required;
  if ((!notice || !updates.status?.show_banner) && !pending && !recovery && !durable) return null;
  const version = pending ? updates.status?.download.version : notice?.version ?? updates.local?.view.upgrade?.version;
  const download = updates.local?.view.download ?? updates.status?.download;
  const simple = notice && !durable && !pending && !recovery && !updates.actionError && !updates.localError
    && !download?.pending_install && !updates.local?.view.blockers.length && !download?.error_kind && !download?.cancelled && (!download || download.phase === "idle" || download.phase === "available");
  if (simple) return <aside className="runtime-update-banner">
    <details key={version}>
      <summary>{s("Stable update")} · WebCodex {version}</summary>
      {notice.compatibility === "desktop_required" && <p>{s("This release requires a Desktop update.")}</p>}
      <UpdateWorkflow updates={updates} banner compact />
    </details>
    <button type="button" className="text-button" disabled={updates.actionBusy} onClick={() => void updates.remindLater()}>{s("Remind me later")}</button>
  </aside>;
  return <aside className="runtime-update-banner" aria-label={version ? `WebCodex ${version}` : s("Stable update")}>
    <div><strong>{version ? `WebCodex ${version}` : s("Stable update")}</strong>{notice && !recovery && <p>{s(notice.compatibility === "runtime_compatible" ? "Your current Desktop can use this Runtime update." : notice.compatibility === "desktop_required" ? "This release requires a Desktop update." : "A new stable WebCodex release is available.")}</p>}</div>
    <UpdateWorkflow updates={updates} banner />
  </aside>;
}
