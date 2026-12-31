# Using WebCodex Desktop

[English](desktop-guide.md) | [简体中文](desktop-guide.zh-CN.md)

Desktop starts and maintains the local WebCodex runtime; you describe the work in ChatGPT or another AI client. Local use does not require choosing, adding, activating, or unregistering a Project in Desktop. For installation, Tunnel configuration, and system permissions, see the [installation and connection guide](desktop-install.md).

For contributor workflows—frontend/Tauri development, source runtime resolution, NSIS/DMG packaging, and native smoke tests—see [Desktop development](DESKTOP_DEVELOPMENT.md).

On a fresh installation, click **Get started**. Desktop prepares this computer under your signed-in account, observes both services and opens Connections. Add folders later in **Projects**. Open **Settings → Runtime and services** for alternate roles, custom binaries and service controls. [Windows acceptance checklist](desktop-windows-acceptance.md)

## Runtime project inventory

**Projects** shows Runtime Projects observed on the current Runner, including Git branches, active Sessions, and recent activity. **Add local folder** is an optional shortcut for explicitly authorizing and registering another folder on this computer, not a prerequisite for model-driven work. Runtime Project identity remains the authorization, routing, persistence, audit, and Session boundary, but it is not a Desktop setup resource that users need to maintain.

For local Full Runtime, ChatGPT/model-driven calls supply the concrete workspace path. `work_on_project(path)` reuses the exact registered Project when present or registers it on demand when Runner policy permits. Multiple Projects can remain active concurrently; opening one does not revoke another.

The Runner filesystem policy remains the authority boundary. A fresh Desktop local Runner uses the normal Runner policy defaults; an empty `allowed_roots` resolves to the user's home directory. Explicit Runner policy can narrow that scope. This is Runner-level authority, separate from Runtime Project identity: a Project on one drive or root does not authorize another drive or unrelated path unless that target is also inside `allowed_roots`. Project registration never expands this scope.

## Configuration and data

Open **Settings → Configuration and data** to see the current Environment root,
the actual Desktop app-data root, and saved Server, Runner, Tunnel, credential,
data and log locations. These remain separate authorities. Locations come from
saved configuration; they do not confirm a running process's effective settings.
Unknown, missing, remote and unconfigured locations have distinct states. Open
is available only for a native-confirmed local directory. Journal/system log
entries explain their existing viewing method; Desktop Activity/output is in
memory.

Refresh, path copy and JSON export are explicit actions. Exports contain private
local paths and identity metadata, so review them before sharing and choose a
private destination. The default **backup manifest** describes safe projections,
excluded contents and missing recovery materials; it contains no configuration,
credential, database, log or project files and cannot restore an Environment.
Incomplete inventories cannot be exported. Full secret backup and restore require
a separate design. See the [schema and validation report](implementation/configuration-inventory-backup-manifest.md).

