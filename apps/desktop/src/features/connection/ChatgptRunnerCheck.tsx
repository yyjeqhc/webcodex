import { useCallback, useEffect, useState } from "react";
import { useObservationRequest } from "../../../../../frontend/src/runtime-v2/state/useObservationRequest";
import { useVisibleRefresh } from "../../../../../frontend/src/runtime-v2/state/useVisibleRefresh";
import { useLocale } from "../../i18n/locale";
import { workspaceQuery } from "../workspace/WorkspaceContext";
import { observationTime } from "../workspace/WorkspaceStatus";

interface RunnerCheck {
  client_id: string;
  scope: "account" | "local_server";
  last_check_at_ms: number | null;
}

// Mounted only while the guide is open and keyed by its Desktop identity.
export function ChatgptRunnerCheck({ runner, ready }: { runner: string; ready: boolean }) {
  const { t, locale } = useLocale();
  const request = useObservationRequest();
  const [check, setCheck] = useState<RunnerCheck | null>(null);
  const refresh = useCallback(() => {
    void request.run(() => workspaceQuery<RunnerCheck>({ kind: "chatgpt_check" }), setCheck);
  }, [request]);
  useEffect(() => {
    setCheck(null);
    if (ready) refresh();
    return () => request.cancel();
  }, [ready, refresh, request]);
  useVisibleRefresh(ready, refresh, 30_000);
  const knownScope = check?.scope === "local_server" || check?.scope === "account";
  const at = ready && knownScope && check.client_id === runner ? check.last_check_at_ms : undefined;
  return <p className="workspace-observation" aria-live="polite">
    {typeof at === "number" && at > 0 && Number.isFinite(new Date(at).getTime())
      ? <>{t(check?.scope === "local_server" ? "completion.lastLocalServerCheck" : "completion.lastRunnerCheck")} · <time dateTime={new Date(at).toISOString()}>{observationTime(at, locale)}</time></>
      : t(at === null ? "completion.noRunnerCheck" : "completion.runnerCheckUnverified")}
  </p>;
}
