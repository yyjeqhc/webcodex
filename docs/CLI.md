# WebCodex CLI

The `webcodex` command is the unified operator and developer interface. It
covers project setup, Server and Runner lifecycle, device enrollment, token
management, and read-only operator checks.

Remote operations (users, tokens, pairing, operator checks) go through the
Server HTTP API, and the CLI is a convenient client for them. Local operations
(project setup, service management, task review decisions) run directly on the
host machine and are not available through the Server API.

The CLI produces three binaries when built from source:

- `webcodex` — the unified command documented here.
- `webcodex-server` — the Server process (started and supervised with
  `webcodex server ...`).
- `webcodex-runner` — the Runner process that executes project work (started
  and supervised with `webcodex runner ...`).

`webcodex --help` lists the top-level namespaces. The sections below explain what each namespace is for. This is the complete CLI reference; ordinary users do not need to understand every command, credential, or internal configuration field before their first successful setup.

For everyday development, follow the [Full Setup guide](PERSONAL_SETUP.md) and use a regular Server + Runner. `webcodex share` is the explicit **temporary one-project trial/share** entry on Linux, macOS, and Windows; it prepares the temporary project environment, Server, Runner, and optional Tunnel for that foreground run and ends when the process exits. Running bare `webcodex` in an interactive Git checkout remains a Linux/macOS convenience shortcut into that same temporary `share` flow.

## Command map

### Environment configuration

For a new personal machine: `webcodex environment configure --create --runner --scope user`,
then `webcodex environment configure-tunnel default --host embedded` and
`webcodex environment status`. Embedded is the recommended persistent ownership:
the Server loads the profile at startup, while configuration never installs a
standalone Tunnel service or restarts a running Server implicitly. Local user/Runner
credentials are created internally; no pairing input is needed. Linux user services
depend on linger for post-logout persistence; macOS LaunchAgents and Windows
interactive tasks require a signed-in owner. Scope changes do not adopt existing
services. [Lifecycle and compatibility details](implementation/personal-environment-lifecycle.md).

`webcodex environment` and Desktop call the same setup core. This namespace configures the machine's persistent environment; the existing project-level `webcodex setup` command keeps its original meaning. Installer availability and native acceptance are tracked in [Unified installation](unified-installation.md) and [Deployment validation](unified-deployment-validation.md).

| Command | Purpose |
| --- | --- |
| `webcodex environment configure [--scope user\|system]` | Choose create/join and local Runner/viewer. New environments default to the owner's user service; existing environments keep their saved manager. System scope explicitly requests machine-service authorization. |
| `configure --create --project PATH` / `configure --create --no-project` | Create or resume local Server + Runner / Server-only setup. |
| `configure --join URL --project PATH --code-stdin` | Join with a project; read one Runner pairing code from stdin, then save credentials, register the project, install services, and verify readiness. |
| `configure --join URL --no-project --token-file PATH` | Join as a viewer with a protected user API credential; creates no local Runner identity or service. Omit the file option for hidden terminal input. |
| `resume` | Reconcile saved progress and complete missing steps without silently rebinding the environment. |
| `invite` | Create a short-lived Runner invitation on the environment's local Server; the displayed code is sensitive. |
| `add-project PATH` | Reuse the existing Runner identity; a viewer must complete Runner enrollment first. |
| `status --json` / `doctor --json` | Inspect saved configuration, Server reachability, Runner/project readiness, and structured diagnostics. |
| `start COMPONENT` / `stop COMPONENT` / `restart COMPONENT` | Explicitly manage an environment-owned `server`, `runner`, or standalone `tunnel`; use `--profile NAME` for a named standalone Tunnel. |
| `configure-tunnel [PROFILE] --host embedded\|standalone [--credentials-file PATH]` | Create a named profile directly under the Server lifecycle or as a separate service. Credentials come only from hidden input or a protected file. |
| `configure-tunnel PROFILE --expected-revision N --protocol auto\|http2\|quic` | Select the Cloudflare Named transport for the next launch. Omitting this option preserves the saved choice and defaults to auto for new profiles. |
| `tunnel-status [PROFILE]` | Inspect the exact profile identity, owner, readiness and whether an explicit Server restart is required. |
| `tunnel-host PROFILE --host embedded\|standalone` | Transfer an existing profile only after the previous owner is cleanly stopped and, for standalone, uninstalled. |
| `repair-user-credential [--token-file PATH]` | Verify and replace the saved user credential without pairing or changing service state. |
| `repair-credential runner` | Repair Windows SCM account credentials through hidden input. |

Use `webcodex environment --help` for the complete namespace, including Tunnel profiles and installer upgrade/recovery commands. For installations older than v0.4.6, first use the v0.4.6 bridge described in the [compatibility policy](compatibility-policy.md); v0.5 does not provide the removed pre-Environment Linux migration commands. Public environment commands support `--json` and `--environment-dir PATH`. Do not put tokens, pairing codes, or service passwords in command arguments. When pairing redemption is uncertain, read the recovery diagnostic before explicitly supplying a replacement through `resume --new-pairing-code --code-stdin`; do not replay the old code automatically.

### Local unified updates (Linux terminal)

`webcodex environment update` uses the same official release discovery, private
Desktop download cache, candidate verifier and Environment transaction as Desktop.
It updates the local official unified package, including its installed Desktop,
CLI, Server and Runner files; it never updates remote Runner installations.
An additional Runner uses this entry without opening a Desktop window. It must
still have the existing official unified package installed.

