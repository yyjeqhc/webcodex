import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { MantineProvider } from "@mantine/core";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { WorkspaceProvider } from "./workspace/WorkspaceContext";
import { LocaleProvider } from "../i18n/locale";
import type { DesktopState, RunnerSettings } from "../models/topology";
import { ExtensionsPanel } from "./extensions/ExtensionsPanel";
import { ComputerPermissions } from "./settings/ComputerPermissions";
import { RunnerFileAccess } from "./settings/RunnerFileAccess";
import { TunnelConfigDiagnostics } from "./connection/TunnelConfigDiagnostics";

const native = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: native.invoke, isTauri: () => false }));

const api = vi.hoisted(() => ({ managedInstructionsRead: vi.fn(), managedInstructionsSave: vi.fn(), managedInstructionsEnable: vi.fn(), runnerCapabilityAuthorization: vi.fn(), authorizeRunnerCapabilities: vi.fn(), sshResources: vi.fn(), runnerSettings: vi.fn(), updateRunnerSettings: vi.fn(), updateRunnerAllowedRoots: vi.fn(), restartOwnedRunner: vi.fn(), addRunnerPlugin: vi.fn(), computerPermissions: vi.fn(), requestComputerPermission: vi.fn(), updateTunnelConfig: vi.fn(), getState: vi.fn() }));
const dialog = vi.hoisted(() => ({ open: vi.fn() }));
vi.mock("@tauri-apps/plugin-dialog", () => dialog);
vi.mock("../lib/desktop-api", () => ({ desktopApi: api }));
const state: DesktopState = {
  project: { path: "/fixture/alpha", allowed_root: "/fixture/alpha", is_git_repository: false, runtime_project_id: "agent:fixture-runner:alpha" },
  readiness: { runtime_ready: true, ready_for_chatgpt: false, server: "ready", runner: "ready", exposure: "local_ready", project: "ready", summary: "Ready", summary_kind: "runtime_ready_local_only", next_action: "", next_action_kind: "choose_connection" },
  activity_sequence: 0, openai_tunnel_configured: true, regular_tunnel_available: true, runtime_autostart: false, preferred_connection: "no_chat_gpt",
  tunnel_proxy: { mode: "auto", custom_url: null, effective_source: "direct", effective_proxy_present: false, system_proxy_detected: false },
  current_operation: null,
  openai_tunnel_config: { source: "file", saved_tunnel_id: "tunnel_fixture", effective_tunnel_id: "tunnel_fixture", tunnel_id_present: true, api_key_present: true },
};
const target = { config_path: "/fixture/runner.toml", client_id: "fixture-runner", server_url: "http://127.0.0.1:1" };
let settings: RunnerSettings;
const onState = vi.fn();
const wrap = (element: React.ReactNode) => <MantineProvider><LocaleProvider><WorkspaceProvider state={state}>{element}</WorkspaceProvider></LocaleProvider></MantineProvider>;
function FileAccessHarness() {
  const [current, setCurrent] = useState(settings);
  return <RunnerFileAccess state={state} settings={current} disabled={false} onState={onState} onSettings={next => { settings = next; setCurrent(next); }} />;
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>(yes => { resolve = yes; });
  return { promise, resolve };
}

