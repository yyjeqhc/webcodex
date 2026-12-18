import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { DesktopState } from "./models/topology";
import { connectionFixture, connectionSnapshot } from "./test/connections-fixtures";
import { LocaleProvider } from "./i18n/locale";

const workspace = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: workspace.invoke, isTauri: () => false }));

const api = vi.hoisted(() => ({
  shellRestoreOnly: vi.fn(),
  shellBootstrapComplete: vi.fn(),
  readDesktopNavigation: vi.fn(),
  acknowledgeDesktopNavigation: vi.fn(),
  getState: vi.fn(),
  computerPermissions: vi.fn(),
  requestComputerPermission: vi.fn(),
  runnerSettings: vi.fn(),
  updateRunnerSettings: vi.fn(),
  restartOwnedRunner: vi.fn(),
  updateTunnelConfig: vi.fn(),
  openPowerShellInstallGuide: vi.fn(),
  refresh: vi.fn(),
  observeChatgptActivity: vi.fn(),
  resumeSavedRuntime: vi.fn(),
  resumeSavedConnections: vi.fn(),
  updateTunnelProxy: vi.fn(),
  activity: vi.fn(),
  configureLocal: vi.fn(),
  configureEnvironment: vi.fn(),
  inspectLocalMigration: vi.fn(),
  resetLocalMigration: vi.fn(),
  activateLocalProject: vi.fn(),
  configureRemote: vi.fn(),
  startQuickShare: vi.fn(),
  stopQuickShare: vi.fn(),
  stopLocalRuntime: vi.fn(),
  startRegularTunnel: vi.fn(),
  stopRegularTunnel: vi.fn(),
  saveTunnelProfile: vi.fn(),
  tunnelProfileAction: vi.fn(),
  saveMcpProvider: vi.fn(),
  removeMcpProvider: vi.fn(),
  cancelOperation: vi.fn(),
  inspectProject: vi.fn(),
  getLaunchAtLogin: vi.fn(),
  setLaunchAtLogin: vi.fn(),
}));

const clipboard = vi.hoisted(() => ({ writeText: vi.fn() }));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => clipboard);

const tauriEvents = vi.hoisted(() => ({
  handler: null as null | ((event: { payload: unknown }) => void),
  listen: vi.fn(),
}));

vi.mock("./lib/desktop-api", () => ({
  desktopApi: api,
}));

vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: tauriEvents.listen,
}));

import App from "./App";
import { open } from "@tauri-apps/plugin-dialog";

const readyState: DesktopState = {
  topology: {
    experience: "full",
    server: { kind: "local" },
    runner: { kind: "local" },
    exposure: { kind: "none" },
    enrollment: { kind: "managed_pairing" },
  },
  readiness: {
    server: "ready",
    runner: "ready",
    exposure: "local_ready",
    project: "ready",
    runtime_ready: true,
    ready_for_chatgpt: false,
    summary: "Runtime ready on this computer",
    summary_kind: "runtime_ready_local_only",
    next_action: "Choose a ChatGPT connection in Connection.",
    next_action_kind: "choose_connection",
  },
  project: {
    path: "C:\\fixture\\repo",
    allowed_root: "C:\\fixture",
    is_git_repository: true,
    runtime_project_id: "agent:desktop:repo",
  },
  binaries: {
    directory: "C:\\fixture\\bin",
    version: "0.3.9",
    git_commit: "0123456789abcdef",
    source: "WEBCODEX_DESKTOP_BIN_DIR",
  },
  quick_share: null,
  connections: connectionSnapshot(connectionFixture({ lifecycle: "stopped", ready: false, pid: null, health: "unknown" })),
  activity_sequence: 0,
  openai_tunnel_configured: true,
  openai_tunnel_config: {
    tunnel_id_present: true,
    api_key_present: true,
    source: "environment",
    saved_tunnel_id: null,
  },
  regular_tunnel_available: true,
  runtime_autostart: false,
  preferred_connection: "no_chat_gpt",
  tunnel_proxy: {
    mode: "auto",
    custom_url: null,
    effective_source: "direct",
    effective_proxy_present: false,
    system_proxy_detected: false,
  },
};

const firstRunState: DesktopState = {
  readiness: {
    server: "unknown",
    runner: "unknown",
    exposure: "unknown",
    project: "none",
    runtime_ready: false,
    ready_for_chatgpt: false,
    summary: "WebCodex Service needs attention",
    summary_kind: "service_needs_attention",
    next_action: "Start or reconnect the WebCodex Service.",
    next_action_kind: "start_or_reconnect_service",
  },
  activity_sequence: 0,
  openai_tunnel_configured: true,
  openai_tunnel_config: {
    tunnel_id_present: true,
    api_key_present: true,
    source: "environment",
    saved_tunnel_id: null,
  },
  regular_tunnel_available: true,
  runtime_autostart: false,
  preferred_connection: "no_chat_gpt",
  tunnel_proxy: {
    mode: "auto",
    custom_url: null,
    effective_source: "direct",
    effective_proxy_present: false,
    system_proxy_detected: false,
  },
};

const projectlessReadyState: DesktopState = {
  ...readyState,
  project: null,
  saved_projects: [],
  readiness: {
    ...readyState.readiness,
    project: "none",
    runtime_ready: true,
    summary: "Runtime ready on this computer",
    summary_kind: "runtime_ready_local_only",
  },
};

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((resolvePromise, rejectPromise) => {
    resolve = resolvePromise;
    reject = rejectPromise;
  });
  return { promise, resolve, reject };
}

function setupState(): DesktopState {
  return {
    ...readyState,
    readiness: {
      ...readyState.readiness,
      server: "stopped",
      runner: "stopped",
      exposure: "disabled",
      project: "configured",
      runtime_ready: false,
      ready_for_chatgpt: false,
      summary: "WebCodex Service needs attention",
      summary_kind: "service_needs_attention",
      next_action: "Start or reconnect the WebCodex Service.",
      next_action_kind: "start_or_reconnect_service",
    },
    current_operation: null,
  };
}

function localSetupOperationState(
  phase: "running" | "cancelling" = "running",
  activitySequence = 1,
): DesktopState {
  return {
    ...setupState(),
    activity_sequence: activitySequence,
    current_operation: {
      id: "desktop-operation-a",
      kind: "local_setup",
      phase,
      started_at_ms: 1_000,
      cancellable: true,
    },
  };
}

function renderApp() {
  return render(
    <LocaleProvider>
      <App />
    </LocaleProvider>,
  );
}