| Command | Effects |
| --- | --- |
| `environment update status` | Inspect the local installation, cached candidate and recorded transaction. Does not discover a new release or create an unconfigured Environment. |
| `environment update check` | Discover the latest official stable release; does not download or install. The release notice is advisory until candidate validation. |
| `environment update download --version VERSION` | Download and validate that stable version into the existing private cache. Does not prepare services or install. |
| `environment update apply --version VERSION --yes` | Revalidate the exact cached candidate and Environment, check tasks, prepare owned services and dispatch the existing installer helper. |
| `environment update resume --operation-id ID --yes` | Retry the existing completion mechanism only when Core proves the recorded operation can be safely continued. Never dispatches another installer. |
| `environment update rollback --operation-id ID --yes` | Restore only when Core proves replacement has not begun, or release maintenance for an already restored operation. Ambiguous/later phases require the existing explicit recovery procedure. |

All commands accept `--environment-dir PATH` and `--json`. JSON stdout is a single
schema-1 document capped at 64 KiB; action failure returns a nonzero exit status.
It contains fixed component identities, known phases and static error kinds;
it excludes raw configuration, owner receipts, service arguments, credentials
and arbitrary installer output. System authorization prompts use the terminal.

Linux application, continuation and restoration require stdin to be a terminal
(for SSH, allocate a TTY), explicit `--yes`, and normal system sudo authorization.
The Environment owner stays unprivileged; only the verified installed installer
helper is elevated with literal arguments. Non-TTY sessions can inspect, check
and download, but are rejected before any service-changing operation. A missing
or ambiguous package format or missing trusted package tools blocks application;
the updater does not switch between DEB and RPM.

macOS and Windows do not gain a headless application adapter here. Their CLI
queries and downloads remain available, while application uses the existing
native Desktop/manual route. Bare Runner, npm, source/dirty builds, custom Runtime,
missing managed Desktop files and unknown ownership retain their installation
type and use the documented manual release path.

Installer acknowledgement is distinct from completed replacement and service
recovery. An uncertain result is not permission to retry installation or race a
rollback. Inspect the operation with `environment update status --json` and use
[the existing upgrade/recovery procedure](unified-installation.md). Interrupting
a download cancels only the download; interrupting after dispatch does not claim
that installation was canceled. Original service state, configuration, identities,
projects and Tunnel credentials remain governed by the existing Core transaction.

### Project / local workflow

These commands work on the current Git project.

| Command | Purpose | Notes |
| --- | --- | --- |
| `webcodex` (no command) | Interactive temporary-share shortcut | Only auto-dispatches to `share` on Linux/macOS when stdin/stdout are terminals and the current directory is inside a Git checkout; otherwise normal help is shown. |
| `webcodex share` | Temporarily share the current project with ChatGPT/MCP | Quick trial/short-lived sharing path on Linux/macOS/Windows; includes temporary setup, local Server + Runner, `cloudflare|openai|none`, and bounded foreground cleanup. Use `PERSONAL_SETUP` for full daily use. |
| `webcodex connect <server>` | Connect the current project to an existing Server | Long-lived path when you already have a Server URL; defaults to hosted shared-key. |
| `webcodex status` | Concise project coding readiness | Short summary; `doctor` is the full diagnostic check. |
| `webcodex doctor` | Read-only readiness checks for the current project | Diagnostics/manual workflow; reports a stable `next action`. |
| `webcodex setup` | Configure the current Git project without starting it | Local-only/manual workflow; creates private state and a Project Credential. |
| `webcodex run` | Start the project-bound loopback Server and local Runner | Local-only/manual workflow; foreground, Ctrl-C stops both. |
| `webcodex disconnect [--project PATH] [--profile NAME]` | Remove one hosted project registration | Exact inverse of `connect` for that repository; never removes the repository or `.git`. |

`webcodex share --auth query-token` is an explicit temporary-share compatibility mode for MCP clients that cannot configure a Bearer header. It accepts the exact share Project Credential only on `/mcp?token=...`, prints a URL-encoded sensitive MCP URL, and tells the client to use No authentication. The mode is disabled for ordinary Server/runtime requests, does not accept PAT/OAuth/shared-key/Runner credentials through the query, and is rejected with `--tunnel openai`. Treat the complete URL as a credential because URL queries may be retained by clients, proxies, clipboards, or access logs. The default remains `--auth bearer`.

`webcodex share --auth oauth --oauth-redirect-uri <exact-callback>` uses OAuth 2.0 Authorization Code with PKCE S256. The OAuth client ID/secret are persisted in protected project state for that project + callback, while the temporary OAuth grants are valid only for the current `share` run. Restarting `share` therefore invalidates old OAuth grants without changing the project. OAuth access tokens are never accepted on Runner transport. Add `--oauth-persist-on-restart` to keep the validated OAuth client and its unexpired, unrevoked grants across ordinary restarts of the same share: the session subject is derived from the persisted client ID instead of a fresh random value, so a restarted share does not force reauthorization. Expiration, revocation, scope and token replay rules remain authoritative, a restarted share replays no effects, and the first run with the flag can require one reauthorization because the previous run's grants were issued under a different session subject. Without the flag, behavior is unchanged. `--project-roots <DIR>` (repeatable, up to 8) explicitly authorizes this share's own project-share OAuth subjects to admit new Projects on demand from existing directories under the given canonical parent roots, so newly cloned repositories and new plain directories start working through the same MCP entry without per-project registration. The grant is validated and canonicalized at share start, persisted next to the share OAuth client state with durable update semantics: re-sending the same list is a no-op, a changed list atomically replaces the previous one (a failed update never destroys it), omitting the flag restores the last saved list, and `--no-project-roots` removes the persisted grant so removed roots never revive on a later restart. The grant is scoped to this identity on this Runner: paths outside the granted roots — including textual-prefix siblings, symlink escapes and missing directories — keep the `project_registry_scope_denied` fence, and the Runner `allowed_roots` policy remains the real execution boundary.