beforeEach(() => {
  vi.clearAllMocks(); localStorage.clear(); localStorage.setItem("webcodex.desktop.locale", "en-US");
  native.invoke.mockImplementation(async (_name, args) => {
    if (args.request.kind === "overview") return { client_id: "fixture-runner", projects: [], recent_sessions: { sessions: [] } };
    if (args.request.kind === "projects") return { projects: [], total: 0, truncated: false };
    if (args.request.kind === "windows") return { windows: [] };
    return { instructions: { files: [], scan_complete: true }, skills: { available: true, catalog: { skills: [] } }, plugins: { available: true, catalog: { plugins: [] } }, can_reload_plugins: true };
  });
  settings = { target, paths: { instruction_files: ["/fixture/global.md"], skill_roots: ["/fixture/skills"] }, file_access: { configured_roots: [], default_roots: ["/Users/fixture"], effective_roots: ["/Users/fixture"], using_default_roots: true, allow_cwd_anywhere: false }, plugin_ids: ["existing"], can_restart: true };
  api.runnerSettings.mockImplementation(async () => structuredClone(settings));
  api.managedInstructionsRead.mockResolvedValue({ path:"/fixture/desktop/instructions/AGENTS.md", exists:false, content:"", revision:"missing" });
  api.runnerCapabilityAuthorization.mockResolvedValue({ target, can_authorize: true, coding_agents: true, ssh_resources: true });
  api.authorizeRunnerCapabilities.mockResolvedValue({ target, can_authorize: true, coding_agents: true, ssh_resources: true });
  api.sshResources.mockResolvedValue({ runner: target.client_id, available: true, observation_id: "observed", resources: [], error_kind: null });
  api.updateRunnerSettings.mockImplementation(async (_target, _expected, paths) => { settings.paths = paths; return state; });
  api.updateRunnerAllowedRoots.mockImplementation(async (_target, expected, roots) => { expect(expected).toEqual(settings.file_access.configured_roots); settings = { ...settings, file_access: { configured_roots: roots, default_roots: ["/Users/fixture"], effective_roots: roots.length ? roots : ["/Users/fixture"], using_default_roots: roots.length === 0, allow_cwd_anywhere: false } }; return state; });
  api.addRunnerPlugin.mockImplementation(async (_target, provider) => { settings.plugin_ids.push(provider.id); return state; });
  api.restartOwnedRunner.mockResolvedValue(state); api.getState.mockResolvedValue(state); api.updateTunnelConfig.mockResolvedValue(state);
  api.computerPermissions.mockResolvedValue({ supported: true, foreground: false, execution_process: "WebCodex Runner", execution_path: "/Applications/WebCodex.app/Contents/Resources/webcodex-runner", runner_accessibility: "unknown", runner_screen_recording: "unknown", desktop_accessibility: false, desktop_screen_recording: false });
  Object.defineProperty(HTMLDialogElement.prototype, "showModal", { configurable: true, value() { this.setAttribute("open", ""); } });
  Object.defineProperty(HTMLDialogElement.prototype, "close", { configurable: true, value() { this.removeAttribute("open"); } });
});

