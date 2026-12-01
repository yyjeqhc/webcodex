import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { LocaleProvider, LANGUAGES } from "../../i18n/locale";
import { DesktopMantineProvider } from "../../components/DesktopMantineProvider";
import type { DesktopState } from "../../models/topology";
import { FirstRunCompletion, FirstReadGuide, firstReadTarget } from "./FirstRunCompletion";
const clipboard = vi.hoisted(() => ({ writeText: vi.fn() }));
const query = vi.hoisted(() => vi.fn());
vi.mock("../workspace/WorkspaceContext", () => ({ workspaceQuery: query }));
const api = vi.hoisted(() => ({ saveTunnelProfile: vi.fn() }));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => clipboard);
vi.mock("../../lib/desktop-api", () => ({ desktopApi: api }));
const state = {
  persistent_environment: "env", topology: { experience: "full", server: { kind: "local" }, runner: { kind: "local" } },
  workspace_runner: { client_id: "real-runner", config_path: "/runner.toml", server_url: "http://localhost:8787" },
  project: { path: "/work/folder-name", runtime_project_id: "agent:real-runner:actual-project" },
  readiness: { server: "ready", runner: "ready", runtime_ready: true },
  connections: { profiles: [], config_error: false, running: 0 }, chatgpt_activity: { observed: false },
} as unknown as DesktopState;
function wrap(content: React.ReactNode) { return <DesktopMantineProvider><LocaleProvider>{content}</LocaleProvider></DesktopMantineProvider>; }
function mount() {
  const onComplete = vi.fn(), onProjects = vi.fn(), onConnection = vi.fn();
  return { ...render(wrap(<FirstRunCompletion {...{onComplete,onProjects,onConnection}} />)), onComplete,onProjects,onConnection };
}
beforeEach(() => { vi.resetAllMocks(); query.mockResolvedValue({ client_id: "real-runner", scope: "account", last_check_at_ms: null }); localStorage.setItem("webcodex.desktop.locale", "en-US"); clipboard.writeText.mockResolvedValue(undefined); });
describe("first-run completion", () => {
  it("offers connections, projects and overview independently after setup", () => {
    const {onConnection, onProjects, onComplete} = mount();
    expect(screen.getByRole("heading", { level: 1 })).toHaveFocus();
    expect(screen.queryByText(/ChatGPT/)).toBeNull();
    fireEvent.click(screen.getByRole("button", {name: "Connect an AI app"}));
    expect(onConnection).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole("button", {name: "Projects"}));
    expect(onProjects).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole("button", {name: "Open overview"}));
    expect(onComplete).toHaveBeenCalledOnce();
    expect(api.saveTunnelProfile).not.toHaveBeenCalled();
  });
  it("copies a read-only request with exact IDs and keeps user reports separate from observation", async () => {
    const {rerender}=render(wrap(<FirstReadGuide state={state} />));
    fireEvent.click(screen.getByRole("button",{name:"Copy read request"}));
    await waitFor(()=>expect(clipboard.writeText).toHaveBeenCalledWith(expect.stringContaining("Project agent:real-runner:actual-project")));
    expect(clipboard.writeText.mock.calls[0][0]).toContain("Do not edit files or run commands");
    fireEvent.click(screen.getByRole("checkbox"));
    expect(screen.getByRole("status")).toHaveTextContent("your confirmation, not an automatically observed connection test");
    expect(state.chatgpt_activity?.observed).toBe(false);
    rerender(wrap(<FirstReadGuide state={{...state,persistent_environment:"other"}} />));
    expect(screen.getByRole("checkbox")).not.toBeChecked();
  });
  it("verifies a fresh projectless Runner without requiring project registration", async () => {
    const { rerender } = render(wrap(<FirstReadGuide state={{...state, project: null}} />));
    expect(screen.getByRole("heading", {name: "Try a read-only check in ChatGPT"})).toBeVisible();
    expect(screen.queryByText(/Add a Project in Projects/)).toBeNull();
    fireEvent.click(screen.getByRole("button", {name: "Copy read request"}));
    await waitFor(() => expect(clipboard.writeText).toHaveBeenCalledExactlyOnceWith(
      'Call get_runtime_status with client_id="real-runner" in the connected WebCodex app and list its available Projects. Do not create a Project, edit files or run commands.',
    ));
    fireEvent.click(screen.getByRole("checkbox", {name: "I saw the Runtime status in ChatGPT"}));
    expect(screen.getByRole("status")).toHaveTextContent("your confirmation, not an automatically observed connection test");
    expect(state.chatgpt_activity?.observed).toBe(false);
    rerender(wrap(<FirstReadGuide state={{...state, project: null, workspace_runner: {...state.workspace_runner!, client_id: "other-runner"}}} />));
    expect(screen.getByRole("checkbox")).not.toBeChecked();
    expect(screen.getByText(/get_runtime_status with client_id="other-runner"/)).toBeVisible();
    expect(screen.queryByText(/client_id="real-runner"/)).toBeNull();
  });

  it.each([null, state.project])("shows a historical Runner check independently of Project activity (%j)", async project => {
    const then = Date.now() - 86_400_000;
    query.mockResolvedValue({ client_id: "real-runner", scope: "account", last_check_at_ms: then });
    render(wrap(<FirstReadGuide state={{ ...state, project }} />));
    expect(await screen.findByText(/Last successful ChatGPT Runtime check/)).toHaveTextContent("yesterday");
    expect(screen.getByRole("checkbox")).not.toBeChecked();
    expect(Boolean(screen.queryByText("No ChatGPT activity observed yet"))).toBe(Boolean(project));
    expect(query).toHaveBeenCalledWith({kind: "chatgpt_check"});
  });

  it("shows default Tunnel history at local Server scope without a Project", async () => {
    query.mockResolvedValue({client_id: "real-runner", scope: "local_server", last_check_at_ms: Date.now() - 86_400_000});
    render(wrap(<FirstReadGuide state={{...state, project: null}} />));
    expect(await screen.findByText(/Last successful ChatGPT Runtime check on this local Server/)).toHaveTextContent("yesterday");
    expect(screen.queryByText(/for this account/)).toBeNull();
    expect(screen.getByRole("checkbox")).not.toBeChecked();
  });

  it("drops late results after a Server switch and rejects a mismatched Runner", async () => {
    let resolve!: (value: unknown) => void;
    query.mockReturnValueOnce(new Promise(done => { resolve = done; }))
      .mockResolvedValue({client_id: "wrong-runner", scope: "account", last_check_at_ms: Date.now()});
    const projectless = {...state, project: null};
    const { rerender } = render(wrap(<FirstReadGuide state={projectless} />));
    rerender(wrap(<FirstReadGuide state={{...projectless, workspace_runner: {...state.workspace_runner!, server_url: "http://localhost:8788"}}} />));
    await waitFor(() => expect(query).toHaveBeenCalledTimes(2));
    await act(async () => resolve({client_id: "real-runner", scope: "account", last_check_at_ms: Date.now()}));
    expect(screen.getByText("ChatGPT Runtime check unverified")).toBeVisible();
    expect(screen.queryByText(/Last successful ChatGPT Runtime check/)).toBeNull();
  });

  it("observes a check on return from ChatGPT and clears evidence on credential failure", async () => {
    vi.useFakeTimers();
    try {
      query.mockResolvedValueOnce({client_id: "real-runner", scope: "account", last_check_at_ms: null})
        .mockResolvedValueOnce({client_id: "real-runner", scope: "account", last_check_at_ms: Date.now()})
        .mockRejectedValueOnce({code: "workspace_authentication_required"});
      render(wrap(<FirstReadGuide state={{...state, project: null}} />));
      await act(async () => {});
      expect(screen.getByText(/No matching ChatGPT Runtime check/)).toBeVisible();
      fireEvent.focus(window);
      await act(() => vi.advanceTimersByTimeAsync(150));
      expect(screen.getByText(/Last successful ChatGPT Runtime check/)).toBeVisible();
      await act(() => vi.advanceTimersByTimeAsync(30_000));
      expect(screen.getByText("ChatGPT Runtime check unverified")).toBeVisible();
      expect(screen.queryByText(/Last successful ChatGPT Runtime check/)).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it.each(LANGUAGES)("provides a projectless request with the exact Runner in $value", async ({value}) => {
    localStorage.setItem("webcodex.desktop.locale", value);
    const {container} = render(wrap(<FirstReadGuide state={{...state, project: null}} />));
    expect(container).not.toHaveTextContent("completion.");
    fireEvent.click(screen.getByRole("button"));
    await waitFor(() => expect(clipboard.writeText).toHaveBeenCalledOnce());
    expect(clipboard.writeText.mock.calls[0][0]).toContain('client_id="real-runner"');
    expect(clipboard.writeText.mock.calls[0][0]).toContain("get_runtime_status");
    expect(clipboard.writeText.mock.calls[0][0]).not.toContain("{{runner}}");
  });

  it("does not invent a target from a folder name, wrong Runner, or viewer", () => {
    expect(firstReadTarget({...state,project:{...state.project!,runtime_project_id:null}})).toBeNull();
    expect(firstReadTarget({...state,project:{...state.project!,runtime_project_id:"agent:other:project"}})).toBeNull();
    expect(firstReadTarget({...state,topology:{...state.topology!,runner:{kind:"none"}}})).toBeNull();
  });
  it.each(LANGUAGES)("renders translated completion in $value", ({value}) => {
    localStorage.setItem("webcodex.desktop.locale",value);
    const {container}=mount();
    expect(container).not.toHaveTextContent("completion.");
    expect(screen.getByRole("heading",{level:1})).toHaveTextContent(/\S/);
  });
});