Quick Tunnel origins remain temporary. For an operator-managed stable HTTPS origin, use `--tunnel none --public-url https://share.example` and route that origin to the loopback WebCodex Server yourself; `--public-url` advertises the external origin/issuer and does not create a proxy or tunnel.

`webcodex share --tunnel openai` uses the native Rust Secure MCP Tunnel client. It requires `CONTROL_PLANE_TUNNEL_ID` and a Restricted `CONTROL_PLANE_API_KEY` with Tunnels Read + Use, and supports `--auth bearer`. The temporary local Bearer stays in memory and is injected only into the fixed local MCP hop. ChatGPT uses Connection: Tunnel + No authentication. Startup verifies local MCP and a successful control-plane poll; no external tunnel-client binary, doctor process or health port is used. Strict deadlines, bounded ingress, no local execution replay and an uncertain-restart latch are described in the [crate contract](../crates/webcodex-openai-tunnel/README.md).

For public `share`, WebCodex best-effort copies only the MCP URL to the clipboard and does not copy the temporary credential in the default Bearer/OAuth modes. The explicit `--auth query-token` mode instead copies the sensitive tokenized URL by design and says so in its status output. Interactive Linux/macOS terminals also offer an Enter shortcut to open ChatGPT App settings. Clipboard/browser integration is convenience-only and never gates runtime readiness. Use `--no-copy-url` to suppress clipboard access.

For supervised machine integration, `webcodex share --json --stop-on-stdin-eof` keeps the same foreground lifecycle but also treats the supervising parent's closed stdin as a stop request. This lets Desktop or another structured process owner ask `share` to clean up its own temporary Server, Runner, and Tunnel without shell-command signaling. The flag is rejected outside `--json` mode.