describe("workspace configuration boundaries", () => {
  it("edits running Tunnel credentials and clears the write-only key", async () => {
    render(wrap(<TunnelConfigDiagnostics state={state} onState={onState} />));
    const id = screen.getByLabelText("Tunnel ID"), key = screen.getByLabelText("API key");
    expect(id).not.toBeDisabled(); expect(key).not.toBeDisabled();
    fireEvent.change(id, { target: { value: "tunnel_replacement" } });
    fireEvent.change(key, { target: { value: "fixture-only-key" } });
    fireEvent.click(screen.getByRole("button", { name: "Save and apply" }));
    await waitFor(() => expect(api.updateTunnelConfig).toHaveBeenCalledWith({ action: "save", tunnelId: "tunnel_replacement", apiKey: "fixture-only-key" }));
    expect(key).toHaveValue(""); expect(document.body.textContent).not.toContain("fixture-only-key");
  });

  it("reconciles a saved-but-not-applied error without replaying the save", async () => {
    api.updateTunnelConfig.mockRejectedValue({ code: "tunnel_config_apply_failed", message: "Saved", next_action: "Retry" });
    api.getState.mockResolvedValue({ ...state, openai_tunnel_config: { ...state.openai_tunnel_config, saved_tunnel_id: "tunnel_saved", effective_tunnel_id: "tunnel_saved" } });
    render(wrap(<TunnelConfigDiagnostics state={state} onState={onState} />));
    fireEvent.click(screen.getByRole("button", { name: "Save and apply" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Configuration saved, but the Tunnel needs recovery");
    await waitFor(() => expect(api.getState).toHaveBeenCalledTimes(1));
    expect(api.updateTunnelConfig).toHaveBeenCalledTimes(1);
  });

  it("shows default effective file access, then adds and removes an allowed folder online", async () => {
    dialog.open.mockResolvedValue("/Volumes/Work");
    render(wrap(<FileAccessHarness />));
    expect(screen.getByText("No custom folders configured.")).toBeInTheDocument();
    expect(screen.getByText("/Users/fixture")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Authorize folder" }));
    await waitFor(() => expect(api.updateRunnerAllowedRoots).toHaveBeenCalledWith(target, [], ["/Users/fixture", "/Volumes/Work"]));
    await waitFor(() => expect(screen.getAllByText("/Volumes/Work").length).toBeGreaterThanOrEqual(1));
    expect(screen.getByText("Effective access")).toBeVisible();
    fireEvent.click(screen.getByText("Runner allowed folders"));
    fireEvent.click(screen.getByRole("button", { name: "Remove access: /Volumes/Work" }));
    await waitFor(() => expect(api.updateRunnerAllowedRoots).toHaveBeenLastCalledWith(target, ["/Users/fixture", "/Volumes/Work"], ["/Users/fixture"]));
    expect(screen.queryByRole("button", { name: "Remove access: /Users/fixture" })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Restore default access" }));
    await waitFor(() => expect(api.updateRunnerAllowedRoots).toHaveBeenLastCalledWith(target, ["/Users/fixture"], []));
  });

  it("separates retained default access from extra folders and hides Windows device prefixes", () => {
    settings.file_access = {
      configured_roots: ["C:\\Users\\fixture", "\\\\?\\E:\\"],
      default_roots: ["C:\\Users\\fixture"],
      effective_roots: ["C:\\Users\\fixture", "\\\\?\\E:\\"],
      using_default_roots: false,
      allow_cwd_anywhere: false,
    };
    render(wrap(<FileAccessHarness />));
    fireEvent.click(screen.getByText("Runner allowed folders"));
    expect(screen.getByText("Current default access")).toBeVisible();
    expect(screen.getByText("Additional authorized folders")).toBeInTheDocument();
    expect(screen.getAllByText("E:\\")).toHaveLength(2);
    expect(screen.queryByText("\\\\?\\E:\\")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Remove access: E:\\" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Remove access: C:\\Users\\fixture" })).not.toBeInTheDocument();
  });

  it("keeps Runner file-access failures visible and refreshes the canonical settings view", async () => {
    settings.file_access = { configured_roots: ["/fixture/work"], default_roots: ["/Users/fixture"], effective_roots: ["/fixture/work"], using_default_roots: false, allow_cwd_anywhere: false };
    api.updateRunnerAllowedRoots.mockRejectedValueOnce({ code: "runner_config_reload_failed", message: "Runner rejected the file access reload", next_action: "The previous on-disk file access configuration was restored." });
    render(wrap(<FileAccessHarness />));
    fireEvent.click(screen.getByRole("button", { name: "Restore default access" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Runner rejected the file access reload");
    expect(screen.getByRole("alert")).toHaveTextContent("previous on-disk file access configuration was restored");
    await waitFor(() => expect(api.runnerSettings).toHaveBeenCalled());
  });


  it("cancels a folder choice when file-access settings unmount", async () => {
    const pick = deferred<string | null>();
    dialog.open.mockReturnValueOnce(pick.promise);
    const onSettings = vi.fn();
    const view = render(wrap(<RunnerFileAccess state={state} settings={settings} disabled={false} onState={onState} onSettings={onSettings} />));
    fireEvent.click(screen.getByRole("button", { name: "Authorize folder" }));
    view.unmount();
    await act(async () => { pick.resolve("/Volumes/Late"); });
    expect(api.updateRunnerAllowedRoots).not.toHaveBeenCalled();
    expect(api.runnerSettings).not.toHaveBeenCalled();
    expect(onState).not.toHaveBeenCalled();
    expect(onSettings).not.toHaveBeenCalled();
  });

  it("owns one folder picker until its choice completes", async () => {
    const pick = deferred<string | null>();
    dialog.open.mockReturnValueOnce(pick.promise);
    render(wrap(<FileAccessHarness />));
    const add = screen.getByRole("button", { name: "Authorize folder" });
    fireEvent.click(add); fireEvent.click(add);
    expect(dialog.open).toHaveBeenCalledTimes(1);
    expect(add).toBeDisabled();
    await act(async () => { pick.resolve(null); });
    expect(add).toBeEnabled();
    expect(api.updateRunnerAllowedRoots).not.toHaveBeenCalled();
  });

  it.each(["target", "roots", "operation"] as const)("discards a folder choice after an intervening %s change, even when it changes back", async kind => {
    const pick = deferred<string | null>();
    dialog.open.mockReturnValueOnce(pick.promise);
    const original = structuredClone(settings);
    const onSettings = vi.fn();
    const panel = (snapshot: RunnerSettings, disabled = false) => wrap(<RunnerFileAccess state={state} settings={snapshot} disabled={disabled} onState={onState} onSettings={onSettings} />);
    const view = render(panel(original));
    fireEvent.click(screen.getByRole("button", { name: "Authorize folder" }));
    const changed = structuredClone(original);
    if (kind === "target") changed.target.client_id = "another-runner";
    if (kind === "roots") changed.file_access.configured_roots = ["/Volumes/Elsewhere"];
    view.rerender(panel(changed, kind === "operation"));
    view.rerender(panel(original));
    await act(async () => { pick.resolve("/Volumes/Late"); });
    expect(api.updateRunnerAllowedRoots).not.toHaveBeenCalled();
    expect(onSettings).not.toHaveBeenCalled();
  });

  it("ignores a file-access mutation that completes after leaving the settings page", async () => {
    const save = deferred<DesktopState>();
    api.updateRunnerAllowedRoots.mockReturnValueOnce(save.promise);
    settings.file_access = { ...settings.file_access, configured_roots: ["/fixture/work"], effective_roots: ["/fixture/work"], using_default_roots: false };
    const onSettings = vi.fn();
    const view = render(wrap(<RunnerFileAccess state={state} settings={settings} disabled={false} onState={onState} onSettings={onSettings} />));
    fireEvent.click(screen.getByRole("button", { name: "Restore default access" }));
    expect(api.updateRunnerAllowedRoots).toHaveBeenCalledTimes(1);
    view.unmount();
    await act(async () => { save.resolve(state); });
    expect(onState).not.toHaveBeenCalled();
    expect(api.runnerSettings).not.toHaveBeenCalled();
    expect(onSettings).not.toHaveBeenCalled();
  });

  it("does not replace new roots with a late canonical readback", async () => {
    const readback = deferred<RunnerSettings>();
    api.runnerSettings.mockReturnValueOnce(readback.promise);
    api.updateRunnerAllowedRoots.mockResolvedValueOnce(state);
    settings.file_access = { ...settings.file_access, configured_roots: ["/fixture/work"], effective_roots: ["/fixture/work"], using_default_roots: false };
    const original = structuredClone(settings), onSettings = vi.fn();
    const panel = (snapshot: RunnerSettings) => wrap(<RunnerFileAccess state={state} settings={snapshot} disabled={false} onState={onState} onSettings={onSettings} />);
    const view = render(panel(original));
    fireEvent.click(screen.getByRole("button", { name: "Restore default access" }));
    await waitFor(() => expect(api.runnerSettings).toHaveBeenCalledTimes(1));
    const newer = { ...original, file_access: { ...original.file_access, configured_roots: ["/Volumes/Newer"], effective_roots: ["/Volumes/Newer"] } };
    view.rerender(panel(newer));
    await act(async () => { readback.resolve(original); });
    expect(onState).toHaveBeenCalledTimes(1);
    expect(onSettings).not.toHaveBeenCalled();
    expect(screen.getAllByText("/Volumes/Newer").length).toBeGreaterThan(0);
  });

  it("retries only the file-access readback when a background refresh temporarily owns the core", async () => {
    settings.file_access = { ...settings.file_access, configured_roots: ["/fixture/work"], effective_roots: ["/fixture/work"], using_default_roots: false };
    api.runnerSettings.mockRejectedValueOnce({ code: "desktop_operation_busy", message: "Refreshing", next_action: "Refresh" });
    render(wrap(<FileAccessHarness />));
    fireEvent.click(screen.getByRole("button", { name: "Restore default access" }));
    await screen.findByText("No custom folders configured.");
    expect(api.updateRunnerAllowedRoots).toHaveBeenCalledTimes(1);
    expect(api.runnerSettings).toHaveBeenCalledTimes(2);
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("applies exact-target instruction and Skill paths without Runner restart", async () => {
    render(wrap(<ExtensionsPanel state={state} onState={onState} />));
    fireEvent.click(screen.getByRole("tab", { name: "Instructions" }));
    const input = await screen.findByLabelText("Global instruction files");
    fireEvent.change(input, { target: { value: "/fixture/new.md" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(api.updateRunnerSettings).toHaveBeenCalledWith(target, { instruction_files: ["/fixture/global.md"], skill_roots: ["/fixture/skills"] }, { instruction_files: ["/fixture/new.md"], skill_roots: ["/fixture/skills"] }));
    await screen.findByText("Instruction and Skill paths applied without restarting Runner.");
    expect(screen.queryByRole("button", { name: "Restart Runner" })).not.toBeInTheDocument();
    expect(api.restartOwnedRunner).not.toHaveBeenCalled();
  });

  it("stages picked Skill folders before an explicit exact-target save", async () => {
    const observed = structuredClone(settings.paths);
    dialog.open.mockResolvedValueOnce("/fixture/picked-skills");
    render(wrap(<ExtensionsPanel state={state} onState={onState} />));
    fireEvent.click(screen.getByRole("tab", { name: "Skills" }));
    await screen.findByLabelText("Configured Skill folders");
    fireEvent.click(screen.getByRole("button", { name: "Add Skill folder" }));
    await waitFor(() => expect(screen.getByLabelText("Configured Skill folders 2")).toHaveValue("/fixture/picked-skills"));
    expect(dialog.open).toHaveBeenCalledWith(expect.objectContaining({ directory: true, multiple: false }));
    expect(api.updateRunnerSettings).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(api.updateRunnerSettings).toHaveBeenCalledExactlyOnceWith(target, observed, { ...observed, skill_roots: [...observed.skill_roots, "/fixture/picked-skills"] }));
    expect(api.restartOwnedRunner).not.toHaveBeenCalled();
  });

  it("keeps path drafts visible through a failed settings refresh and permits recovery", async () => {
    render(wrap(<ExtensionsPanel state={state} onState={onState} />));
    fireEvent.click(screen.getByRole("tab", { name: "Skills" }));
    const input = await screen.findByLabelText("Configured Skill folders");
    fireEvent.change(input, { target: { value: "/fixture/unsaved-skills" } });
    api.runnerSettings.mockRejectedValueOnce(new Error("fixture settings unavailable"));
    fireEvent.click(screen.getByRole("button", { name: "Refresh" }));
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("Runner settings could not be read");
    expect(input).toHaveValue("/fixture/unsaved-skills");
    expect(screen.getByRole("button", { name: "Save" })).toBeDisabled();
    fireEvent.click(within(alert).getByRole("button", { name: "Refresh" }));
    await waitFor(() => expect(screen.queryByRole("alert")).not.toBeInTheDocument());
    expect(input).toHaveValue("/fixture/unsaved-skills");
    expect(api.updateRunnerSettings).not.toHaveBeenCalled();
  });

  it("validates native Plugin arguments and writes only a new explicit registration", async () => {
    render(wrap(<ExtensionsPanel state={state} onState={onState} />));
    fireEvent.click(screen.getByRole("tab", { name: "Native Plugins" }));
    fireEvent.click(await screen.findByRole("button", { name: "Add a native Tool Plugin" }));
    fireEvent.change(screen.getByLabelText("Plugin ID"), { target: { value: "new-plugin" } });
    fireEvent.change(screen.getByLabelText("Display name"), { target: { value: "New plugin" } });
    fireEvent.change(screen.getByLabelText("Executable"), { target: { value: "node" } });
    const args = screen.getByLabelText("Arguments (JSON array)");
    fireEvent.change(args, { target: { value: "[42]" } });
    fireEvent.click(screen.getByRole("button", { name: "Save registration" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("only strings");
    expect(api.addRunnerPlugin).not.toHaveBeenCalled();
    fireEvent.change(args, { target: { value: '["/fixture/plugin.js"]' } });
    fireEvent.click(screen.getByRole("button", { name: "Save registration" }));
    await waitFor(() => expect(api.addRunnerPlugin).toHaveBeenCalledWith(target, { id: "new-plugin", name: "New plugin", command: "node", args: ["/fixture/plugin.js"], cwd: null }));
    expect(args).toHaveValue("[]");
  });

  it("keeps registration failure feedback inside the Plugin editor and clears write-only arguments", async () => {
    api.addRunnerPlugin.mockRejectedValueOnce({ code: "runner_settings_changed", message: "Settings changed", next_action: "Refresh" });
    render(wrap(<ExtensionsPanel state={state} onState={onState} />));
    fireEvent.click(screen.getByRole("tab", { name: "Native Plugins" }));
    fireEvent.click(await screen.findByRole("button", { name: "Add a native Tool Plugin" }));
    const editor = await screen.findByRole("dialog", { name: "Add a native Tool Plugin" });
    fireEvent.change(within(editor).getByLabelText("Plugin ID"), { target: { value: "new-plugin" } });
    fireEvent.change(within(editor).getByLabelText("Display name"), { target: { value: "New plugin" } });
    fireEvent.change(within(editor).getByLabelText("Executable"), { target: { value: "node" } });
    fireEvent.change(within(editor).getByLabelText("Arguments (JSON array)"), { target: { value: '["fixture-argument"]' } });
    fireEvent.click(within(editor).getByRole("button", { name: "Save registration" }));
    expect(await within(editor).findByRole("alert")).toHaveTextContent("Refresh");
    expect(within(editor).getByLabelText("Arguments (JSON array)")).toHaveValue("[]");
    expect(api.addRunnerPlugin).toHaveBeenCalledTimes(1);
    expect(api.restartOwnedRunner).not.toHaveBeenCalled();
  });

  it("identifies WebCodex Runner as the Computer Use execution owner and keeps Runner TCC status tri-state", async () => {
    render(wrap(<ComputerPermissions />));
    expect(await screen.findByText("WebCodex Runner")).toBeInTheDocument();
    expect(screen.getByText("/Applications/WebCodex.app/Contents/Resources/webcodex-runner")).toBeInTheDocument();
    const runner = document.querySelector('[data-webcodex-permission-owner="runner"]') as HTMLElement;
    expect(runner).toHaveTextContent("Unknown · Check in System Settings");
    api.computerPermissions.mockResolvedValueOnce({ supported: true, foreground: false, execution_process: "WebCodex Runner", execution_path: "/Applications/WebCodex.app/Contents/Resources/webcodex-runner", runner_accessibility: "granted", runner_screen_recording: "denied", desktop_accessibility: false, desktop_screen_recording: false });
    fireEvent.click(screen.getByRole("button", { name: "Recheck permissions" }));
    await waitFor(() => expect(runner).toHaveTextContent("✓ Granted"));
    expect(runner).toHaveTextContent("Not granted");
    expect(screen.getByRole("button", { name: "Show Runner in Finder" })).toBeEnabled();
  });

  it("does not render macOS Computer Use controls when native permission probing is unsupported", async () => {
    api.computerPermissions.mockResolvedValue({ supported: false, foreground: false, execution_process: null, execution_path: null, runner_accessibility: "unknown", runner_screen_recording: "unknown", desktop_accessibility: false, desktop_screen_recording: false });
    render(wrap(<ComputerPermissions />));
    await waitFor(() => expect(api.computerPermissions).toHaveBeenCalled());
    await waitFor(() => expect(screen.queryByText("WebCodex Runner")).not.toBeInTheDocument());
    expect(screen.queryByRole("button", { name: "Show Runner in Finder" })).not.toBeInTheDocument();
    expect(await screen.findByText("Desktop cannot check system permissions on this platform. This does not establish whether desktop tools are available.")).toBeInTheDocument();
    expect(screen.getByText(/confirm that this device is signed in to a desktop/)).toBeInTheDocument();
    expect(screen.queryByRole("button")).not.toBeInTheDocument();
    expect(api.requestComputerPermission).not.toHaveBeenCalled();
  });

  it("opens the permission explanation only after foreground observation, never auto-grants", async () => {
    render(wrap(<ComputerPermissions welcome />));
    await waitFor(() => expect(api.computerPermissions).toHaveBeenCalled());
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    api.computerPermissions.mockResolvedValue({ supported: true, foreground: true, execution_process: "WebCodex Runner", execution_path: "/Applications/WebCodex.app/Contents/Resources/webcodex-runner", runner_accessibility: "unknown", runner_screen_recording: "unknown", desktop_accessibility: false, desktop_screen_recording: false });
    fireEvent.focus(window);
    expect(await screen.findByRole("dialog")).toHaveAccessibleName("Computer Use");
    expect(api.requestComputerPermission).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Set up later in Settings" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(localStorage.getItem("desktop-permissions-explained")).toBe("1");
  });

  it("keeps permission probe failures visible and allows an explicit retry", async () => {
    api.computerPermissions.mockRejectedValueOnce(new Error("fixture unavailable"));
    render(wrap(<ComputerPermissions />));
    expect(await screen.findByRole("alert")).toHaveTextContent("Permission request unavailable");
    fireEvent.click(screen.getByText("Computer Use permission troubleshooting", { selector: "summary" }));
    fireEvent.click(screen.getByRole("button", { name: "Recheck permissions" }));
    await waitFor(() => expect(screen.queryByRole("alert")).not.toBeInTheDocument());
    expect(screen.getAllByText("Not granted")).toHaveLength(2);
    expect(screen.getByRole("button", { name: "Grant permission · Desktop · Screen Recording" })).toBeEnabled();
    expect(api.requestComputerPermission).not.toHaveBeenCalled();
  });
});


it("preserves capability-first tabs and Coding-only authorization after the shared UI merge", async () => {
  api.runnerCapabilityAuthorization.mockResolvedValue({ target, can_authorize: true, coding_agents: false, ssh_resources: false });
  render(wrap(<ExtensionsPanel state={state} onState={onState} />));
  expect(screen.getAllByRole("tab").map(tab => tab.textContent)).toEqual(["Coding agents", "SSH resources", "MCP servers", "Native Plugins", "Skills", "Instructions"]);
  expect(screen.getByRole("tab", { name: "Coding agents" })).toHaveAttribute("aria-selected", "true");
  expect(screen.queryByRole("button", { name: /^Projects:/ })).not.toBeInTheDocument();
  fireEvent.click(await screen.findByRole("button", { name: "Authorize Runner capabilities" }));
  expect(api.authorizeRunnerCapabilities).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Confirm Runner authorization" }));
  await waitFor(() => expect(api.authorizeRunnerCapabilities).toHaveBeenCalledExactlyOnceWith(target));
  expect(api.sshResources).not.toHaveBeenCalled();
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  fireEvent.click(screen.getByRole("tab", { name: "SSH resources" }));
  await waitFor(() => expect(api.sshResources).toHaveBeenCalled());
  expect(screen.queryByRole("button", { name: /^Projects:/ })).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole("tab", { name: "Instructions" }));
  await screen.findByRole("button", { name: /^Projects:/ });
});

it("retains path and managed-instruction drafts while registered panels change", async () => {
  render(wrap(<ExtensionsPanel state={state} onState={onState} />));
  expect(api.managedInstructionsRead).not.toHaveBeenCalled();
  expect(api.sshResources).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("tab", { name: "Skills" }));
  const skills = await screen.findByLabelText("Configured Skill folders");
  fireEvent.change(skills, { target: { value: "/fixture/unsaved-skills" } });
  fireEvent.click(screen.getByRole("tab", { name: "Instructions" }));
  const instructions = await screen.findByLabelText("Global instruction files");
  fireEvent.change(instructions, { target: { value: "/fixture/unsaved-rules.md" } });
  await waitFor(() => expect(document.getElementById("managed-global-instructions")).not.toBeNull());
  const managed = document.getElementById("managed-global-instructions")!;
  fireEvent.change(managed, { target: { value: "Unsaved managed instructions" } });
  const reads = api.runnerSettings.mock.calls.length;
  fireEvent.click(screen.getByRole("tab", { name: "Native Plugins" }));
  fireEvent.click(screen.getByRole("tab", { name: "Skills" }));
  expect(screen.getByLabelText("Configured Skill folders")).toBe(skills);
  expect(skills).toHaveValue("/fixture/unsaved-skills");
  fireEvent.click(screen.getByRole("tab", { name: "Instructions" }));
  expect(screen.getByLabelText("Global instruction files")).toHaveValue("/fixture/unsaved-rules.md");
  expect(document.getElementById("managed-global-instructions")).toBe(managed);
  expect(managed).toHaveValue("Unsaved managed instructions");
  expect(api.managedInstructionsRead).toHaveBeenCalledTimes(1);
  expect(api.runnerSettings).toHaveBeenCalledTimes(reads);
  expect(api.updateRunnerSettings).not.toHaveBeenCalled();
  expect(api.addRunnerPlugin).not.toHaveBeenCalled();
  expect(api.restartOwnedRunner).not.toHaveBeenCalled();
});

it("uses the same registered order for keyboard focus, panel identity and deep links", async () => {
  render(wrap(<ExtensionsPanel state={state} onState={onState} initialTab="mcpProviders" />));
  const mcp = screen.getByRole("tab", { name: "MCP servers" });
  expect(mcp).toHaveAttribute("aria-selected", "true");
  fireEvent.keyDown(mcp, { key: "End" });
  const instructions = screen.getByRole("tab", { name: "Instructions" });
  expect(instructions).toHaveFocus();
  expect(instructions).toHaveAttribute("aria-selected", "true");
  expect(screen.getByRole("tabpanel")).toHaveAttribute("id", instructions.getAttribute("aria-controls"));
  fireEvent.keyDown(instructions, { key: "ArrowDown" });
  const coding = screen.getByRole("tab", { name: "Coding agents" });
  expect(coding).toHaveFocus();
  expect(coding).toHaveAttribute("aria-selected", "true");
  expect(api.sshResources).not.toHaveBeenCalled();
  await waitFor(() => expect(api.runnerSettings).toHaveBeenCalledTimes(1));
});
