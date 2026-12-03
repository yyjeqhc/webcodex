import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { DesktopMantineProvider } from "../../components/DesktopMantineProvider";
import { LocaleProvider } from "../../i18n/locale";
import type { DesktopState } from "../../models/topology";
import { FloatingMonitorApp } from "./FloatingMonitor";

const native = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: native.invoke, isTauri: () => false }));

const state: DesktopState = {
  workspace_runner: { config_path: "/fixture/runner.toml", client_id: "local", server_url: "http://localhost:8080" },
  topology: { experience: "full", runner: { kind: "local" }, server: { kind: "local" }, exposure: { kind: "none" }, enrollment: { kind: "shared_key" } },
  readiness: { server: "ready", runner: "ready", exposure: "disabled", project: "ready", runtime_ready: true, ready_for_chatgpt: true, summary: "Ready", summary_kind: "ready_for_chat_gpt" },
  project: { path: "/work/PharmaWMS", allowed_root: "/work", is_git_repository: true, runtime_project_id: "agent:local:pharma" },
  current_operation: null, saved_projects: [], activity_sequence: 0,
  openai_tunnel_configured: false,
  openai_tunnel_config: { tunnel_id_present: false, api_key_present: false, source: "file", saved_tunnel_id: null },
  regular_tunnel_available: false, runtime_autostart: false, preferred_connection: "no_chat_gpt",
  tunnel_proxy: { mode: "auto", custom_url: null, effective_source: "none", effective_proxy_present: false, system_proxy_detected: false },
};

const overview = {
  projects_available: true,
  visible_projects: 1,
  projects: [{ id: "agent:local:pharma", name: "PharmaWMS", path: "/work/PharmaWMS", connected: true }],
  projects_truncated: false,
  runners: [{ client_id: "local", connected: true, status: "online", jobs_running: 2, jobs_queued: 0, job_concurrency_limit: 4 }],
  recent_sessions: {
    truncated: false,
    scan_truncated: false,
    sessions: [{
      session_id: "session-1",
      title: "PharmaWMS release validation",
      lifecycle: "active",
      updated_at: 1,
      project_id: "agent:local:pharma",
      project_name: "PharmaWMS",
      running_call: true,
      running_jobs: 2,
      running_jobs_complete: true,
      current_activity: { kind: "run", state: "running", summary: "Validating the receiving journey" },
      overview: { attention: { open_todos: 1, open_questions: 0, open_risks: 0 }, reported_progress: { text: "Validating the receiving journey", reported_at: 1 } },
    }],
  },
};

function view() {
  return <DesktopMantineProvider><LocaleProvider><FloatingMonitorApp /></LocaleProvider></DesktopMantineProvider>;
}

beforeEach(() => {
  vi.resetAllMocks();
  localStorage.setItem("webcodex.desktop.locale", "en-US");
  native.invoke.mockImplementation(async (command: string, args?: { request?: { kind?: string } }) => {
    if (command === "get_desktop_state") return state;
    if (command === "workspace_query") {
      if (args?.request?.kind === "overview") return overview;
      if (args?.request?.kind === "projects") return { projects: overview.projects, total: 1, truncated: false };
      if (args?.request?.kind === "windows") return { windows: [] };
    }
    if (command === "desktop_shell_show_main_window" || command === "desktop_shell_hide_floating_monitor") return undefined;
    throw new Error(`Unexpected native command: ${command}`);
  });
});

afterEach(() => vi.restoreAllMocks());

it("shows live Server and Runner status with the active Workflow Session", async () => {
  render(view());
  expect(await screen.findByText("PharmaWMS release validation")).toBeVisible();
  expect(screen.getByText("Server")).toBeVisible();
  expect(screen.getByText("Runner")).toBeVisible();
  expect(screen.getByText("Validating the receiving journey")).toBeVisible();
  expect(screen.getByText("2 Active jobs")).toBeVisible();
});

it("opens the full app and then hides the floating monitor", async () => {
  render(view());
  await screen.findByText("PharmaWMS release validation");
  fireEvent.click(screen.getByRole("button", { name: "Open full WebCodex" }));
  await waitFor(() => expect(native.invoke).toHaveBeenCalledWith("desktop_shell_show_main_window"));
  expect(native.invoke).toHaveBeenCalledWith("desktop_shell_hide_floating_monitor");
});