`webcodex connect <server> --auth oauth --oauth-redirect-uri <exact-callback>` is the ordinary hosted OAuth path. The Runner keeps its existing hosted credential while the MCP client uses OAuth. Add `--oauth-computer-permissions`, `--oauth-local-mcp`, or `--oauth-local-ssh` only when those optional capabilities are actually needed; they are explicit permission changes and can require reauthorization. `--oauth-local-ssh` grants the MCP client the optional `ssh:local` authority needed by the model-facing `manage_ssh_resource` onboarding tool; it does not expose SSH credentials or make a registered resource active without the Runner restart reported by that tool. See [MCP](MCP.md#oauth2) for client setup and [Authentication](AUTH_MODEL.md#oauth2) for the security model.

Shared-key OAuth delegation for Browser Use requires explicit `--oauth-browser-permissions` on `connect --auth oauth`. It adds only `browser:read`, `browser:control`, and `browser:launch`. The baseline excludes Browser scopes. Browser authority is independent of `--oauth-computer-permissions` and its consent checkboxes. Existing clients never expand automatically; narrow historical profiles gain only the explicitly selected class. Scope ceiling changes revoke old grants and require reauthorization. Reusing a Browser-enabled profile requires the flag again.

For managed OAuth, use a PAT with `account:manage` (or the `admin` super-scope) to create/list/update/revoke OAuth clients; ordinary account managers remain limited to their own clients. OAuth access tokens cannot perform these first-party management operations. Authorize only scopes held by the PAT; `offline_access` is a refresh capability, not a runtime permission. To enable admin diagnostics in a managed OAuth connection, authorize your own managed client with an admin PAT. Existing connections need one reauthorization after upgrade; later refreshes preserve the grant authority. Shared-key `connect --auth oauth` does not grant admin. See [Authentication](AUTH_MODEL.md#oauth2).

The advanced managed identity flow remains available as `--auth managed-oauth --oauth-redirect-uri <exact-callback>` and requires `webcodex login`; `--user` applies only to that mode.

`disconnect` matches the canonical repository path, not a basename or project id. If the same
repository is registered in more than one hosted profile, specify `--profile`. With a live
managed Runner it performs a structured unregister before removing the local registration;
with a stopped Runner it removes only the exact local project registration. Other projects,
profile credentials, and `runner.toml` are preserved.

After connecting an MCP coding client, see the [Coding Workflow](CODING_WORKFLOW.md) for the
canonical `work_on_project` model bootstrap, behavioral guidance, validation, and closeout
evidence.

### Enrollment

| Command | Purpose | Notes |
| --- | --- | --- |
| `webcodex login <server-url> --code <wc_pair_...> [--project PATH]` | Log this device into a Server with a one-time code | Normal managed enrollment entry. `--project` selects the actual project, `--allowed-root` names a parent from which more projects may be added later, and `--print-mcp-config` explicitly prints sensitive ChatGPT MCP connection values. |
| `webcodex project register --config PATH <PROJECT>` | Add another project to an existing Runner | Persists that Runner's project configuration without requiring the Server to be online; follow the command output if an already-running Runner needs a reload. |
| `webcodex pairing create` | Server/admin side: create a short-lived pairing code | Needs server bootstrap/admin auth. |
| `webcodex logout <server-url> [--user USER|--all]` | Remove this device's credentials for a Server | With one saved user, the user is selected automatically. With multiple saved users, choose one with `--user USER` or explicitly choose all with `--all`; deletion still uses the existing confirmation/`--yes` flow. |

Local `login --project`, `project register`, and Desktop project selection grant
the exact canonical directory of an existing project to the saved Runner `allowed_roots`
when needed; they do not grant its parent directory or entire share. Symlinks
that require new authority must be selected by their canonical target path.
Windows UNC directories are supported; dangerous device namespaces are rejected. Restart an
already-running Runner when the command reports that a reload is required.
Model-facing registration requires preconfigured network authority even with
`allow_cwd_anywhere = true`; use a direct path without `..` components.
Creating new network projects with `create_project` remains unsupported.

On Windows, background project inventory lists registrations under `\\wsl.localhost` and
`\\wsl$` from the saved configuration. Git status and the canonical root fingerprint
are omitted to keep the distribution asleep. Explicit registration and project tasks
can start the selected distribution and check the actual path. Unregistering a
project preserves its file access grant, which can be revoked separately in Desktop.
After a Server restart, the original Project Ref can list the caller’s bound Session
history while WSL is stopped. During a Runner-first upgrade, the Runner supplies
the canonical root to older Servers so existing Sessions keep their identity.
Background root checks stop once both components support deferred inventory.

Root login also provides a foreground Runner command, with a warning that project
commands run as root. On Linux its system-service installation command includes
`--allow-root-runner`. The same login credentials are reused.


### Runner lifecycle

The Runner executable is `webcodex-runner`. Its canonical CLI lifecycle namespace
is `runner`: `webcodex runner ...` manages the `webcodex-runner` process and
service. `webcodex` and `webcodex-runner` remain separate executables.

| Command | Purpose |
| --- | --- |
| `webcodex runner init` | Generate a `runner.toml` config manually |
| `webcodex runner install` | Install, enable, and start the Runner service |
| `webcodex runner run` | Run `webcodex-runner` in the foreground. Omitting `--profile` and `--config` leaves config resolution to `webcodex-runner`. |
| `webcodex runner start` | Start a hosted background Runner or installed profile service |
| `webcodex runner stop` | Stop it |
| `webcodex runner restart` | Restart it |
| `webcodex runner status` | Check Runner lifecycle, config, and connectivity |
| `webcodex runner logs` | Read Runner logs (bounded) |
| `webcodex runner uninstall` | Remove the service unit (requires `--confirm`) |

Service commands accept `--scope user|system`. Non-root users default to user
scope; root defaults to system scope. Profiles created by `webcodex connect`
keep their detached-process behavior when `--scope` is omitted.

### Server

| Command | Purpose |
| --- | --- |
| `webcodex server init` | Initialize/update the Server env file and selected data directory (creates the bootstrap token) |
| `webcodex server install` | Install the Linux systemd `webcodex.socket` + `webcodex.service` pair; default WorkingDirectory follows selected env `WEBCODEX_DATA` |
| `webcodex server run [--env-file PATH]` | Run `webcodex-server` in the foreground (direct bind); `--env-file` passes the exact path via `WEBCODEX_ENV_FILE` |
| `webcodex server start` / `stop` | Start or stop socket activation and the Server process coherently |
| `webcodex server restart` | Restart only the Server process; keep the managed listener socket active |
| `webcodex server status` | Check authoritative socket/service state, HTTP reachability, and build revisions |
| `webcodex server logs` | Read the Server service journal |
| `webcodex server uninstall` | Stop, disable, and remove the managed socket/service pair |

#### Offline status audit cleanup

For installations with large historical runtime snapshots, stop the local Server
(including socket activation or automatic restart) and close database viewers.
Use the matching Server executable as the database owner. Confirm the absolute
path to the existing database in a private, writable directory. Desktop lists
the configured path under **Settings → Configuration and data**.

```sh
webcodex-server clean-status-audit "/absolute/path/webcodex.db"
webcodex-server clean-status-audit "/absolute/path/webcodex.db" --apply
```

The first command previews the match count and logical summary bytes saved.
Review these before running the second command. Each invocation scans the
current file. Only successful legacy HTTP status snapshots with a recognizable
WebCodex output are eligible. Invalid JSON, duplicate output fields and summaries
over 1 MiB are skipped. Only the top-level `output` is removed. Events, links,
other summary fields, MCP records and failures remain.

Allow space for a full backup beside the database and temporary SQLite files.
Before changing records, the tool creates and checks a private
`webcodex-before-audit-*.db` copy. Protect it like the original, including
its credentials. Ignore unfinished `.partial` files. Updates commit in batches
of up to 128 events. If interrupted, keep the first verified backup and preview
again before resuming. A later backup may already include earlier batches.

SQLite reuses freed pages. To shrink the file, append `--vacuum` to the
`--apply` command, either immediately or later. This rebuilds the database
when free pages exist and may need substantial additional disk space. A rebuild
failure leaves committed batches in place. Preview again to verify zero remaining
matches, then restart the Server and check audit history. The backup still
occupies disk space until moved to private storage or retired. Restoring it
reverts the entire database, including later changes. Keep the Server offline
and preserve the current database and its WAL files separately before recovery.

## Controller (CLI management tool)

webcodex controller is a CLI management tool for WSL/Linux/Unix, with command-line operations and a read-only TUI overview using the existing Server, Runner, and OpenAI Tunnel process contracts. The Server may be locally managed or remotely observed; the Runner remains local and Controller-managed; the OpenAI Tunnel is available only for a local Server.

    webcodex controller init
    webcodex controller doctor
    webcodex controller install

The default configuration is ~/.config/webcodex/controller.toml. A running Controller exposes a local Unix Socket at $XDG_RUNTIME_DIR/webcodex/controller.sock, falling back to a per-user /tmp runtime directory when XDG_RUNTIME_DIR is unavailable.

Common operations:

    webcodex controller start
    webcodex controller status
    webcodex controller restart
    webcodex controller restart server
    webcodex controller restart runner
    webcodex controller restart tunnel
    webcodex controller logs --lines 100
    webcodex controller logs -f
    webcodex controller stop
    webcodex controller uninstall --confirm

Read-only terminal overview:

    webcodex controller tui
    webcodex controller tui --config /path/to/controller.toml --service-file /path/to/controller.service --user-token-file /path/to/user-token

The overview shows Controller source and runtime state, systemd service state, Server/Runner/Tunnel state, PID and restart count, project IDs and paths, inventory synchronization and truncation, and live logs below. Status refreshes every 2 seconds and projects every 10 seconds; unavailable queries show their errors and retained data is marked stale. Project queries use the existing credential selection and online Runner checks. The TUI requires interactive stdin/stdout and an 80×24 or larger terminal. Entering or exiting it does not change Controller, service, or project state.

Tab switches project/log focus; arrows and PageUp/PageDown scroll; Space pauses/resumes automatic log scrolling; `r` refreshes status and projects; `q` or Ctrl+C exits. Logs start with 100 recent lines and retain at most 500 lines and 1 MiB; cache eviction, disconnection, and output limits are reported. Disconnections retry every 2 seconds; an older running Controller without log-follow support reports that an update is required and stops retrying. Exiting cleans up the TUI's query/log observation processes and restores the terminal.

Project management:

    webcodex controller project list
    webcodex controller project register /path/to/project
    webcodex controller project remove <project-id-or-path>

The [server] section supports mode = "local", mode = "remote", and mode = "wsl2_nat". Local mode requires env_file and the Controller starts/supervises webcodex-server. Remote mode requires url; the Controller only probes that Server, does not start a local Server, and rejects a local regular Tunnel. In local/remote modes the Runner uses the local runner.toml, whose server_url must match the Controller Server target. The Controller refuses duplicate ownership of existing local webcodex.service, webcodex.socket, or webcodex-runner.service instances.

In all three modes, the Controller daemon uses a user API credential to observe the configured Runner immediately after startup and every 10 seconds thereafter. Each query has a 3-second timeout and a 1 MiB response limit. The Runner is `starting` before its first observation, `ready` when the Server confirms it online, `running_offline` when explicitly reported non-online while its process survives, and `running_unverified` when credentials, access, visibility or the query fail. Failures immediately revoke previous online evidence; observations also expire after 30 seconds. Observation never blocks IPC, triggers a restart or rediscovers the WSL gateway. Stopping or replacing the Runner clears old observations.

TUI, `status` and online `doctor` share the daemon's state. Runner snapshots include optional `observed_at` and `observation_error`; text and TUI views also show the observation time and error category. `doctor` distinguishes configuration checks from runtime status; an unavailable daemon leaves Runner online status unknown. Project commands still perform their own online checks and never use the display cache as execution authority.

`wsl2_nat` is exclusively for a Runner inside WSL2 NAT connecting automatically to its Windows Desktop Server. Other VM/network topologies are outside its support contract. Configure the Controller as follows:

```toml
[server]
mode = "wsl2_nat"
interface = "eth0" # Optional; defaults to eth0
scheme = "http"   # Optional; defaults to http
port = 8080       # Required

[runner]
enabled = true
config = "/home/user/.config/webcodex/clients/wsl2-runner/runner.toml"
# Optional user API credential; omitted values use automatic selection
# user_token_file = "/home/user/.config/webcodex/webcodex-user-token"

[tunnel]
enabled = false
```

The mode fixes address discovery to the selected interface's IPv4 main-table default gateway, read through Rust Netlink. Omitted interface/scheme values default to `eth0`/`http`; explicit empty or invalid values fail validation. `server.url` and `server.env_file` are forbidden. The Windows Desktop Server must accept connections on the WSL NAT interface, with firewall access restricted to trusted WSL sources. The Runner must already be enrolled on that Server; discovering an address does not establish Server identity or migrate credentials. HTTP requires a trusted host/WSL private link; HTTPS retains certificate verification. Use WebSocket (default), polling, or auto without a QUIC section; fixed QUIC endpoints are rejected.

Discovery and probing run only before a new Runner startup attempt. Missing routes or an unavailable Desktop Server leave the Controller IPC available with `waiting_for_desktop_server` / `waiting_for_server`, using cancellable backoff capped at 30 seconds without consuming the child-crash restart budget. Each actual Runner restart discovers again. A live Runner never triggers route polling, automatic rebinding or a network-driven restart; use `controller restart runner` explicitly after a NAT address change. Authentication/registration failures stop automatic recovery and report `runner_auth_failed`. This mode cannot restart the Windows Server or manage its Tunnel.

The Controller starts the Runner with `webcodex-runner --config PATH --server-url URL --stop-on-stdin-eof`. The standalone Runner's `--server-url` has the same meaning and validation as `runner.toml`'s `server_url`, with CLI precedence for that process, including hot reload. An invalid explicit value fails without falling back. The configuration file, identity, credentials, project registry and policies are preserved. Controller-managed gateway requests bypass proxies through child-local proxy exclusions; global environment variables are unchanged.

`status --json` reports the current target, generation, binding, sampling time and discovery/probe errors in `wsl2_nat_target`. `doctor --json` uses the active snapshot when the Controller is online; offline discovery is marked `candidate`. Reachability, including HTTP 401/403, never proves Runner authentication. Runner online status is maintained by the authenticated observations described above.

`controller install` installs a user service at `~/.config/systemd/user/webcodex-controller.service` by default and manages it through `systemctl --user`. `status` prefers the live Controller Unix Socket and also reports service state; if the socket is unavailable it still reports the installed service. `logs` prefers the Controller's bounded in-memory component logs and falls back to the user journal. Add `-f` or `--follow` to print the recent tail and keep reading new logs until Ctrl+C; `--lines N` controls the initial tail. If an in-memory follower disconnects or falls behind, it reports an error; rerun the command to read the latest logs. `stop` automatically handles a foreground Controller or installed service. A component-less `restart` prefers an installed service and otherwise restarts the foreground runtime; `restart server|runner|tunnel` always uses Controller IPC. `uninstall --confirm` removes only the Controller unit and preserves controller.toml and controller.env.

All `controller project` commands require `runner.enabled=true` and the configured Runner to be online and visible through the Server. In local/remote modes the Controller daemon itself need not be running. In `wsl2_nat` mode the daemon must be running with an active target matching the current configuration. Project operations use that pinned endpoint and check its generation before each request; an unavailable Controller, unresolved target or changed generation fails explicitly. Offline, inaccessible, or unsupported targets fail explicitly; there is no local registry fallback or automatic Runner start.

Credential precedence for project commands and TUI is: CLI `--user-token-file PATH` → `runner.user_token_file` in `controller.toml` → default connection discovery. Discovery matches the original Server URL and Runner ID, preferring the connection containing the configured Runner file. Only zero matches permit a fallback to `webcodex-user-token` beside the Runner configuration path in use; this is not a recursive scan and requires no `server.toml`. Ambiguous connections, an unusable selected connection credential or an invalid explicit file fail without further fallback. Runner transport and Tunnel credentials are not substitutes. The daemon uses the same rules without a CLI credential override; supplying a credential only to TUI does not configure the daemon. Each observation rereads the credential file to support rotation at the same path; changing Controller configuration requires a Controller restart.

In `wsl2_nat` mode default credentials remain bound to the original Runner configuration and enrolled Server connection; the discovered gateway is never used to guess a new credential directory.

When a Runner has more than 100 projects, remove by the full project ID returned by the Server (for example `agent:runner-a:demo`); this uses an exact Server-side inventory filter. Short IDs and paths require an untruncated inventory to reject ambiguous targets safely.

`project list` calls `list_projects` for the configured Runner and reports inventory synchronization and truncation (up to 100 results). `project register PATH` uses the existing online resolve-or-register API within the Runner's current allowed roots; it does not extend `[policy].allowed_roots`. `project remove ID-OR-PATH` resolves a unique project in a complete inventory and calls `unregister_project` with its revision. It unregisters the project without deleting workspace files, shrinking allowed roots, or stopping the Runner. Changes take effect online without a Runner restart. Revision conflicts fail; lost mutation responses are reported as uncertain and are never automatically retried or repaired by deleting local files. With `--json`, successful API output is written to stdout and command failures are JSON on stderr with a nonzero exit status.

On Windows, `server init`, foreground `server run`, and explicit `share` are supported. The managed service lifecycle (`install`, `start`, `stop`, `restart`, `logs`, `uninstall`) remains Linux-only.

`webcodex server install --service-file /path/name.service` derives the sibling
`/path/name.socket`. Use the same `--service-file` on `start`, `stop`, `restart`,
`status`, `logs`, and `uninstall` to manage or inspect that custom pair; omitting
it targets the default `webcodex.service` / `webcodex.socket` pair.

For Runner config terminology, `project_registry_dir` is the directory of Project registry TOML files, not a workspace root. `[policy].allowed_roots` bounds which filesystem paths may be registered; a Project record names the actual workspace.

### Operations (read-only operator checks)

| Command | Purpose |
| --- | --- |
| `webcodex ops status` | Summarize runtime, tools, Jobs, Runners, and Projects |
| `webcodex ops runners` | Compact Runner fleet status |
| `webcodex ops runner --client-id <id>` | Exact read-only Runner registration/build status |
| `webcodex ops projects` | Project inventory and smoke suitability |
| `webcodex ops smoke-preflight --project <id>` | Preflight one project for a deploy smoke |

`ops` commands are read-only. They accept `--server-url`, `--token-file`,
`--env-file`, `--token`, `--json`, and `--strict`. Prefer `--token-file` for
operator use; `--token` can leak into shell history or process lists. `--strict`
makes a FAIL report exit with status 2.

### Review and runtime activity

The legacy `webcodex task` namespace has been removed with the separate Connector Task/Result/Approval lifecycle. Local `webcodex run` prints the Runtime Console URL (`/runtime`). Runtime review uses the canonical Workflow Session, Job, Git/diff, `read_workspace_changes`, and `finish_coding_task` paths rather than a host-side result accept/reject queue.

### Credentials and accounts

Admin user/token operations are Server-API-backed. `auth status` reads local
device connection state, while the `create-local` commands generate credentials
locally and register only their hashes with the Server.

| Command | Purpose | Notes |
| --- | --- | --- |
| `webcodex auth status` | Show which servers this device is logged in to | Read-only; supports `--dir` and `--json`. |
| `webcodex users create` | Create a user; `--issue-credential` returns a one-time account credential | Server/admin side; uses `--server-url`. |
| `webcodex users list` | List users | |
| `webcodex tokens create-local` | Locally generate a `wc_pat_*` personal API token and register its hash | Uses `--server-url`, `--username`, and an account credential. |
| `webcodex tokens create` | Admin: create a PAT server-side | Uses `--server-url`. |
| `webcodex tokens generate` | Offline token material generation | Does **not** register with any Server. |
| `webcodex tokens list` / `revoke` / `register-hash` | List or revoke PATs; register an externally computed hash | Admin side; uses `--server-url`. |
| `webcodex runner-tokens create-local` | Locally generate a `wc_agent_*` Runner token and register its hash | Uses `--server-url` and binds to `--client-id`. |
| `webcodex runner-tokens create` / `list` / `revoke` / `register-hash` | Admin variants | |

All Server-targeting credential commands use the canonical `--server-url` spelling.
Local `tokens create-local` / `runner-tokens create-local` use `--username` plus an
account credential; admin token management uses the same plural namespaces.

### Advanced and compatibility commands

These commands cover unusual setups; the recommended paths above are the
normal entry points.

| Command | Purpose | Notes |
| --- | --- | --- |
| `webcodex pairing create` | Server/admin side: create a short-lived pairing code | Needs server bootstrap/admin auth. |
| `webcodex tokens generate` | Offline token material generation | Registers nothing; pair the output with `tokens register-hash` if the hash must be registered server-side. |
| `webcodex tokens register-hash` | Admin: register an externally computed PAT hash | Uses `--server-url`; for offline-generated material. |
| `webcodex runner-tokens register-hash` | Admin: register an externally computed Runner-token hash | Uses `--server-url`; for offline-generated material. |

## Terminology

- **Server** — authenticates callers, stores shared runtime state, and routes work.
- **Runner** — runs repository work on the machine that owns the code.
- **Project** — one repository/workspace registered by a Runner.
- **Job** — a command or validation that continues after the initiating call returns.
- **Workflow Session** — bounded coding evidence/continuity used by the runtime. Ordinary users normally do not manage its internal protocol fields.

Some compatibility-facing names still contain `agent`, notably `wc_agent_*` and `agent:<client_id>:<project_id>`. They refer to Runner-era compatibility, not the separate Durable Agent domain. Other process/protocol identifiers remain internal. New prose should say **Runner** unless it is quoting one of those public names.

## Credentials: which token do I need?

WebCodex separates bootstrap administration, account onboarding, runtime API
access, and Runner connectivity. Do not reuse one credential across surfaces.
The full model is in [AUTH_MODEL.md](AUTH_MODEL.md); the table below is the
quick answer.

| Credential | Prefix | Created by | Used for | Do not use for |
| --- | --- | --- | --- | --- |
| Server bootstrap token | (env `WEBCODEX_TOKEN`) | `webcodex server init` | server/admin setup, user creation, pairing | MCP, Runner, daily use |
| Shared key | `wck_...` | `webcodex connect` (generated once) | hosted shared-key MCP + Runner | production IAM |
| Project Credential | (private file) | `webcodex setup` | one ProjectGrant's ordinary runtime API/MCP access | other ProjectGrants, admin, Runner transport |
| Account credential | `wc_acct_...` | `webcodex users create --issue-credential` | local token creation | MCP, Runner |
| Personal API token (PAT) | `wc_pat_...` | `webcodex tokens create-local` | MCP, REST API | Runner connectivity |
| Runner token | `wc_agent_...` | `webcodex runner-tokens create-local` | `webcodex-runner` transport only | MCP, REST |
| OAuth access token | `wc_oat_...` | OAuth2 authorization flow | MCP when OAuth is enabled | — |

### Practical credential rules

- Normal managed setup: `webcodex login` creates the local user/API and Runner credentials; use the paths and MCP values it reports.
- Existing shared-key Server: use the operator-provided `wck_...` with `webcodex connect`.
- Project-first/manual setup: keep the Project Credential in its protected project state; do not reuse it as a general user/admin token.
- Keep `WEBCODEX_TOKEN` on the Server. It is not an MCP or Runner credential.
- `wc_agent_*` is a Runner transport token only; `wc_pat_*` is the normal managed user API token.
- Prefer `--token-file` and never paste whole configuration files into chat.
- OAuth clients should follow the OAuth flow rather than manually copying access tokens. See [Authentication](AUTH_MODEL.md#oauth2) and [MCP](MCP.md#oauth2).

## Common examples

Full everyday use: first follow the [Full Setup guide](PERSONAL_SETUP.md) to start a regular Server, then enroll the project machine and start its Runner:

```bash
webcodex login https://your-server.example --code <wc_pair_...> \
  --allowed-root "$HOME/git" \
  --project "$HOME/git/my-repo" \
  --print-mcp-config
webcodex runner run --config <login-reported-runner-config>
```

To try one repository temporarily:

```bash
cd /path/to/your/repository
webcodex share
```

Local/manual project-bound workflow (advanced/diagnostic):

```bash
webcodex setup
webcodex doctor
webcodex run          # keep this terminal open; output points to /runtime
webcodex status       # in another terminal
```

Existing hosted Server:

```bash
webcodex connect https://your-server.example
webcodex runner status --profile <profile>
webcodex runner logs --profile <profile> --lines 100
```

Managed enrollment:

```bash
webcodex login https://your-server.example --code <wc_pair_...> \
  --allowed-root "$HOME/git"
webcodex runner install --scope user --config <login-reported-runner-config>
webcodex runner status --scope user --config <login-reported-runner-config>
webcodex ops status --server-url https://your-server.example \
  --token-file <login-reported-webcodex-user-token> --strict
```

## Proxy and network

CLI requests follow the standard proxy environment by default
(`HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY`). Use
`--proxy http://HOST:PORT` to override for one invocation, or
`--no-system-proxy` to ignore proxy environment and connect directly. These
flags affect only the CLI's own HTTP requests; `webcodex connect` does not
persist or inject them into the Runner configuration.

### Offline Tunnel diagnostics

`webcodex environment tunnel-diagnose primary --environment-dir /absolute/environment --json`
reads the selected catalog and private binding without creating an Environment or starting services.
It reports saved owner state and allowlisted failure codes, both readiness checks, and whether
the heartbeat is missing/invalid, stale, from another configuration revision or owner PID.
Catalog-only configurations report `owner_unverified`; saved state is historical evidence,
not proof of current readiness. Managed Linux/macOS owners must match the manager's current
PID. Other managers currently fail closed when an exact PID cannot be verified.
`tunnel_restart_uncertain` requires reconciling prior effects; diagnostics never clear a
restart fence or replay a write. Readiness schema v1 gains optional `state` and `diagnostic`
metadata; older files remain readable, with unavailable state omitted.

### Standalone OpenAI Tunnel after a macOS upgrade

Retry `webcodex server tunnel --provider openai --env-file <env> --json` with the original
Tunnel ID, local endpoint and credentials. For `tunnel_restart_uncertain`, check the optional
`recovery_detail` and `next_action` fields.

- `tunnel_owner_active` means ownership may still be held. Stop only a confirmed Tunnel through its normal lifecycle.
- `tunnel_owner_reboot_required` means the v3 marker lacks a process start time. This attempt recorded the current boot session on that marker. Wait for the PID to clear or reboot this Mac **after this observation**, then repeat the command. A different boot proves the old process exited even if the PID was reused. The same binding and valid receipts are still required.
- `tunnel_owner_unverifiable` means boot evidence is unavailable or invalid. Wait for natural exit and retry. Never kill an unfamiliar process by PID.

Keep the marker, lock and receipt journal intact. Reconcile uncertain effects separately without replaying them. Standalone recovery needs no Environment or Profile.

### Guarded Tunnel recovery

`webcodex environment recover-tunnel primary --environment-dir /absolute/environment --json`
is diagnostic by default. It reports the exact run, profile revision, Environment identity,
and the existing owner/standalone service observations. It never stops a running service.
After reconciling prior effects and stopping the owner using its existing service lifecycle,
apply the **observed** identifiers:

```
webcodex environment recover-tunnel primary --environment-dir /absolute/environment \
  --apply --accept-uncertain-effects --expected-environment-id ENVIRONMENT_ID \
  --expected-revision REVISION --expected-run-id RUN_ID
```

Apply retains the Environment lock, validates the private binding and exact owner, and takes
an identity-wide lock shared by embedded and standalone Tunnel clients. A live or reused
owner PID, unknown ownership, competing standalone service, changed profile, or changed run
fails closed. Only the exact old marker is atomically archived with its original bytes.
The existing service manager starts the stopped owner, and completion requires fresh
PID/revision-matched Tunnel and local MCP readiness. Failure retains the archive and reports
a next action; repeating the same stale request cannot archive a new run or replay a write.
Starting a Server uses its ordinary lifecycle and loads its saved profiles; no other profile's
fence or configuration is modified. There is no temporary launchctl job or parallel supervisor.

Automatic recovery currently supports Unix user-managed OpenAI Tunnel owners in a complete
Environment, using the same per-user state directory as their runtime. Catalog-only setups
are diagnostic only. New runs write a version 2 marker with PID and opaque run ID; older
binaries still see the existing `.active` latch and cannot overwrite it. Version 1 markers
are preserved and reported as `tunnel_legacy_owner_unverifiable`: they contain no owner
identity, so even risk acknowledgment cannot prove that no old executor remains alive.
They require separate operator reconciliation; this command does not silently migrate or
remove them. No credential or public execution scope is added.
