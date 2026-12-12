import { useProduct } from "../../i18n/product";
import { useRunnerCapabilitiesText } from "../../i18n/runner-capabilities";

interface Props {
  saved: boolean;
  empty: boolean;
  disabled: boolean;
  onRestart: () => void;
}

export function RunnerApplyStatus({ saved, empty, disabled, onRestart }: Props) {
  const p = useProduct();
  const r = useRunnerCapabilitiesText();
  const notice = <div className="extension-apply-bar" role="status">
    <span>{saved ? r("savedRestart") : p("unconfirmedSettings")}</span>
    <button type="button" className="secondary-button" disabled={disabled} onClick={onRestart}>{p("restartRunner")}</button>
  </div>;
  return empty && !saved
    ? <details><summary>{p("settingsStatus")}</summary>{notice}</details>
    : notice;
}
