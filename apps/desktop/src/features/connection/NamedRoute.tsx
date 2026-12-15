import { useState } from "react";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { useConnectionsTools } from "../../i18n/connections-tools";
import { useProduct } from "../../i18n/product";

export function NamedRoute({ port, editing = false }: { port?: number; editing?: boolean }) {
  const c = useConnectionsTools();
  const p = useProduct();
  const [feedback, setFeedback] = useState<{ target: string; copied: boolean }>();
  const target = port && Number.isInteger(port) && port > 0 && port <= 65535
    ? `http://127.0.0.1:${port}` : null;
  return <div className="gemini-mcp-address">
    {editing && <p>{c("namedPlan")}</p>}
    <strong>{c("serviceUrl")}</strong>
    {target ? <>
      <code>{target}</code>
      <button type="button" className="secondary-button" onClick={async () => {
        try { await writeText(target); setFeedback({ target, copied: true }); }
        catch { setFeedback({ target, copied: false }); }
      }}>{feedback?.target === target && feedback.copied ? p("copied") : c("copyServiceUrl")}</button>
      {feedback?.target === target && !feedback.copied && <p role="alert">{c("clipboardRecovery")}</p>}
      <p className="field-help">{c("namedRouteHelp")}</p>
    </> : <p className="field-help">{c(editing ? "routeAfterSave" : "routeUnavailable")}</p>}
  </div>;
}