describe("semantic Desktop UI", () => {
  // Avoid computing accessible names for every button in the application
  // on each step of a multi-page flow. Check the matched control itself.
  function labeledButton(label: string, name: string | RegExp = label) {
    const button = screen.getByText(label, { selector: "button, button *" }).closest("button");
    expect(button).toHaveRole("button");
    expect(button).toHaveAccessibleName(name);
    expect(button).toBeVisible();
    return button!;
  }

  function navigate(name: string) {
    fireEvent.click(within(screen.getByRole("navigation")).getByRole("button", { name }));
  }

  function changeServerConnection() {
    navigate("设置");
    fireEvent.click(screen.getByRole("tab", { name: "Runtime 与服务" }));
    const advanced = screen.getByText("更改 Server 连接").closest("details")!;
    fireEvent.click(within(advanced).getByText("高级", { selector: "summary" }));
    fireEvent.click(labeledButton("更改 Server 连接"));
  }

async function advancedFreshSetup() {
  await screen.findByRole("button", {name: "开始使用"});
  fireEvent.click(screen.getByRole("button", {name: "设置"}));
  fireEvent.click(screen.getByRole("tab", {name: "Runtime 与服务"}));
  fireEvent.click(screen.getByRole("button", {name: "准备这台电脑"}));
}
async function editTunnel() {
  fireEvent.click(await screen.findByRole("button", { name: "连接" }));
  fireEvent.click(screen.getByRole("button", { name: "编辑 ChatGPT" }));
  await screen.findByRole("dialog");
}

beforeEach(() => {
    vi.resetAllMocks();
    api.shellRestoreOnly.mockResolvedValue(false);
    api.shellBootstrapComplete.mockResolvedValue(undefined);
    api.readDesktopNavigation.mockResolvedValue(null);
    api.acknowledgeDesktopNavigation.mockResolvedValue(undefined);
    window.localStorage.removeItem("webcodex.desktop.appearance.v1");
    document.documentElement.removeAttribute("data-theme");
    document.documentElement.removeAttribute("data-appearance");
    tauriEvents.handler = null;
    tauriEvents.listen.mockImplementation(
      async (_eventName: string, handler: (event: { payload: unknown }) => void) => {
        tauriEvents.handler = handler;
        return () => {
          if (tauriEvents.handler === handler) tauriEvents.handler = null;
        };
      },
    );
    workspace.invoke.mockImplementation(async (_command: string, args: { request: { kind: string } }) => {
    switch (args.request.kind) {
      case "overview": return { projects_available: true, visible_projects: 1, projects_truncated: false,
        projects: [{ id: "agent:desktop:repo", path: "C:\\fixture\\repo", name: "repo", connected: true }],
        recent_sessions: { sessions: [], truncated: false, scan_truncated: false } };
      case "projects": return { projects: [{ id: "agent:desktop:repo", path: "C:\\fixture\\repo", name: "repo", connected: true }], total: 1, truncated: false };
      case "windows": return { windows: [] };
      case "extensions": return { project: "agent:desktop:repo", runner: "desktop", instructions: { files: [], scan_complete: true, truncated: false }, skills: { available: true, catalog: { skills: [] } }, plugins: { available: true, catalog: { plugins: [] } }, can_reload_plugins: true };
      case "sessions": return { sessions: [], truncated: false };
      default: throw new Error("Unexpected workspace request");
    }
  });

  api.runnerSettings.mockResolvedValue({ target: { config_path: "C:/fixture/runner.toml", client_id: "desktop", server_url: "http://localhost:1234" }, paths: { instruction_files: [], skill_roots: [] }, plugin_ids: [], can_restart: true });
  api.computerPermissions.mockResolvedValue({ supported: false, desktop_accessibility: false, desktop_screen_recording: false });
    api.activity.mockResolvedValue([]);
    api.getLaunchAtLogin.mockResolvedValue(false);
    api.openPowerShellInstallGuide.mockResolvedValue(undefined);
    api.setLaunchAtLogin.mockImplementation(async (enabled: boolean) => enabled);
    api.resumeSavedRuntime.mockResolvedValue(readyState);
    api.resumeSavedConnections.mockResolvedValue(readyState);
    api.configureEnvironment.mockResolvedValue(readyState);
    api.configureLocal.mockResolvedValue(projectlessReadyState);
    api.inspectLocalMigration.mockResolvedValue({ fingerprint: "original", resuming: false });
    api.observeChatgptActivity.mockResolvedValue(readyState);
    api.updateTunnelProxy.mockResolvedValue(readyState);
    api.startRegularTunnel.mockResolvedValue(readyState);
    api.stopRegularTunnel.mockResolvedValue(readyState);
    api.tunnelProfileAction.mockResolvedValue(readyState);
    api.saveTunnelProfile.mockResolvedValue(readyState);
  });

  it.each([false, true])("recreated UI restores state and pending page without resuming (runtime autostart=%s)", async (runtimeAutostart) => {
    api.shellRestoreOnly.mockResolvedValue(true);
    api.getState.mockResolvedValue({
      ...readyState,
      runtime_autostart: runtimeAutostart,
      // Exercise the original connection-autostart eligibility, not a profile
      // already marked started by the default fixture.
      connections: connectionSnapshot(connectionFixture({
        lifecycle: "stopped", ready: false, pid: null, health: "unknown",
        process_started: false, process_ready: false, tunnel_ready: false,
      })),
    });
    api.readDesktopNavigation.mockResolvedValueOnce({ sequence: 8, target: "settings" });
    renderApp();
    await waitFor(() => expect(api.acknowledgeDesktopNavigation).toHaveBeenCalledWith(8));
    expect(await screen.findByRole("heading", { level: 1, name: "Desktop 设置" })).toBeInTheDocument();
    await waitFor(() => expect(api.shellRestoreOnly).toHaveBeenCalled());
    expect(api.resumeSavedRuntime).not.toHaveBeenCalled();
    expect(api.resumeSavedConnections).not.toHaveBeenCalled();
  });

  it("opens service events from home", async () => {
    api.getState.mockResolvedValue(readyState);
    renderApp();
    fireEvent.click(await screen.findByRole("button", {name: /服务事件/}));
    expect(screen.getByRole("tab", {name: "服务事件", selected: true})).toBeVisible();
  });

  it("opens project sessions without changing the default Activity tab", async () => {
    api.getState.mockResolvedValue(readyState);
    renderApp();
    await screen.findByRole("heading", { level: 1, name: "概览" });
    navigate("项目");
    fireEvent.click(await screen.findByRole("button", {name: "repo · 工作会话"}));
    expect(screen.getByRole("button", {name: /项目.*repo/})).toBeVisible();
    navigate("项目");
    fireEvent.click(labeledButton("工作会话"));
    expect(screen.getByRole("tab", {name: "工作会话", selected: true})).toBeVisible();
    navigate("首页");
    navigate("活动");
    expect(screen.getByRole("tab", {name: "工具调用", selected: true})).toBeVisible();
  });

  it("does not enable lightweight until one-time Runtime autostart settles", async () => {
    const resumed = deferred<DesktopState>();
    api.getState.mockResolvedValue({ ...readyState, runtime_autostart: true });
    api.resumeSavedRuntime.mockReturnValueOnce(resumed.promise);
    renderApp();
    await waitFor(() => expect(api.resumeSavedRuntime).toHaveBeenCalledTimes(1));
    expect(api.shellBootstrapComplete).not.toHaveBeenCalled();
    resumed.resolve(readyState);
    await waitFor(() => expect(api.shellBootstrapComplete).toHaveBeenCalledTimes(1));
  });

  it("recreated persistent Environment skips eager refresh and only observes existing state", async () => {
    api.shellRestoreOnly.mockResolvedValue(true);
    api.getState.mockResolvedValue({ ...readyState, persistent_environment: "env-a" });
    renderApp();
    await screen.findByRole("heading", { level: 1, name: "概览" });
    await waitFor(() => expect(api.shellRestoreOnly).toHaveBeenCalledTimes(1));
    expect(api.refresh).not.toHaveBeenCalled();
    await waitFor(() => expect(api.shellBootstrapComplete).toHaveBeenCalledTimes(1));
  });

  it("offers explicit persistent local and remote setup from Runtime settings", async () => {
    api.getState.mockResolvedValue(projectlessReadyState);
    renderApp();
    await screen.findByRole("heading", { level: 1, name: "概览" });
    changeServerConnection();
    fireEvent.click(await screen.findByRole("button", { name: /使用这台电脑/ }));
    fireEvent.click(screen.getByRole("button", {name: "检查并继续"}));
    fireEvent.click(await screen.findByRole("button", {name: "确认保存并切换服务"}));
    await waitFor(() => expect(api.configureEnvironment).toHaveBeenCalledWith({
      mode: "create", expectedLocalTarget: {kind: "legacy", fingerprint: "original"}, serviceScope: "user",
    }));
  });

  it("joins as a viewer with an existing user credential and no pairing", async () => {
    api.getState.mockResolvedValue(firstRunState); renderApp();
    await advancedFreshSetup();
    fireEvent.click(screen.getByText("高级"));
    fireEvent.click(screen.getByRole("button", { name: /仅查看/ }));
    fireEvent.change(screen.getByLabelText("Server URL"), { target: { value: "https://server.example" } });
    fireEvent.change(screen.getByLabelText("用户 API 凭据"), { target: { value: "wc_user_secret" } });
    expect(screen.queryByLabelText("一次性配对码")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "连接电脑" }));
    await waitFor(() => expect(api.configureEnvironment).toHaveBeenCalledWith({
      mode: "join", serverUrl: "https://server.example", projectPath: null, runner: false, serviceScope:"user",
      pairingCode: null, userToken: "wc_user_secret", replacePairingCode: false,
    }));
  });

  it("clears a submitted one-time code after a failed projectless Runner join", async () => {
    api.getState.mockResolvedValue(firstRunState);
    api.configureEnvironment.mockRejectedValueOnce({ code: "pairing_code_invalid", message: "Pairing failed", next_action: "Use a new code." });
    renderApp();
    await advancedFreshSetup();
    fireEvent.click(screen.getByRole("button", { name: /连接其他电脑/ }));
    fireEvent.change(screen.getByLabelText("Server URL"), { target: { value: "https://server.example" } });
    const code = screen.getByLabelText("一次性配对码");
    fireEvent.change(code, { target: { value: "wc_pair_once" } });
    fireEvent.click(screen.getByRole("button", { name: "连接电脑" }));
    await waitFor(() => expect(api.configureEnvironment).toHaveBeenCalledWith({
      mode: "join", serverUrl: "https://server.example", projectPath: null, runner: true, serviceScope:"user",
      pairingCode: "wc_pair_once", userToken: null, replacePairingCode: false,
    }));
    expect(code).toHaveValue("");
    expect(await screen.findByRole("alert")).toHaveTextContent("pairing_code_invalid");
  });

  it("groups navigation while preserving shortcut order and persists the selected appearance", async () => {
    api.getState.mockResolvedValue(readyState);
    renderApp();
    const appearance = await screen.findByRole("button", { name: "外观" });
    expect(appearance).toHaveAttribute("aria-description", "外观 · 跟随系统");

    expect(screen.getByText("工作")).toBeInTheDocument();
    expect(screen.getByText("配置")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "首页" })).toHaveAttribute("aria-keyshortcuts", "Control+1 Meta+1");
    expect(screen.getByRole("button", { name: "设置" })).toHaveAttribute("aria-keyshortcuts", "Control+6 Meta+6");

    fireEvent.click(appearance);
    expect(appearance).toHaveAttribute("aria-description", "外观 · 浅色");
    fireEvent.click(appearance);
    await waitFor(() => expect(document.documentElement).toHaveAttribute("data-theme", "dark"));
    expect(document.documentElement).toHaveAttribute("data-appearance", "dark");
    expect(window.localStorage.getItem("webcodex.desktop.appearance.v1")).toBe("dark");
  });

  it.each([
    ["manual", "resolve"], ["manual", "reject"],
    ["automatic", "resolve"], ["automatic", "reject"],
  ] as const)("suspends workspace polling during %s runtime refresh (%s)", async (trigger, outcome) => {
    const selected = { ...readyState, persistent_environment: trigger === "automatic" ? "fixture-environment" : null };
    api.getState.mockResolvedValue(selected);
    if (trigger === "automatic") api.refresh.mockResolvedValueOnce(selected);
    const runtime = deferred<DesktopState>();
    let refreshing = false;
    let inventoryUpdated = false;
    api.refresh.mockImplementation(() => { refreshing = true; return runtime.promise; });
    const normal = workspace.invoke.getMockImplementation()!;
    workspace.invoke.mockImplementation((command, args) => {
      if (refreshing) return Promise.reject(new Error("workspace_unavailable"));
      if (args.request.kind === "projects") return Promise.resolve(normal(command, args)).then(value => {
        const projects = inventoryUpdated ? [...value.projects, { ...value.projects[0], id: "agent:desktop:another", path: "/fixture/another" }] : value.projects;
        return { ...value, projects, total: projects.length };
      });
      return normal(command, args);
    });
    vi.useFakeTimers();
    const view = renderApp();
    try {
      await act(async () => {});
      expect(screen.getByRole("button", {name:/^项目\s*1$/})).toBeInTheDocument();
      // Isolate runtime observation from the independent 30-second activity observer.
      fireEvent.blur(window);
      const before = workspace.invoke.mock.calls.length;
      if (trigger === "manual") fireEvent.click(screen.getByRole("button", { name: "刷新" }));
      else await act(async () => { await vi.advanceTimersByTimeAsync(1_500); });
      await act(async () => { await vi.advanceTimersByTimeAsync(30_000); });
      expect(workspace.invoke.mock.calls.length).toBe(before);
      expect(screen.getByRole("button", {name:/^项目\s*1$/})).toBeInTheDocument();
      expect(screen.queryByText("暂时无法刷新，请检查连接后重试。")).not.toBeInTheDocument();
      await act(async () => {
        refreshing = false;
        inventoryUpdated = true;
        if (outcome === "resolve") runtime.resolve({ ...selected, project: null });
        else runtime.reject({ code: "refresh_failed", message: "Fixture refresh failure" });
      });
      const count = () => workspace.invoke.mock.calls.filter(([, args]) => args.request.kind === "overview").length;
      expect(count()).toBe(2);
      expect(screen.getByRole("heading", { level: 1 })).toHaveTextContent("概览");
      expect(screen.getByRole("button", {name:/^项目\s*2$/})).toBeInTheDocument();
      expect(screen.queryByText("暂时无法刷新，请检查连接后重试。")).not.toBeInTheDocument();
      if (trigger === "manual") {
        await act(async () => { await vi.advanceTimersByTimeAsync(15_000); });
        expect(count()).toBe(3);
      }
    } finally {
      view.unmount();
      vi.useRealTimers();
    }
  });

  it("does not accelerate Workspace polling across repeated automatic runtime observations", async () => {
    const selected = { ...readyState, persistent_environment: "fixture-environment" };
    api.getState.mockResolvedValue(selected);
    api.refresh.mockResolvedValueOnce(selected);
    api.refresh.mockImplementation(() => new Promise(resolve => {
      window.setTimeout(() => resolve(selected), 100);
    }));
    vi.useFakeTimers();
    const view = renderApp();
    try {
      await act(async () => {});
      fireEvent.blur(window);
      const count = () => workspace.invoke.mock.calls.filter(([, args]) => args.request.kind === "overview").length;
      expect(count()).toBe(1);
      await act(async () => { await vi.advanceTimersByTimeAsync(6_000); });
      expect(api.refresh.mock.calls.length).toBeGreaterThan(2);
      expect(count()).toBe(1);
      await act(async () => { await vi.advanceTimersByTimeAsync(10_000); });
      expect(count()).toBeGreaterThanOrEqual(2);
    } finally {
      view.unmount();
      vi.useRealTimers();
    }
  });

  it.each(["startup", "poll"] as const)("shows the competing operation after a persistent %s refresh collision", async trigger => {
    vi.useFakeTimers();
    const idle = { ...readyState, persistent_environment: "fixture-environment" };
    const running = { ...idle, current_operation: localSetupOperationState().current_operation };
    api.getState.mockResolvedValueOnce(idle).mockResolvedValueOnce(running).mockResolvedValue(idle);
    if (trigger === "poll") api.refresh.mockResolvedValueOnce(idle);
    api.refresh.mockRejectedValueOnce({ code: "desktop_operation_busy", message: "Busy", next_action: "Wait" });
    const view = renderApp();
    try {
      await act(async () => {});
      if (trigger === "poll") await act(async () => { await vi.advanceTimersByTimeAsync(1_500); });
      expect(screen.getByRole("status", { name: "当前 Desktop 操作" })).toHaveAttribute("data-webcodex-operation", "local_setup");
      expect(screen.getByRole("button", { name: "停止当前操作" })).toBeEnabled();
      expect(screen.queryByRole("alert")).not.toBeInTheDocument();
      await act(async () => { await vi.advanceTimersByTimeAsync(1_000); });
      expect(screen.queryByRole("status", { name: "当前 Desktop 操作" })).not.toBeInTheDocument();
      expect(api.cancelOperation).not.toHaveBeenCalled();
    } finally {
      view.unmount();
      vi.useRealTimers();
    }
  });

  it("treats a Refresh collision with an already running Desktop operation as state observation", async () => {
    api.getState
      .mockResolvedValueOnce(readyState)
      .mockResolvedValueOnce(localSetupOperationState());
    api.refresh.mockRejectedValueOnce({
      code: "desktop_operation_busy",
      message: "Another Desktop operation is still running",
      next_action: "Wait for the current operation to finish.",
    });
    renderApp();
    fireEvent.click(await screen.findByRole("button", { name: "刷新" }));
    await waitFor(() => expect(api.getState).toHaveBeenCalledTimes(2));
    expect(screen.getByRole("status", { name: "当前 Desktop 操作" })).toBeInTheDocument();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("keeps a user stop consistent after refresh and offers Start", async () => {
    const stopped = { ...setupState(), readiness: { ...setupState().readiness, summary_kind: "runtime_stopped" as const } };
    api.getState.mockResolvedValue(stopped); api.refresh.mockResolvedValue(stopped);
    renderApp();
    await screen.findByRole("heading", { name: "概览", level: 1 });
    expect(screen.getByRole("status")).toHaveTextContent("WebCodex · 已停止");
    expect(screen.getByRole("button", { name: "启动 WebCodex" })).toBeEnabled();
    fireEvent.click(screen.getByRole("button", { name: "刷新" }));
    await waitFor(() => expect(api.refresh).toHaveBeenCalledTimes(1));
    expect(screen.getByRole("status")).toHaveTextContent("WebCodex · 已停止");
    expect(api.resumeSavedRuntime).not.toHaveBeenCalled();
  });

  it("retries and repeats Tunnel ID copying without restarting or exposing an API key", async () => {
    clipboard.writeText.mockRejectedValueOnce(new Error("clipboard denied")).mockResolvedValue(undefined);
    api.getState.mockResolvedValue({ ...readyState,
      openai_tunnel_config: { ...readyState.openai_tunnel_config, effective_tunnel_id: "tunnel_fixture" },
      connections: connectionSnapshot(connectionFixture()),
    });
    renderApp();
    fireEvent.click(await screen.findByRole("button", { name: "连接" }));
    const copy = screen.getByRole("button", { name: "复制 ID ChatGPT" });
    fireEvent.click(copy);
    expect(await screen.findByRole("alert")).toBeInTheDocument();
    fireEvent.click(copy); await waitFor(() => expect(copy).toHaveTextContent("已复制"));
    fireEvent.click(copy);
    await waitFor(() => expect(clipboard.writeText).toHaveBeenCalledTimes(3));
    expect(clipboard.writeText).toHaveBeenLastCalledWith("tunnel_fixture");
    expect(api.startRegularTunnel).not.toHaveBeenCalled(); expect(api.stopRegularTunnel).not.toHaveBeenCalled();
    expect(screen.queryByLabelText("API key")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "编辑 ChatGPT" }));
    expect(await screen.findByLabelText("API key")).toHaveValue("");
  });

  it("shows named project results and hides routine process events", async () => {
    api.getState.mockResolvedValue(readyState);
    api.activity.mockResolvedValue([
      { sequence: 1, timestamp_ms: 1, source: "desktop", level: "info", event_kind: "operation_started", message: "Desktop operation started: local_project_activate" },
      { sequence: 2, timestamp_ms: 2, source: "runner", level: "info", event_kind: "process_started", message: "" },
      { sequence: 3, timestamp_ms: 3, source: "desktop", level: "info", event_kind: "project_activated", message: "sample-project" },
    ]);
    renderApp(); await screen.findByRole("heading", { name: "概览", level: 1 });
    fireEvent.click(screen.getByRole("button", { name: "活动" }));
    expect(screen.getByRole("tab", { name: "工具调用" })).toHaveAttribute("aria-selected", "true");
    expect(screen.queryByText("已切换到 sample-project")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("tab", { name: "服务事件" }));
    await screen.findByText("已切换到 sample-project");
    expect(screen.getAllByRole("article")).toHaveLength(2);
    expect(screen.getAllByRole("article")[0]).toHaveTextContent("已切换到 sample-project");
  });

  it("starts the named profile only after explicit action and permits retry", async () => {
    api.getState.mockResolvedValue(readyState);
    api.tunnelProfileAction.mockRejectedValueOnce({ code: "tunnel_unavailable", message: "private-error-must-not-render", next_action: "Check network" });
    renderApp(); fireEvent.click(await screen.findByRole("button", { name: "连接" }));
    expect(api.tunnelProfileAction).not.toHaveBeenCalled();
    const start = screen.getByRole("button", { name: "启动 ChatGPT" });
    fireEvent.click(start); expect(await screen.findByRole("alert")).toHaveTextContent("Tunnel 连接中断或无法访问网络");
    expect(document.body.textContent).not.toContain("private-error-must-not-render");
    await waitFor(() => expect(start).toBeEnabled()); fireEvent.click(start);
    await waitFor(() => expect(api.tunnelProfileAction).toHaveBeenCalledTimes(2));
    expect(api.tunnelProfileAction).toHaveBeenLastCalledWith("default", "start");
    await waitFor(() => expect(screen.queryByRole("alert")).not.toBeInTheDocument());
    expect(api.startRegularTunnel).not.toHaveBeenCalled();
  });

  it("keeps a failed owned profile stoppable without duplicating its process", async () => {
    api.getState.mockResolvedValue({ ...readyState, connections: connectionSnapshot(connectionFixture({
      lifecycle: "error", ready: false, last_error: "stop_failed",
      process_started: true, process_ready: true, tunnel_ready: false, local_mcp_ready: true,
      failure_stage: "tunnel_control_plane", reason_code: "tunnel_control_plane_probe_failed",
    })) });
    api.tunnelProfileAction.mockRejectedValueOnce({ code: "tunnel_unavailable", message: "Stop failed", next_action: "Retry stop" });
    renderApp(); fireEvent.click(await screen.findByRole("button", { name: "连接" }));
    expect(screen.queryByRole("button", { name: "启动 ChatGPT" })).not.toBeInTheDocument();
    const profile = within(screen.getByRole("article", { name: "ChatGPT" }));
    expect(profile.getByText("详情", { selector: "summary" })).toHaveAttribute("aria-label", "详情 ChatGPT");
    expect(profile.getByText("tunnel_control_plane")).not.toBeVisible();
    fireEvent.click(profile.getByText("详情", { selector: "summary" }));
    expect(profile.getByText("tunnel_control_plane")).toBeVisible();
    expect(profile.getByText("tunnel_control_plane_probe_failed")).toBeVisible();
    const stop = screen.getByRole("button", { name: "停止 ChatGPT" });
    fireEvent.click(stop); expect(await screen.findByRole("alert")).toHaveTextContent("Tunnel 连接中断或无法访问网络");
    await waitFor(() => expect(stop).toBeEnabled()); fireEvent.click(stop);
    await waitFor(() => expect(screen.getByRole("button", { name: "启动 ChatGPT" })).toBeEnabled());
    expect(api.tunnelProfileAction).toHaveBeenLastCalledWith("default", "stop");
    expect(api.startRegularTunnel).not.toHaveBeenCalled();
  });

  it("presents Projects as observed runtime state without a manual Add Project action", async () => {
    api.getState.mockResolvedValue(readyState);
    renderApp(); await screen.findByRole("heading", { level: 1, name: "概览" });
    expect(screen.queryByRole("heading", { name: "repo" })).not.toBeInTheDocument();
    expect(screen.queryByText("当前项目")).not.toBeInTheDocument();
    expect(screen.queryByText(/responsible process|Runtime Bearer|Runner 中执行/)).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "项目" }));
    expect(screen.getByRole("heading", { level: 1, name: /^项目/ })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "添加项目" })).not.toBeInTheDocument();
    expect(api.configureLocal).not.toHaveBeenCalled();
    expect(api.activateLocalProject).not.toHaveBeenCalled();
  });

  it("saves a selected profile with write-only credentials through one backend mutation", async () => {
    let observed = readyState;
    api.getState.mockImplementation(async () => observed);
    const saved = { ...readyState, connections: connectionSnapshot(connectionFixture({ tunnel_id: "tunnel_saved", revision: 2 })) };
    const submitted: unknown[] = [];
    api.saveTunnelProfile.mockImplementation(async request => {
      submitted.push(structuredClone(request));
      observed = saved;
      return saved;
    });
    renderApp(); await editTunnel();
    fireEvent.change(screen.getByLabelText("Tunnel ID"), { target: { value: "tunnel_saved" } });
    const key = screen.getByLabelText("API key"); expect(key).toHaveAttribute("type", "password");
    fireEvent.change(key, { target: { value: "test-only-key" } });
    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() => expect(submitted).toHaveLength(1));
    expect(submitted[0]).toMatchObject({ id: "default", tunnel_id: "tunnel_saved", api_key: "test-only-key", expected_revision: 1 });
    await waitFor(() => expect(screen.queryByLabelText("API key")).not.toBeInTheDocument());
    expect(document.body.textContent).not.toContain("test-only-key");
    expect(api.startRegularTunnel).not.toHaveBeenCalled(); expect(api.resumeSavedRuntime).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "编辑 ChatGPT" }));
    expect(screen.getByLabelText("API key")).toHaveValue("");
    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() => expect(submitted).toHaveLength(2));
    expect(submitted[1]).toMatchObject({ id: "default", api_key: null, expected_revision: 2 });
    expect(api.restartOwnedRunner).not.toHaveBeenCalled();
  });

  it("clears submitted profile keys on save failure without submitting local runtime setup", async () => {
    api.getState.mockResolvedValue(readyState);
    api.saveTunnelProfile.mockRejectedValueOnce({ code: "tunnel_config_save_failed", message: "Could not save", next_action: "Retry." });
    renderApp(); await editTunnel();
    const tunnelInput = screen.getByLabelText("Tunnel ID");
    fireEvent.change(tunnelInput, { target: { value: "tunnel_test" } });
    const key = screen.getByLabelText("API key");
    fireEvent.change(key, { target: { value: "test-only-key" } });
    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    expect(await screen.findByRole("alert")).toBeInTheDocument();
    expect(api.configureEnvironment).not.toHaveBeenCalled();
    expect(api.configureLocal).not.toHaveBeenCalled();
    expect(key).toHaveValue(""); expect(tunnelInput).toHaveValue("tunnel_test");
  });

  it("supports keyboard navigation without intercepting activity search typing", async () => {
    api.getState.mockResolvedValue(readyState);
    api.activity.mockResolvedValue([
      { sequence: 1, timestamp_ms: 1, source: "runner", level: "info", event_kind: "process_started", message: "" },
      { sequence: 2, timestamp_ms: 2, source: "service", level: "error", event_kind: "process_exited", message: "" },
    ]);
    renderApp();
    await screen.findByRole("button", { name: "活动" });
    const language = screen.getByRole("button", { name: "界面语言" });
    language.focus();
    fireEvent.keyDown(language, { key: "3", metaKey: true });
    fireEvent.click(screen.getByRole("tab", { name: "服务事件" }));
    const search = screen.getByRole("searchbox");
    await waitFor(() => expect(screen.getAllByRole("article")).toHaveLength(1));
    fireEvent.click(screen.getByRole("checkbox", { name: "显示进程详情" }));
    expect(screen.getAllByRole("article")).toHaveLength(2);
    fireEvent.click(screen.getByRole("checkbox", { name: "只看警告和错误" }));
    expect(screen.getAllByRole("article")).toHaveLength(1);
    fireEvent.change(search, { target: { value: "no matching source" } });
    expect(screen.queryByRole("article")).not.toBeInTheDocument();
    expect(screen.getByText("没有匹配的活动，请调整搜索或筛选条件。")).toBeInTheDocument();
    fireEvent.keyDown(search, { key: "a", ctrlKey: true });
    expect(screen.getByRole("searchbox")).toBeInTheDocument();
    fireEvent.change(search, { target: { value: "" } });
    fireEvent.click(screen.getByRole("checkbox", { name: "只看警告和错误" }));
    expect(screen.getAllByRole("article")).toHaveLength(2);
    fireEvent.keyDown(window, { key: "2", ctrlKey: true });
    expect(screen.getByRole("button", { name: "项目" })).toHaveAttribute("aria-current", "page");
    expect(screen.getByRole("main")).toHaveFocus();
    fireEvent.keyDown(window, { key: ",", metaKey: true });
    expect(screen.getByRole("button", { name: "设置" })).toHaveAttribute("aria-current", "page");
  });

  it("keeps a ready projectless Runtime usable without exposing project registration controls", async () => {
    api.getState.mockResolvedValue(projectlessReadyState);
    api.observeChatgptActivity.mockResolvedValue(projectlessReadyState);

    renderApp();
    await screen.findByRole("heading", { level: 1, name: "概览" });
    expect(screen.getByRole("complementary")).toHaveTextContent("WebCodex · 运行中");
    expect(screen.queryByRole("status")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "项目" }));
    expect(screen.queryByRole("button", { name: /添加项目|切换项目|Use project|Select project/ })).not.toBeInTheDocument();
    expect(api.activateLocalProject).not.toHaveBeenCalled();
    expect(api.configureLocal).not.toHaveBeenCalled();
  });

  it("reuses a saved remote Runner without a default project or another pairing code", async () => {
    const serverUrl = "https://server.example.test";
    const projectlessRemote: DesktopState = {
      ...readyState,
      workspace_runner: { config_path: "C:/fixture/runner.toml", client_id: "desktop", server_url: serverUrl },
      topology: {
        experience: "full",
        server: { kind: "remote", url: serverUrl },
        runner: { kind: "local" },
        exposure: { kind: "existing_https", url: serverUrl },
        enrollment: { kind: "managed_pairing" },
      },
      project: null,
      saved_projects: [],
      readiness: { ...readyState.readiness, project: "none" },
    };
    api.getState.mockResolvedValue(projectlessRemote);
    api.observeChatgptActivity.mockResolvedValue(projectlessRemote);
    api.configureEnvironment.mockResolvedValue(projectlessRemote);

    renderApp();
    await screen.findByRole("heading", { level: 1, name: "概览" });
    changeServerConnection();
    fireEvent.click(labeledButton("连接其他电脑", /连接其他电脑/));
    expect(screen.getByText("将复用现有连接")).toBeInTheDocument();
    expect(screen.queryByLabelText("一次性配对码")).not.toBeInTheDocument();

    fireEvent.click(screen.getByText("高级"));
    expect(labeledButton("选择文件夹")).toBeEnabled();
    fireEvent.click(labeledButton("连接电脑"));
    await waitFor(() => expect(api.configureEnvironment).toHaveBeenCalledWith(expect.objectContaining({
      mode: "join", serverUrl, projectPath: null, runner: true, pairingCode: null,
    })));
  });

  it("does not start a duplicate Tunnel when local setup runs while one is already active", async () => {
    const tunneledState: DesktopState = {
      ...readyState,
      persistent_environment: "saved-environment",
      topology: { ...readyState.topology!, exposure: { kind: "open_ai_tunnel" } },
      connections: connectionSnapshot(connectionFixture()),
      preferred_connection: "open_ai_tunnel",
    };
    api.getState.mockResolvedValue(tunneledState);
    api.refresh.mockResolvedValue(tunneledState);
    api.observeChatgptActivity.mockResolvedValue(tunneledState);
    api.configureEnvironment.mockResolvedValue(tunneledState);

    renderApp();
    await screen.findByRole("heading", { level: 1, name: "概览" });
    changeServerConnection();
    fireEvent.click(labeledButton("使用这台电脑", /使用这台电脑/));
    expect(screen.queryByRole("checkbox", { name: "配置完成后连接 ChatGPT" })).not.toBeInTheDocument();
    fireEvent.click(labeledButton("开始配置"));

    await waitFor(() => expect(api.configureEnvironment).toHaveBeenCalledWith(expect.objectContaining({ mode: "create", runner: true })));
    expect(api.startRegularTunnel).not.toHaveBeenCalled();
    expect(await screen.findByRole("tab", {name:"Runtime 与服务"})).toHaveAttribute("aria-selected", "true");
  });

  it("navigates by accessible role/name and marks the current page", async () => {
    api.getState.mockResolvedValue(readyState); renderApp();
    await screen.findByRole("heading", { level: 1, name: "概览" });
    const home = screen.getByRole("button", { name: "首页" }); expect(home).toHaveAttribute("aria-current", "page");
    fireEvent.click(screen.getByRole("button", { name: "连接" }));
    expect(screen.getByRole("heading", { level: 1, name: "连接" })).toBeInTheDocument();
    expect(home).not.toHaveAttribute("aria-current");
    expect(screen.getByRole("button", { name: "连接" })).toHaveAttribute("aria-current", "page");
    expect(within(screen.getByRole("article", { name: "ChatGPT" })).getByRole("heading", { name: "ChatGPT", level: 2 })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "编辑 ChatGPT" })).toBeEnabled();
    expect(screen.queryByLabelText("API key")).not.toBeInTheDocument();
  });

  it("separates observed ChatGPT use from Desktop-managed tunnel state", async () => {
    const observed = { ...readyState, chatgpt_activity: { observed: true, last_meaningful_activity_at_ms: Date.now() - 40_000 } };
    api.getState.mockResolvedValue(observed); api.observeChatgptActivity.mockResolvedValue(observed); renderApp();
    await screen.findByRole("heading", { level: 1, name: "概览" });
    expect(screen.getByText(/最近 ChatGPT 活动/)).toBeInTheDocument();
    expect(screen.queryByText(/个本地就绪/)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "连接" }));
    expect(screen.getByText(/最近 ChatGPT 活动/)).toBeInTheDocument();
    expect(screen.queryByText(/ChatGPT 未连接|等待 ChatGPT|已验证 ChatGPT 使用/)).not.toBeInTheDocument();
  });

  it("does not equate an unmanaged Desktop tunnel with ChatGPT being disconnected", async () => {
    api.getState.mockResolvedValue(readyState); renderApp();
    await screen.findByRole("heading", { level: 1, name: "概览" });
    // Activity observation may enter Pending before this assertion: neither state means the Tunnel is disconnected.
    expect(screen.getByRole("button", { name: /ChatGPT/ }))
      .toHaveTextContent(/(尚未检查|正在检查|尚未观察到) ChatGPT 活动/);
    expect(screen.getByRole("complementary")).toHaveTextContent("WebCodex · 运行中");
    expect(screen.queryByRole("status")).not.toBeInTheDocument();
    expect(screen.queryByText(/ChatGPT 未连接|等待 ChatGPT|不代表 ChatGPT/)).not.toBeInTheDocument();
  });

  it("distinguishes a pending or failed ChatGPT read from a successfully empty observation", async () => {
    const pending = deferred<DesktopState>();
    api.getState.mockResolvedValue(readyState);
    api.observeChatgptActivity.mockReturnValueOnce(pending.promise);
    renderApp();
    await screen.findByText(/正在检查 ChatGPT 活动/);
    expect(screen.queryByText(/尚未观察到 ChatGPT 活动/)).not.toBeInTheDocument();

    await act(async () => { pending.reject({ code: "webcodex_command_failed" }); });
    await screen.findByText(/无法检查 ChatGPT 活动/);
    expect(screen.queryByText(/尚未观察到 ChatGPT 活动/)).not.toBeInTheDocument();

    api.observeChatgptActivity.mockResolvedValue({ ...readyState, chatgpt_activity: { observed: false, last_meaningful_activity_at_ms: null } });
    await act(async () => { window.dispatchEvent(new Event("blur")); });
    await act(async () => { window.dispatchEvent(new Event("focus")); });
    await screen.findByText(/尚未观察到 ChatGPT 活动/);
    expect(screen.queryByText(/无法检查 ChatGPT 活动/)).not.toBeInTheDocument();
    expect(api.observeChatgptActivity).toHaveBeenCalledTimes(2);
  });

  it("discards a late ChatGPT read failure after the displayed project identity changes", async () => {
    const pending = deferred<DesktopState>();
    const switched: DesktopState = { ...readyState, project: { ...readyState.project!, runtime_project_id: "agent:desktop:other" } };
    api.getState.mockResolvedValue(readyState);
    api.observeChatgptActivity.mockReturnValueOnce(pending.promise).mockResolvedValue(switched);
    renderApp();
    await screen.findByText(/正在检查 ChatGPT 活动/);
    api.getState.mockResolvedValue(switched);
    api.refresh.mockResolvedValue(switched);
    fireEvent.click(screen.getByRole("button", { name: "刷新" }));
    await screen.findByText(/尚未检查 ChatGPT 活动/);
    await waitFor(() => expect(api.observeChatgptActivity).toHaveBeenCalledTimes(2));
    await act(async () => { pending.reject({ code: "webcodex_command_failed" }); });
    expect(screen.getByText(/尚未检查 ChatGPT 活动/)).toBeInTheDocument();
    expect(screen.queryByText(/无法检查 ChatGPT 活动/)).not.toBeInTheDocument();
    expect(screen.queryByText(/尚未观察到 ChatGPT 活动/)).not.toBeInTheDocument();
  });

  it("rechecks ChatGPT use when the user returns to an already-open Desktop", async () => {
    vi.useFakeTimers();
    try {
      const observed: DesktopState = {
        ...readyState,
        chatgpt_activity: {
          observed: true,
          last_meaningful_activity_at_ms: 5_000,
        },
      };
      let serverObserved = false;
      api.getState.mockImplementation(async () => serverObserved ? observed : readyState);
      api.observeChatgptActivity.mockImplementation(async () => serverObserved ? observed : readyState);
      const view = renderApp();
      await act(async () => {
        await Promise.resolve();
        await Promise.resolve();
        await Promise.resolve();
      });
      expect(api.observeChatgptActivity).toHaveBeenCalledTimes(1);
      expect(screen.queryByText("已验证 ChatGPT 使用")).not.toBeInTheDocument();

      await act(async () => {
        window.dispatchEvent(new Event("blur"));
        await Promise.resolve();
      });
      serverObserved = true;
      await act(async () => {
        window.dispatchEvent(new Event("focus"));
        await Promise.resolve();
        await Promise.resolve();
      });

      expect(api.observeChatgptActivity).toHaveBeenCalledTimes(2);
      expect(screen.getByText(/最近 ChatGPT 活动/)).toBeInTheDocument();
      expect(screen.queryByText(/ChatGPT 未连接|等待 ChatGPT/)).not.toBeInTheDocument();

      await act(async () => {
        await vi.advanceTimersByTimeAsync(60_000);
      });
      expect(api.observeChatgptActivity).toHaveBeenCalledTimes(4);
      view.unmount();
    } finally {
      vi.useRealTimers();
    }
  });

  it("opens a write-only Tunnel editor only on request and cancels without effects", async () => {
    const missing = { ...readyState, connections: connectionSnapshot() };
    api.getState.mockResolvedValue(missing); renderApp();
    fireEvent.click(await screen.findByRole("button", { name: "连接" }));
    expect(screen.queryByLabelText("API key")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "添加连接" }));
    expect(await screen.findByLabelText("API key")).toHaveValue(""); expect(screen.getByLabelText("Tunnel ID")).toHaveValue("");
    expect(screen.getByRole("button", { name: "保存" })).toBeDisabled();
    fireEvent.change(screen.getByLabelText("名称"), { target: { value: "ChatGPT Personal" } });
    fireEvent.change(screen.getByLabelText("Tunnel ID"), { target: { value: "tunnel_fixture" } });
    expect(screen.getByRole("button", { name: "保存" })).toBeDisabled();
    fireEvent.change(screen.getByLabelText("API key"), { target: { value: "test-only" } });
    expect(screen.getByRole("button", { name: "保存" })).toBeEnabled();
    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    expect(screen.queryByLabelText("API key")).not.toBeInTheDocument();
    expect(api.saveTunnelProfile).not.toHaveBeenCalled(); expect(api.tunnelProfileAction).not.toHaveBeenCalled();
  });

  it("navigates to existing Activity and Settings pages from the tray host event", async () => {
    api.getState.mockResolvedValue(readyState);
    renderApp();
    await screen.findByRole("heading", { level: 1, name: "概览" });
    await waitFor(() => expect(tauriEvents.handler).not.toBeNull());

    api.readDesktopNavigation.mockResolvedValueOnce({ sequence: 1, target: "settings" });
    act(() => {
      tauriEvents.handler?.({ payload: "settings" });
    });
    expect(await screen.findByRole("heading", { level: 1, name: "Desktop 设置" })).toBeInTheDocument();

    api.readDesktopNavigation.mockResolvedValueOnce({ sequence: 2, target: "activity" });
    act(() => {
      tauriEvents.handler?.({ payload: "activity" });
    });
    expect(await screen.findByRole("heading", { level: 1, name: "活动" })).toBeInTheDocument();
    await waitFor(() => expect(api.activity).toHaveBeenCalled());

    act(() => {
      tauriEvents.handler?.({ payload: "https://example.invalid" });
    });
    expect(screen.getByRole("button", { name: "活动" })).toHaveAttribute("aria-current", "page");
  });

  it("reads and updates Launch at Login through the narrow Desktop host API", async () => {
    api.getState.mockResolvedValue(readyState);
    renderApp();
    await screen.findByRole("heading", { level: 1, name: "概览" });
    fireEvent.click(screen.getByRole("button", { name: "设置" }));

    const launchAtLogin = await screen.findByRole("checkbox", { name: "登录时启动 WebCodex" });
    await waitFor(() => expect(launchAtLogin).toBeEnabled());
    expect(launchAtLogin).not.toBeChecked();
    expect(screen.getByText("继续在后台运行")).toBeInTheDocument();

    fireEvent.click(launchAtLogin);
    await waitFor(() => expect(api.setLaunchAtLogin).toHaveBeenCalledWith(true));
    await waitFor(() => expect(launchAtLogin).toBeChecked());
  });

  it("shows the local defaults on fresh launch without setup or service effects", async () => {
    api.getState.mockResolvedValue(firstRunState); renderApp();
    expect(await screen.findByRole("button", {name: "开始使用"})).toBeEnabled();
    expect(screen.queryByText("高级")).toBeNull();
    expect(api.configureLocal).not.toHaveBeenCalled();
    expect(api.configureEnvironment).not.toHaveBeenCalled();
    expect(api.resumeSavedRuntime).not.toHaveBeenCalled();
    expect(api.resumeSavedConnections).not.toHaveBeenCalled();
    expect(api.startRegularTunnel).not.toHaveBeenCalled();
    expect(api.startQuickShare).not.toHaveBeenCalled();
  });

  it.each(["create", "join"] as const)("finishes fresh %s setup with independent choices for apps and projects", async mode => {
    api.getState.mockResolvedValue(firstRunState);
    const configured = {...projectlessReadyState,persistent_environment:"fresh-env",topology:{...projectlessReadyState.topology!,server: mode === "create" ? {kind:"local" as const} : {kind:"remote" as const,url:"https://main.example"}}};
    api.configureEnvironment.mockResolvedValue(configured);
    renderApp();
    await screen.findByRole("button", {name: "开始使用"});
    if (mode === "join") {
      await advancedFreshSetup();
      fireEvent.click(screen.getByRole("button", {name: /连接其他电脑/}));
      fireEvent.change(screen.getByLabelText("Server URL"),{target:{value:"https://main.example"}});
      fireEvent.change(screen.getByLabelText("一次性配对码"),{target:{value:"one-time-code"}});
    }
    fireEvent.click(screen.getByRole("button",{name:mode === "create" ? "开始使用" : "连接电脑"}));
    if (mode === "create") expect(await screen.findByRole("heading", {name:"连接 Gemini"})).toBeVisible();
    else expect(await screen.findByRole("tab", {name:"Runtime 与服务"})).toBeVisible();
    expect(api.configureEnvironment).toHaveBeenCalledWith(expect.objectContaining({mode,runner:true,projectPath:null}));
    expect(api.configureLocal).not.toHaveBeenCalled();
    expect(screen.queryByRole("button", {name: "添加 ChatGPT Tunnel"})).toBeNull();
  });

  it("keeps PowerShell 7 guidance available in manual local recovery without requiring a project", async () => {
    const missingPwsh: DesktopState = {
      ...readyState,
      powershell_runtime: {
        pwsh_available: false,
        windows_powershell_available: true,
      },
    };
    api.getState.mockResolvedValue(missingPwsh);
    renderApp();
    await screen.findByRole("heading", { level: 1, name: "概览" });

    changeServerConnection();
    fireEvent.click(screen.getByRole("button", { name: /使用这台电脑/ }));
    const guidance = screen.getByText("建议安装 PowerShell 7").closest("article");
    expect(guidance).not.toBeNull();
    expect(guidance).toHaveTextContent("Windows PowerShell 5.1");
    expect(guidance).toHaveTextContent("winget install --id Microsoft.PowerShell --source winget");
    expect(screen.queryByRole("button", { name: "选择文件夹" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "检查并继续" })).toBeEnabled();

    fireEvent.click(within(guidance!).getByRole("button", { name: "打开 Microsoft 安装说明" }));
    await waitFor(() => expect(api.openPowerShellInstallGuide).toHaveBeenCalledTimes(1));
    expect(api.configureLocal).not.toHaveBeenCalled();
  });

  it("surfaces a failed explicit persistent local setup without inventing a default project", async () => {
    api.getState.mockResolvedValue(firstRunState);
    api.configureEnvironment.mockRejectedValue({ code: "runner_offline", message: "Runner did not become connected", next_action: "Retry setup." });
    renderApp();
    await screen.findByRole("heading", { name: "欢迎使用 WebCodex" });
    fireEvent.click(screen.getByRole("button", { name: "开始使用" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("runner_offline");
    expect(api.configureEnvironment).toHaveBeenCalledWith(expect.objectContaining({ projectPath: null, runner: true }));
    expect(api.activateLocalProject).not.toHaveBeenCalled();
  });

  it("shows an initial status failure and retries the first-run state read", async () => {
    const retryState = deferred<DesktopState>();
    api.getState
      .mockRejectedValueOnce({
        code: "desktop_state_unavailable",
        message: "Desktop status is temporarily unavailable",
        next_action: "Retry reading the Desktop status.",
      })
      .mockReturnValueOnce(retryState.promise)
      .mockResolvedValue(readyState);
    renderApp();

    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("desktop_state_unavailable");
    expect(screen.queryByText("正在加载 WebCodex…")).not.toBeInTheDocument();
    expect(api.configureLocal).not.toHaveBeenCalled();
    expect(api.resumeSavedRuntime).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "重试" }));
    expect(await screen.findByRole("status")).toHaveTextContent("正在加载 WebCodex…");
    expect(screen.queryByRole("button", { name: "重试" })).not.toBeInTheDocument();
    await waitFor(() => expect(api.getState).toHaveBeenCalledTimes(2));

    await act(async () => { retryState.resolve(firstRunState); });
    expect(await screen.findByRole("button", { name: "开始使用" })).toBeInTheDocument();
    expect(api.configureLocal).not.toHaveBeenCalled();
    expect(api.configureEnvironment).not.toHaveBeenCalled();
    expect(api.resumeSavedRuntime).not.toHaveBeenCalled();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("keeps repeated initial status failures visible without automatically retrying", async () => {
    api.getState.mockRejectedValue({
      code: "desktop_state_unavailable",
      message: "Desktop status is unavailable",
      next_action: "Retry reading the Desktop status.",
    });
    renderApp();

    expect(await screen.findByRole("alert")).toHaveTextContent("desktop_state_unavailable");
    expect(api.getState).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole("button", { name: "重试" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("desktop_state_unavailable");
    expect(screen.getByRole("button", { name: "重试" })).toBeEnabled();
    expect(api.getState).toHaveBeenCalledTimes(2);
    expect(api.configureLocal).not.toHaveBeenCalled();
    expect(api.resumeSavedRuntime).not.toHaveBeenCalled();
  });

  it("renders localized failures as an alert while keeping safe diagnostics available", async () => {
    const setupState: DesktopState = {
      ...readyState,
      readiness: {
        ...readyState.readiness,
        runtime_ready: false,
        ready_for_chatgpt: false,
        server: "stopped",
        runner: "stopped",
        project: "configured",
        exposure: "disabled",
        summary_kind: "service_needs_attention",
        next_action_kind: "start_or_reconnect_service",
      },
    };
    api.getState.mockResolvedValue(setupState);
    api.refresh.mockResolvedValue(setupState);
    api.resumeSavedRuntime.mockRejectedValue({
      code: "server_start_failed",
      message: "The Desktop-owned WebCodex Server exited during startup (exit code 1). failed to bind HTTP listener 127.0.0.1:54611 (os error 10013)",
      next_action: "Check diagnostics.",
      details: { phase: "server_start", exit_code: 1 },
    });

    renderApp();
    const submit = await screen.findByRole("button", { name: "启动 WebCodex" });
    fireEvent.click(submit);

    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("WebCodex Server 不可用");
    expect(alert).toHaveTextContent("server_start_failed");
    expect(alert).toHaveTextContent("127.0.0.1:54611 (os error 10013)");
    expect(alert).toHaveTextContent("exit code 1");
    // Diagnostic labels follow the interface language; the values stay raw.
    const diagnostics = alert.querySelector(".error-diagnostics")!;
    expect(diagnostics).toHaveTextContent("阶段server_start");
    expect(diagnostics).toHaveTextContent("退出码1");
  });

  it("clears a transient runner_offline alert after state observation sees the Runner ready", async () => {
    const stoppedState: DesktopState = {
      ...readyState,
      readiness: {
        ...readyState.readiness,
        runtime_ready: false,
        ready_for_chatgpt: false,
        server: "ready",
        runner: "stopped",
        project: "configured",
        summary_kind: "runner_disconnected",
        next_action_kind: "start_runner",
      },
    };
    const runnerError = {
      code: "runner_offline",
      message: "Runner did not become connected",
      next_action: "Retry setup.",
    };
    // Native startup errors survive in runtime_error even when a later
    // getState observes the Runner ready before RuntimeRefresh settles.
    api.getState.mockResolvedValueOnce({ ...stoppedState, runtime_error: runnerError })
      .mockResolvedValue({ ...readyState, runtime_error: runnerError });
    api.resumeSavedRuntime.mockRejectedValue(runnerError);

    renderApp();
    await screen.findByRole("alert");
    await waitFor(() => expect(api.getState).toHaveBeenCalledTimes(2), {timeout:3500});
    expect(api.resumeSavedRuntime).not.toHaveBeenCalled();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("shows one provider failure on Home and opens the matching extension tab", async () => {
    const failure = {
      code: "mcp_provider_executable_unavailable",
      message: "MCP provider cannot access its program",
      next_action: "Edit or disable the provider",
      details: { provider_kind: "mcp", provider_name: "Browser tools", provider_id: "browser" },
    };
    api.getState.mockResolvedValue({
      ...readyState,
      runtime_autostart: true,
      runtime_error: failure,
      readiness: { ...readyState.readiness, server: "stopped", runner: "stopped", runtime_ready: false },
    });
    api.resumeSavedRuntime.mockRejectedValue(failure);
    renderApp();
    await waitFor(() => expect(api.resumeSavedRuntime).toHaveBeenCalled());
    await waitFor(() => expect(screen.getAllByRole("alert")).toHaveLength(1));
    expect(screen.getByRole("alert")).toHaveTextContent("MCP · Browser tools");
    fireEvent.click(screen.getByRole("button", { name: "修改或禁用扩展" }));
    expect(await screen.findByRole("tab", { name: "MCP 工具服务" })).toHaveAttribute("aria-selected", "true");
  });

  it("does not expose project reactivation when a historical default project needs attention", async () => {
    const historicalProjectError: DesktopState = {
      ...readyState,
      readiness: {
        ...readyState.readiness,
        project: "error",
      },
    };
    api.getState.mockResolvedValue(historicalProjectError);
    renderApp();
    await screen.findByRole("heading", { level: 1, name: "概览" });
    expect(screen.queryByRole("button", { name: "重新激活项目" })).not.toBeInTheDocument();
    expect(api.activateLocalProject).not.toHaveBeenCalled();
  });

  it("uses the backend restart_quick_share presentation identity after a stopped share", async () => {
    const stoppedShare: DesktopState = {
      ...readyState,
      topology: {
        experience: "quick_share",
        server: { kind: "local" },
        runner: { kind: "local" },
        exposure: { kind: "cloudflare" },
        enrollment: { kind: "existing_profile", profile: "temporary_share" },
      },
      readiness: {
        server: "stopped",
        runner: "stopped",
        exposure: "error",
        project: "configured",
        runtime_ready: false,
        ready_for_chatgpt: false,
        summary: "Quick Share stopped",
        summary_kind: "quick_share_stopped",
        next_action: "Start Quick Share again.",
        next_action_kind: "restart_quick_share",
      },
      quick_share: {
        provider: "cloudflare",
        project: "C:\\fixture\\repo",
        mcp_url: null,
        clipboard_state: "unavailable",
        clipboard_contains: "bearer_credential",
        ready_for_chatgpt: false,
      },
    };
    api.getState.mockResolvedValue(stoppedShare);
    api.refresh.mockResolvedValue(stoppedShare);
    renderApp();

    expect(await screen.findByRole("button", { name: "重启 Quick Share" })).toBeEnabled();
    expect(api.resumeSavedRuntime).not.toHaveBeenCalled();
  });

  it("does not offer a duplicate start when the regular tunnel is running but handoff is degraded", async () => {
    const degradedTunnel: DesktopState = {
      ...readyState,
      topology: {
        ...readyState.topology!,
        exposure: { kind: "open_ai_tunnel" },
      },
      readiness: {
        ...readyState.readiness,
        exposure: "degraded",
        ready_for_chatgpt: false,
        summary: "ChatGPT connection is not verified",
        summary_kind: "connection_unverified",
        next_action: "Restore clipboard access, then restart the secure tunnel handoff.",
        next_action_kind: "restore_clipboard_handoff",
      },
      connections: connectionSnapshot(connectionFixture()),
    };
    api.getState.mockResolvedValue(degradedTunnel);
    api.refresh.mockResolvedValue(degradedTunnel);
    renderApp();
    await screen.findByRole("heading", { level: 1, name: "概览" });

    fireEvent.click(screen.getByRole("button", { name: "连接" }));
    expect(await within(screen.getByRole("main")).findByText("Desktop 中 1 个 Tunnel · 1 个本地就绪")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "启动" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "停止 ChatGPT" })).toBeInTheDocument();
  });

  it("keeps navigation and Activity usable while a pending setup is globally observable", async () => {
    vi.useFakeTimers();
    try {
      const initial = setupState();
      const running = localSetupOperationState("running", 1);
      const runningWithNewActivity = localSetupOperationState("running", 2);
      const setupResult = deferred<DesktopState>();
      api.getState
        .mockResolvedValueOnce(initial)
        .mockResolvedValueOnce(running)
        .mockResolvedValueOnce(runningWithNewActivity)
        .mockResolvedValue(runningWithNewActivity);
      api.refresh.mockResolvedValue(initial);
      api.resumeSavedRuntime.mockReturnValue(setupResult.promise);
      api.computerPermissions.mockResolvedValue({ supported: false, desktop_accessibility: false, desktop_screen_recording: false });
    api.activity.mockResolvedValue([]);

      const view = renderApp();
      await act(async () => {
        await Promise.resolve();
        await Promise.resolve();
        await Promise.resolve();
      });

      fireEvent.click(screen.getByRole("button", { name: "启动 WebCodex" }));
      expect(api.resumeSavedRuntime).toHaveBeenCalledTimes(1);

      await act(async () => {
        await vi.advanceTimersByTimeAsync(1_500);
      });

      const operationStatus = screen.getByRole("status", { name: "当前 Desktop 操作" });
      expect(operationStatus).toHaveTextContent("正在配置本机 WebCodex");
      expect(operationStatus).toHaveTextContent("停止当前操作不会自动重复执行尚未确认的步骤");

      const reads = api.activity.mock.calls.length;
      fireEvent.click(screen.getByRole("button", { name: "活动" }));
      expect(screen.getByRole("heading", { level: 1, name: "活动" })).toBeInTheDocument();
      expect(api.activity).toHaveBeenCalledTimes(reads + 1);

      await act(async () => {
        await vi.advanceTimersByTimeAsync(1_000);
      });
      expect(api.activity).toHaveBeenCalledTimes(reads + 2);

      setupResult.resolve(readyState);
      await act(async () => {
        await Promise.resolve();
        await Promise.resolve();
      });
      expect(screen.queryByRole("status", { name: "当前 Desktop 操作" })).not.toBeInTheDocument();
      view.unmount();
    } finally {
      vi.useRealTimers();
    }
  });

  it("cancels only the observed operation id and presents the cancelling phase", async () => {
    const running = localSetupOperationState("running", 1);
    const cancelling = localSetupOperationState("cancelling", 2);
    const response = deferred<DesktopState>();
    api.getState.mockResolvedValue(running);
    api.cancelOperation.mockReturnValue(response.promise);

    renderApp();
    const cancel = await screen.findByRole("button", { name: "停止当前操作" });
    fireEvent.click(cancel);

    await waitFor(() => {
      expect(api.cancelOperation).toHaveBeenCalledWith("desktop-operation-a");
    });
    response.resolve(cancelling);
    const disabledCancel = await screen.findByRole("button", { name: "正在停止当前操作…" });
    const cancellingStatus = screen.getByRole("status", { name: "当前 Desktop 操作" });
    expect(cancellingStatus).toHaveTextContent("正在停止当前操作…");
    expect(disabledCancel).toBeDisabled();
    fireEvent.click(disabledCancel);
    expect(api.cancelOperation).toHaveBeenCalledTimes(1);
  });

  it("shows recovery guidance while an overdue owner retains the operation", async () => {
    const running = localSetupOperationState();
    api.getState.mockResolvedValueOnce(readyState).mockResolvedValue({
      ...running, current_operation: { ...running.current_operation!, phase: "overdue", cancellable: false },
    });
    api.refresh.mockRejectedValueOnce({ code: "desktop_operation_unsettled", message: "Operation overdue", next_action: "Check Activity" });
    renderApp();
    fireEvent.click(await screen.findByRole("button", { name: "刷新" }));
    const status = await screen.findByRole("status", { name: "当前 Desktop 操作" });
    expect(status).toHaveTextContent("操作用时超出预期");
    expect(status).toHaveTextContent("核实操作结果");
    expect(screen.queryByRole("button", { name: "停止当前操作" })).not.toBeInTheDocument();
    expect(api.cancelOperation).not.toHaveBeenCalled();
  });

  it("shows an interrupted first-run owner without resuming setup or offering Stop", async () => {
    api.getState.mockResolvedValue({ ...firstRunState, runtime_error: {
      code: "desktop_core_unavailable", message: "Desktop state unavailable", next_action: "Check Activity",
    } });
    renderApp();
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("Desktop 内部操作状态不可用");
    expect(alert).toHaveTextContent("完全退出并重新打开");
    expect(screen.queryByRole("button", { name: "停止当前操作" })).not.toBeInTheDocument();
    expect(api.configureEnvironment).not.toHaveBeenCalled();
    expect(api.resumeSavedRuntime).not.toHaveBeenCalled();
  });

  it("does not let an older polling response resurrect a completed operation", async () => {
    vi.useFakeTimers();
    try {
      const running = localSetupOperationState("running", 1);
      const stalePoll = deferred<DesktopState>();
      const terminal = { ...readyState, current_operation: null, activity_sequence: 2 };
      api.getState
        .mockResolvedValueOnce(running)
        .mockReturnValueOnce(stalePoll.promise)
        .mockResolvedValue(terminal);
      api.cancelOperation.mockResolvedValue(terminal);

      const view = renderApp();
      await act(async () => {
        await Promise.resolve();
        await Promise.resolve();
      });
      expect(screen.getByRole("status", { name: "当前 Desktop 操作" })).toBeInTheDocument();

      await act(async () => {
        await vi.advanceTimersByTimeAsync(1_000);
      });
      expect(api.getState).toHaveBeenCalledTimes(2);

      fireEvent.click(screen.getByRole("button", { name: "停止当前操作" }));
      await act(async () => {
        await Promise.resolve();
        await Promise.resolve();
      });
      expect(screen.queryByRole("status", { name: "当前 Desktop 操作" })).not.toBeInTheDocument();

      stalePoll.resolve(running);
      await act(async () => {
        await Promise.resolve();
        await Promise.resolve();
      });
      expect(screen.queryByRole("status", { name: "当前 Desktop 操作" })).not.toBeInTheDocument();
      view.unmount();
    } finally {
      vi.useRealTimers();
    }
  });

  it("never promotes a locally ready Regular Tunnel to ChatGPT-connected state", async () => {
    vi.useFakeTimers();
    try {
      const locallyReadyTunnel: DesktopState = {
        ...readyState,
        topology: {
          ...readyState.topology!,
          exposure: { kind: "open_ai_tunnel" },
        },
        readiness: {
          ...readyState.readiness,
          exposure: "local_ready",
          ready_for_chatgpt: false,
          summary: "OpenAI Secure Tunnel is ready; waiting for ChatGPT to connect",
          summary_kind: "tunnel_ready_waiting_for_chat_gpt",
          next_action: "Connect the Tunnel in ChatGPT, then verify it with one real project read.",
          next_action_kind: "check_connection",
        },
        connections: connectionSnapshot(connectionFixture()),
      };
      const failedTunnel: DesktopState = {
        ...locallyReadyTunnel,
        readiness: {
          ...locallyReadyTunnel.readiness,
          exposure: "error",
          ready_for_chatgpt: false,
          summary: "ChatGPT connection is not verified",
          summary_kind: "connection_unverified",
          next_action: "Restart the secure tunnel.",
          next_action_kind: "restart_secure_tunnel",
        },
        connections: connectionSnapshot(connectionFixture({ lifecycle: "error", ready: false, pid: null, health: "degraded", last_error: "process_exited" })),
      };

      api.getState
        .mockResolvedValueOnce(locallyReadyTunnel)
        .mockResolvedValueOnce(failedTunnel);
      api.refresh.mockResolvedValue(locallyReadyTunnel);
      api.observeChatgptActivity.mockResolvedValue(locallyReadyTunnel);
      const view = renderApp();
      await act(async () => {
        await Promise.resolve();
        await Promise.resolve();
        await Promise.resolve();
      });

      expect(screen.getByRole("button", {name:/ChatGPT.*连接已就绪/})).toBeVisible();
      expect(screen.getByText(/尚未检查 ChatGPT 活动/)).toBeInTheDocument();
      expect(screen.queryByText(/等待 ChatGPT|ChatGPT 未连接|外部连接已验证/)).not.toBeInTheDocument();
      expect(api.getState).toHaveBeenCalledTimes(1);

      await act(async () => {
        await vi.advanceTimersByTimeAsync(1_500);
      });

      expect(api.getState).toHaveBeenCalledTimes(2);
      expect(api.refresh).toHaveBeenCalledTimes(0);
      expect(screen.queryByRole("button", {name:/ChatGPT.*连接已就绪/})).toBeNull();
      expect(screen.queryByText(/ChatGPT 连接尚未验证|ChatGPT 未连接|等待 ChatGPT/)).not.toBeInTheDocument();

      view.unmount();
      const callsAfterUnmount = api.getState.mock.calls.length;
      await act(async () => {
        await vi.advanceTimersByTimeAsync(3_000);
      });
      expect(api.getState).toHaveBeenCalledTimes(callsAfterUnmount);
    } finally {
      vi.useRealTimers();
    }
  });

  it("keeps regular tunnel controls off a remote Server connection page", async () => {
    const remote: DesktopState = {
      ...readyState,
      topology: {
        experience: "full",
        server: { kind: "remote", url: "https://server.example.test" },
        runner: { kind: "local" },
        exposure: { kind: "existing_https", url: "https://server.example.test" },
        enrollment: { kind: "managed_pairing" },
      },
      readiness: {
        ...readyState.readiness,
        exposure: "unknown",
        ready_for_chatgpt: false,
        summary_kind: "connection_unverified",
        next_action_kind: "check_connection",
      },
    };
    api.getState.mockResolvedValue(remote);
    api.refresh.mockResolvedValue(remote);
    renderApp();
    await screen.findByRole("heading", { level: 1, name: "概览" });

    fireEvent.click(screen.getByRole("button", { name: "连接" }));
    expect(await screen.findByRole("heading", { level: 1, name: "连接" })).toBeInTheDocument();
    expect(screen.getByText("https://server.example.test")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "启动 ChatGPT" })).toBeDisabled();
    expect(screen.queryByRole("button", { name: "启动" })).not.toBeInTheDocument();
  });

  it("automatically resumes a saved full runtime on Desktop launch", async () => {
    const stopped = { ...setupState(), runtime_autostart: true };
    api.getState.mockResolvedValue(stopped);
    api.resumeSavedRuntime.mockResolvedValue(readyState);

    renderApp();

    await waitFor(() => expect(api.resumeSavedRuntime).toHaveBeenCalledTimes(1));
    expect(await screen.findByRole("heading", { level: 1, name: "概览" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "开始配置" })).not.toBeInTheDocument();
  });

  it("observes persistent services on launch without restarting stopped components", async () => {
    const stopped = { ...setupState(), runtime_autostart: true, persistent_environment: "env-stopped" };
    api.getState.mockResolvedValue(stopped);
    api.refresh.mockResolvedValue(stopped);
    renderApp();
    await waitFor(() => expect(api.refresh).toHaveBeenCalledTimes(1));
    expect(api.resumeSavedRuntime).not.toHaveBeenCalled();
    expect(api.startRegularTunnel).not.toHaveBeenCalled();
    expect(api.resumeSavedConnections).not.toHaveBeenCalled();
  });

  it("leaves all profile autostart to backend reconciliation when resuming", async () => {
    const stopped: DesktopState = { ...setupState(), runtime_autostart: true, preferred_connection: "open_ai_tunnel" };
    const resumed: DesktopState = { ...readyState, runtime_autostart: true, preferred_connection: "open_ai_tunnel", connections: connectionSnapshot(connectionFixture(), connectionFixture({ id: "work", name: "Work", pid: 200 })) };
    api.getState.mockResolvedValue(stopped); api.resumeSavedRuntime.mockResolvedValue(resumed);
    renderApp();
    await waitFor(() => expect(api.resumeSavedRuntime).toHaveBeenCalledTimes(1));
    await screen.findByRole("heading", { name: "概览", level: 1 });
    expect(api.startRegularTunnel).not.toHaveBeenCalled();
    expect(api.tunnelProfileAction).not.toHaveBeenCalled();
  });

  it("reconciles saved connections when Runtime is already ready and Runtime autostart is off", async () => {
    const initial = { ...readyState, runtime_autostart: false, connections: connectionSnapshot(connectionFixture({ lifecycle: "stopped", ready: false, pid: null, process_started: false })) };
    api.getState.mockResolvedValue(initial);
    api.resumeSavedConnections.mockResolvedValue(readyState);
    renderApp();
    await waitFor(() => expect(api.resumeSavedConnections).toHaveBeenCalledTimes(1));
    expect(api.resumeSavedRuntime).not.toHaveBeenCalled();
    expect(api.tunnelProfileAction).not.toHaveBeenCalled();
  });

  it.each([{ enabled: false, autostart: true }, { enabled: true, autostart: false }])("preserves manual connection preferences on launch: %j", async preferences => {
    api.getState.mockResolvedValue({ ...readyState, runtime_autostart: false, connections: connectionSnapshot(connectionFixture({ ...preferences, process_started: false, lifecycle: "stopped", ready: false, pid: null })) });
    renderApp();
    await screen.findByRole("heading", { name: "概览", level: 1 });
    expect(api.resumeSavedConnections).not.toHaveBeenCalled();
    expect(api.tunnelProfileAction).not.toHaveBeenCalled();
  });

});