If old runtime status snapshots occupy substantial space, copy the local Server
database path here and follow the [offline audit cleanup guide](CLI.md#offline-status-audit-cleanup).
Stopping the Server is required even when Desktop is closed.

## Runner job capacity

**Projects → Devices** shows each Runner's reported durable Job usage:
running, queued, and the effective concurrency limit. Counts follow the Server's
capacity aggregate: stop-requested Jobs remain in the running count until termination
because they still occupy execution slots. Offline, stale, unavailable, or unsupported observations
never mean zero usage; ordinary request-dispatch queues are separate.

In **Settings → Runtime & services → Runner job capacity**, Desktop-managed local
Runners can save **Maximum concurrent jobs** as a whole number from **1 to 64**.
The default for an omitted setting is **32**; explicit saved values are preserved. The saved value and current effective limit are shown
separately. **Save and apply** stages the exact local Runner configuration, preserves
unrelated settings, then validates and reloads with a generation fence. A definite
rejection restores only an unchanged candidate; an uncertain result requires
reconciliation and is never blindly retried or rolled back. Running Jobs continue.

**Restart Runner…** remains a separate operation with an interruption warning.
Restarting applies the saved Runner configuration and may interrupt Jobs,
browser sessions, and handoffs. Desktop reuses its existing owned-process or
persistent-service restart path. Remote and independently managed Runners remain
read-only; their actual operator must edit and apply their configuration.
A restart is not reported as applying the saved limit until fresh Runner status
reports that limit.

## Windows startup and upgrades

**After sign-in (recommended)** uses user-session Task Scheduler tasks. This is the ordinary Desktop path and does not require an administrator account or a service password. Server, Runner and Tunnel use the signed-in user's identity. Closing Desktop does not stop these tasks; signing out ends the user-session path.

**At computer startup (advanced)** is under **Advanced deployment options**. It uses SCM and is intended for always-on or remotely managed machines that must run before sign-in. It requires administrator authorization and has different filesystem and desktop-session permissions. It is not a more reliable or more capable version of normal Desktop startup.

Upgrading a legacy Desktop-owned environment preserves its Server, Runner identity, projects and saved Tunnel credentials. New migrations default to user-session startup. An interrupted migration or an already managed environment retains its recorded manager; Desktop never silently replaces an existing SCM service with a second scheduled task. Resume the saved operation after fixing its diagnostic rather than deleting configuration or creating another connection.

## First use

1. On a new computer, click **Get started** to prepare one local Server and Runner under your signed-in account. You do not need an initial Project. Settings retains alternate setup roles and service controls.
2. Open **Connect an AI app**, **Projects**, or the overview. Once an AI app is connected, describe the work there. When a request identifies a workspace path, the runtime resolves or registers that Project automatically within the Runner's allowed scope. Later launches observe saved persistent services rather than silently restarting stopped components.
3. **Projects** shows Runtime Projects that have appeared. To add a local folder manually, choose **Add local folder**, select it, and confirm **Authorize and add folder**. This explicitly adds access to that folder and its subfolders through the existing local Runner; Server and Tunnel credentials are reused. Viewer-only connections cannot add local folders.
4. Configure **OpenAI Secure Tunnel** only when external ChatGPT reachability is needed. Tunnel setup controls connectivity; it does not define Project authority.
5. A real observed project call verifies prior client use, not current host presence.

For **Connect to another computer**, enter a direct Server URL reachable from this computer and a one-time pairing code in the protected input. ChatGPT uses OpenAI Tunnel separately; a Tunnel address or the main node’s loopback URL is not the additional Runner’s endpoint. You do not need the main node’s Tunnel key or bootstrap credential. Saved connections reuse their identity. **Advanced** retains explicit Server-only and viewer-only setup; reopening setup preserves an existing environment’s role and startup ownership.

For temporary sharing of one project, open **All setup options → Advanced**, choose Quick Share and a connection provider. Quick Share keeps its own explicit project selection and temporary lifecycle.

## Add another device

On a saved local Server environment, open **Projects → Add device** (also available before any device has appeared). Opening the dialog does not issue a code. Supply a Server URL reachable from the other machine, then explicitly choose **Create invitation**. The existing Core and Server authorization decide whether issuance is allowed; the advertised URL never selects the issuance target. No listener, firewall or service settings are changed.

The ten-minute, single-use code is masked by default. **Show code** and each copy action require a click. Install WebCodex on the other machine, choose **Connect to another computer**, and enter that URL and code. Its initial Project can be skipped. Closing the dialog, changing environment or ending the local display period clears the displayed code; closing does not revoke the Server invitation. Failed or uncertain requests are not retried automatically.

Choose **View devices and projects** to refresh the existing authorized inventory. Invitation creation, a Runner appearing online, and a real ChatGPT Project read are separate observations. Projects remain on their owning machines; identical names and paths are distinguished by Runner and Project identities.

## Start each day on Home

Home shows ChatGPT and Gemini connection status, Projects and Service events. Recent activity links up to three projects with the latest observed session updates. Choose **Needs attention** to inspect loaded sessions with open tasks, questions, risks or failed checks. You can start Desktop without a default project.

- **Projects** shows observed Runtime Projects and an optional **Add local folder** shortcut. Model/runtime path resolution remains the normal workflow.
- **Activity** and **Extensions** operate on the Runtime Project associated with the selected Session or observed context.
- **Connection** manages external reachability independently from Project authority.
- **Settings** exposes Runner configuration, diagnostics, and explicit operational controls.

Persistent environments use the shared setup and service lifecycle described in the [unified installation guide](unified-installation.md). Desktop also shows the Server-authorized fleet, including remote Runners and their projects; remote paths are display-only on this computer. A viewer has no local Runner. The [native acceptance record](unified-deployment-validation.md) distinguishes automated checks from real-machine installer and migration acceptance.

You do not need to stop the runtime or OpenAI Secure Tunnel when ChatGPT moves between workspace directories. Compatible paths are resolved against current Runner policy and registered lazily by the runtime.

Projects lists working folders before **Devices**. Runner reads files and runs commands on each device; **Connected to Server** describes its service connection. An unavailable desktop session concerns screenshots, windows, mouse and keyboard actions. File and command tools do not depend on that session. Missing or stale observations remain unconfirmed, and a connected desktop session does not establish system permissions. The local permission shortcut opens Settings without starting services or requesting permissions.

Activity separates **Tool calls**, **Workflow Sessions**, and **Service events**. Call sources show their latest call and open the full history. **Call completed** describes execution, not ChatGPT receipt. Sessions show progress, running jobs, and outstanding items; **Open** does not imply running. Check results use readable states, without duplicate job counts or empty attention items. HTTP delivery evidence and internal identifiers remain in details.

Select a project name to open its Workflow Sessions. Use **Copy path** beside the folder path to copy it, including for a remote device. Counts show open sessions from the current overview scan. An unavailable summary does not imply zero sessions. On platforms without native permission probing, desktop access settings explain the missing probe and point to desktop sign-in and the Projects session status; missing permission evidence does not imply unavailable desktop tools.

## Connect ChatGPT

Open **Connections → Connect ChatGPT**, enter the OpenAI Tunnel ID and API key, and click **Save**. The app-specific form keeps the provider and local Server ownership selected; optional name and startup settings are under **Advanced**. The advanced **Add connection** editor remains available for custom configuration. If saving shows **Restart Server**, apply the saved settings using that explicit action and wait for the connection to become ready. Saving credentials alone does not prove that the Tunnel or ChatGPT is connected.

In ChatGPT, add or connect WebCodex using the same Tunnel ID and choose no authentication. Keep the API key in Desktop. See the [installation guide](desktop-install.md) for the current ChatGPT creation steps. **Using ChatGPT** asks ChatGPT to call `get_runtime_status` with the local Runner’s exact `client_id`. Return to the guide to see when the Server last completed a matching check. This works without a default Project. With a default Project, the guide also asks ChatGPT to read a file and shows Project activity separately.

For the default Full local setup, the guide labels a successful check **on this local Server**. The regular OpenAI Tunnel forwards the request with the Server’s protected bootstrap credential. Desktop checks its saved loopback Server binding and your current access to the exact Runner. This timestamp applies across the Server’s Tunnels and carries no user or profile identity. Checks authenticated with a personal credential or managed-user OAuth are labeled **for this account**. The guide displays the more recent authorized check. After upgrading an older Tunnel or Server, repeat the read-only check to record the required source and target. [Account-based connections](MCP.md#oauth2)

## Connect Gemini on the web

Desktop must first establish and verify a Cloudflare HTTPS tunnel. The exact **public MCP address**, for example `https://<your-actual-quick-host>.trycloudflare.com/mcp`, appears in the Gemini connection card only after verification. If the card says **No verified public MCP address yet**, check its reason and start/recover the Cloudflare connection first. Do not paste `http://127.0.0.1:<local-port>` or an unrelated Server homepage into Gemini. Manual OAuth client credentials in Advanced settings are not needed for Gemini DCR.

Open **Connections → Connect Gemini**. ChatGPT (OpenAI Secure Tunnel) and Gemini (Cloudflare + OAuth) can stay connected to the same local WebCodex Server simultaneously. If Desktop detects an existing local setup, click **Check existing setup**. Desktop checks ownership, project inventory, legacy bindings and active work before recording a migration. Review the service interruption before choosing **Save and switch services**. An interrupted migration uses its saved recovery record; if an earlier attempt left no installed background services, Desktop offers **Clear unfinished record and recheck**. On a new computer, choose **Prepare this computer → Get started**. Both paths return to Gemini. For a remote Server, configure Gemini on its host or obtain the MCP address from its owner.

1. Click **Connect Gemini**. Desktop reuses the selected Cloudflare profile or creates a Quick connection, enables app registration and starts it. An interactive start can install the pinned, SHA-256-verified component. Wait for the verified address. Older Servers may need one explicit restart to load the private ingress listener.
2. Click **Copy MCP address** and **Open Gemini**. In Gemini on the web, go to **Settings → Connected Apps → Custom apps**, add the address and click **Next**. Some accounts show Connected Apps under Personal Intelligence. Follow the redirect to WebCodex, check the address, expand **Connection steps** in Desktop, click **Copy WebCodex sign-in credential**, confirm the clipboard action and paste it only into that WebCodex sign-in page. This is the connection owner’s user credential. Approve the requested access. Gemini's form needs only the MCP address.
3. Type `@` in Gemini, select the app and ask “Show my WebCodex Runtime status.” Desktop shows observed OAuth use and successful MCP tool calls on this run separately. Continue using the tools in chat. Gemini may ask you to confirm write actions. [Google’s custom app guide](https://support.google.com/gemini/answer/17209137)

New connections can request [ordinary tool permissions](DEPLOYMENT.md#dynamic-client-registration), including Browser, screen and clipboard control, local MCP, SSH, Coding Agent and plugin invocation. Approve only trusted apps. With `mcp:local`, use the `list` action of `mcp_tool` to see configured Runner services. Upgrading preserves old limits. Revoke the old dynamic client, remove and re-add the app in Gemini, then review consent again. If the old credential yields `invalid_scope`, narrow the request or ask the operator to issue a new PAT covering the request for the same owner and sign in to WebCodex again.

For a **long-term connection**, choose **Use a fixed address**. You can reuse a saved Named connection and its credentials. To set up a new one, follow these steps.

1. In WebCodex enter the Cloudflare Tunnel ID, planned HTTPS origin and Tunnel token. Choose the Server or a separate service as owner, select the startup preference and save. You can set up the Cloudflare route afterwards.
2. Click **Copy Service URL** in the editor or on the saved connection card. In Cloudflare, route the fixed hostname to this local HTTP address and save the route. If the address is unavailable, refresh Desktop and check the local Server settings.
3. Connect or reconnect in WebCodex. After verification, copy the public HTTPS MCP address into Gemini. Once connected, you can find the local Service URL under **Advanced connection settings**.

One Cloudflare connection can be active per Server. When switching, stop the active connection and explicitly select which one starts automatically in its editor.

For Cloudflare Named, leave **Tunnel protocol** on **Automatic** to let cloudflared choose. Try **HTTP/2** when UDP is unreliable, or choose **QUIC** to require QUIC. The choice applies on the next tunnel launch. Quick always uses HTTP/2.

| What you see | How to continue |
| --- | --- |
| Owner or Runner unavailable | Open Runtime settings and check the local Server and its owner’s Runner. If `cloudflared` is missing, click **Connect Gemini** to download a verified binary automatically, or install version 2025.4.0 or later manually and start the connection again. |
| Sign-in information temporarily unavailable | Leave the connection running. WebCodex automatically checks the public sign-in metadata again. |
| Address pending or fixed address unreachable | Wait for startup and public verification. For Named, check the Cloudflare hostname route against the displayed local forwarding target, then reconnect. If copying fails, select and copy the address shown. |
| Custom apps missing | [Google’s guide](https://support.google.com/gemini/answer/17209137) says you must be in the US, be at least 18, use a personal Google Account, and have Gemini History enabled. It lists English as the supported language. Users have reported that custom apps also work in other regions and with non-English interfaces. Check whether Custom apps appears in your Gemini account. |
| Sign-in canceled or authorization pending | Reopen the app in Gemini, finish authorization and request Runtime status. For debugging, inspect the Event Log in Developer Mode. [Google’s debugging guide](https://developers.google.com/connected-apps/mcp/dev-mode/usage) |
| Window closed or tunnel restarted | Persistent services run independently. Reopening Desktop reads the current status. After stopping and rebuilding Quick, copy the new address, add it in Gemini and authorize again. Named retains valid grants for the same configuration, owner and fixed origin. |

To pause access, click **Stop** in Desktop. To unlink the app from Google, open its details in Gemini’s Connected Apps and click **Disconnect**. To revoke all dynamically registered clients for this connection, edit it in Desktop, turn off **Allow automatic OAuth client registration**, save and apply the configuration. [Google’s disconnection instructions](https://support.google.com/gemini/answer/17209137)

## Connections and recovery

Connection cards show observed Tunnel and local MCP reachability. Failures include a specific reason and a shortcut to proxy settings, Runtime, or diagnostics. The page shows the current network route; failure guidance uses the failed attempt’s proxy evidence and never changes routes automatically.

Use **Add Connection** or a connection card’s **Edit** button to enter the Tunnel ID and write-only API key. Both remain editable while the Tunnel is running or stopped. Save persists the configuration and replaces only an active Desktop-owned regular Tunnel; Server and Runner keep running. A stopped Tunnel stays stopped until explicitly started. Blank API key retains the saved key. Saved keys are never returned to the UI.

Saving and reconnecting are separate outcomes. A failed replacement reports **Configuration saved, but the tunnel needs recovery**: retry the connection rather than re-entering the saved key. Unconfirmed process cleanup retains ownership for retry instead of claiming the old process stopped. Quick Share keeps its temporary lifecycle; changed credentials apply on its next start.

The guide timestamps the last matching Runner check and shows meaningful Project activity separately. Both describe past use. An empty or unavailable history leaves the connection **unverified**. Current Host presence is unknown.

| Situation | Next action |
| --- | --- |
| A local Server or Runner is stopped | For a Core-managed persistent environment, explicitly start that component in Diagnostics; opening Desktop does not restart a deliberately stopped service |
| A requested workspace is outside Runner policy | Narrowly update the Runner access policy for the intended workspace, then retry the natural-language request |
| Tunnel ID or API key is missing | Enter and save the Tunnel ID and API key in Desktop; quitting and reopening is needed only for environment-variable changes |
| Start failed with no active tunnel | Fix configuration or networking, then click Start again |
| An existing tunnel reports an error | Stop it, then start it again; stop failures remain visible and can be retried |
| Tunnel ready but clipboard handoff failed | Use Copy Tunnel ID on Connection, or select the displayed ID and copy manually; no restart needed |
| Tunnel ready, waiting for ChatGPT | Configure the Tunnel in ChatGPT and ask it to work in the intended workspace |
**Settings → Network** controls automatic, direct, and custom HTTP proxy modes. Stop a running tunnel before changing its proxy, save, then start it again.

## Instructions, Skills, and native Tool Plugins

Paths appear as individual rows. Pick a file or folder, or enter its full path. Additions, edits, and removals remain drafts until **Save**; **Cancel** restores the selected category's saved paths. When a project has no Skills, use **Add Skill Folder** above the preview. Failed settings reads show a refresh prompt and retain existing path drafts.

**Extensions** groups Coding agents, SSH resources, MCP servers, Skills, and Instructions into categories. Configure shared local Runner paths without selecting a project; the separate project picker selects the read-only catalog preview. The global instruction editor remains independent of that preview. Extensions uses category navigation. Instructions and Skills show only their own path settings. Switching categories or project previews retains drafts; saving one category does not apply unsaved changes in another. Save up to 16 absolute instruction paths and 16 absolute Skill roots. Saves target the exact observed local Runner configuration and reject stale path edits, preserving unrelated configuration, comments, credentials, and existing provider settings. A viewer does not configure a remote Runner's local files through this panel.

**Add a native Tool Plugin** registers a new trusted provider by ID, display name, executable, string-array arguments, and optional absolute working directory. Existing IDs are never overwritten. Arguments are write-only and cleared after submission; use configuration profiles for credentials. The saved registration list is not a live health check. Existing registration edits/removal and advanced provider fields remain in the shown Runner configuration file.

Saving paths or registering a Plugin does not start it or silently restart the Runner. **Restart Desktop-owned Runner** explicitly applies saved configuration, interrupts its current work, and keeps Server and regular Tunnel processes. An independently managed Runner must be restarted by its actual owner.

## macOS permission guidance

The first foreground launch with missing Desktop permissions presents an explanation with **Request Accessibility**, **Request screen recording**, and a continue action. Background/login launches do not open a permission dialog over other applications. Requests require an explicit button press; denying or dismissing them does not prevent ordinary project work. Recheck from Settings after changing system permissions.

Desktop's own permission results do not prove that a separately launched Runner is authorized. For a persistent Runner, GUI operations execute in its same-user interactive helper and require an active, unlocked session; the project service can remain online without GUI availability. Grant permissions to the actual helper process shown by macOS and follow the system's restart guidance. A legacy foreground Runner still uses its own Computer backend. The UI labels unobserved Runner authorization honestly. Native GUI helper and session behavior still requires the platform checks in [Deployment validation](unified-deployment-validation.md). Windows does not display macOS permission controls.

## Activity, settings, and background operation

If the local Server exits during startup, expand the error's **Details**. Desktop shows the exit code when available and, for a recognized HTTP listener bind failure, the socket address and OS error code (for example, `127.0.0.1:54611` and `os error 10013`). These diagnostics are extracted from bounded process output; arbitrary log text is not displayed. This does not change port selection or recovery behavior.

**Activity** shows newest entries first. Search content or sources, or select **Warnings and errors only**. Filtering never deletes records.

**Settings** groups controls into General, Files & permissions, Network, Runtime, Troubleshooting, and About & updates. Selecting a category shows its configuration directly. Switching categories preserves network and tracing drafts without saving or restarting services. General contains language, appearance, and launch at login; Files & permissions contains allowed Runner folders and macOS Computer Use permissions. You can also switch language at the bottom of the sidebar. Supported languages are 简体中文, 繁體中文, English, 日本語, 한국어, Deutsch, and Français. The selection is remembered across restarts, and activity times follow the selected locale. System tray menus follow the selected language, including background startup. Raw backend diagnostics remain in English; the operating system controls native file-picker language.

Closing the window hides Desktop in the menu bar or system tray. On macOS, turn on **Hide Dock icon when window is closed** in the menu bar menu to also remove the Dock icon while the window is closed. Persistent Server, Runner, and Tunnel services continue independently of that window, including when Desktop quits. **Quit WebCodex** ends Desktop and processes it directly owns, such as a temporary Quick Share and legacy Desktop-owned runtime or regular Tunnel. Use the explicit Diagnostics controls for Core-managed local services; they appear only for components this computer owns. A viewer has no local Runner control, and a Server-only computer has no Runner control. A custom legacy service can be observed through its Server connection without Desktop taking over its lifecycle. The legacy Desktop-managed runtime stop in Settings → Runtime also updates its saved startup preference; it does not stop an independent service.

Use **⌘ + 1–6** on macOS or **Ctrl + 1–6** on Windows to switch between Home, Projects, Activity, Connections, Extensions, and Settings; **⌘ / Ctrl + 7** opens Runtime Console and **⌘ / Ctrl + ,** opens Settings. Hold ⌘ or Ctrl briefly to show each page's number in the sidebar. Navigation shortcuts also work inside inputs and language selectors; ordinary typing and text-editing shortcuts remain available. Installed builds do not reload the window on F5 or ⌘ / Ctrl + R, so unsaved drafts are not lost; the page context menu appears only for selected text and editable fields. Use Tab to focus controls and Enter to activate them; Settings categories support Up/Down arrows and Home/End.

Runtime and Troubleshooting have dedicated Settings categories with their main actions visible. An explicit stop displays Stopped with a Start action. Activity prioritizes results; enable Show process details for routine process events. Configure Tunnel ID and credentials on Connection; API keys are never displayed.

### Projectless Runtime

A Full Runtime consists of the Server, Runner, and the Runner's observed Project inventory. A Desktop default/display Project is optional and a fresh local Desktop intentionally starts without one. A persistent environment can instead be Server-only or a viewer. Reopening Desktop observes persistent services without restarting components that were explicitly stopped.
Desktop restart resumes the saved Server/Runner identity and Connections without registering a Project. Concrete Runtime Projects appear when model-driven work resolves a workspace path. A complete online Runner inventory is authoritative for those registrations; Desktop may reconcile stale display history, but the normal Desktop UI does not mutate Project registration state.

Project directories, Git files, and Runner policy remain separate concerns: lazy Project registration creates or reuses runtime identity for an already-authorized path and does not broaden `allowed_roots`.

## Local Computer activity and pause

On Windows, the native tray shows Computer observation/control activity and offers
**Pause Computer Control** for the saved local Runner. Observation remains available
while control is paused. See [Local Computer Control](agent/computer-local-control.md)
for resume, optional edge hints, shortcuts, and execution boundaries.
