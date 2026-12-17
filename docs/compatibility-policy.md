# Compatibility policy for the v0.5 transition

Status: development policy, checked against the published
[v0.4.6 release](https://github.com/yyjeqhc/webcodex/releases/tag/v0.4.6) on
2026-10-06. v0.4.6 resolves to
`5072608fe74b2bfa6e8f208515c04242f475582f`; the audit baseline on main was
`25af63a90ab16582e53671e481c3d3796f50b4ce`. This document does not announce a
v0.5 release or claim native upgrade acceptance.

## Rule and support boundary

Retain compatibility for supported installation/data formats, persisted identities,
credentials, and named active protocol consumers. Publication of an internal API
does not by itself require indefinite compatibility: a retired execution route,
tool name, output field, or experimental setting needs a concrete current consumer
to justify a parallel implementation. Remove obsolete paths and their dedicated
fixtures together, preserving surviving authority, recovery, and data-integrity
coverage. State intentional surface changes in upgrade notes; MCP clients refresh
`tools/list` and their cached schemas instead of relying on compatibility aliases.

This rule does not preserve every old model tool name. v0.5 intentionally changes
the model/API surface: clients refresh the advertised MCP schema and use the new
canonical tools. Retired tool names and App resource versions fail closed
except for the following narrow MCP input compatibility case.

[ChatGPT sessions with cached diagnostic names](https://github.com/yyjeqhc/webcodex/pull/1506)
can send `runtime_status` or `tool_manifest` after a schema refresh becomes
unavailable within a session. Adaptive MCP accepts these two spellings for
direct calls and exact manifest lookups from any client on that surface.
It resolves them to `get_runtime_status` and `read_tool_manifest` before
the usual admission and validation checks. Discovery, CLI and gateway targets
remain canonical. Revisit this exception when affected clients refresh their
tool inventory within the session.

Persisted installation identity, credentials, saved history, Runner wire
contracts, and negotiated Desktop management contracts are separate concerns.
See [the API transition](implementation/v05-tool-surface.md) and
[Desktop/Runtime compatibility](DESKTOP_RUNTIME_COMPATIBILITY.md).

A package version or Git revision is not a protocol generation. Keep declared
management ranges, Runner capabilities, and dated MCP protocol negotiation.
A supported older Runner missing a new capability must not receive an unsupported
operation, nor lose unrelated supported operations merely because its build differs.

## Internal execution interfaces

Ordinary execution enters the ToolRuntime kernel through MCP or authenticated
`/api/tools/call`. The unused `/api/shell/run`, `/api/shell/file`, `/api/shell/job`,
and `/api/shell/jobs/{status,log,stop,list}` REST entrypoints are removed, including
their HTTP-only request/response DTOs. Current repository clients have no production
caller of these routes. Their presence in v0.4.6 is not a reason to retain a second
execution path or add redirects. Clients using them must select current canonical
tools; this is an intentional breaking API change on the v0.5 development line.

This retirement does not change `/api/shell/agent/*`: Runner registration, polling,
results, Job updates, and persistent-shell results remain supported transport.
Shared Registry execution primitives and WS/QUIC sessions remain intact. Existing
Jobs retain their identity, cancellation, recovery, and uncertain-effect semantics;
clients observe existing Jobs instead of redispatching work. No persisted Job,
Session, Project ownership, user, credential, or installation data is migrated or
deleted. Mixed-version Runner admission continues to use negotiated capabilities.

## The actual stable upgrade sources

**v0.4.6 already contains Environment and remains a direct v0.5 upgrade source.**
Its schema-1 records, service ownership, update receipts, and Tunnel configuration
are published data contracts. v0.5 directly upgrades an existing v0.4.6-or-newer
Environment and reuses its selected owner, service scope, Runtime paths,
Runner/Project identities, private credential bindings, and recovery records.

Pre-Environment Linux installations still use v0.4.6 for their historical service
handoff. Official Windows v0.4.3 Desktop installations can instead upgrade directly
through v0.5 Desktop's saved-runtime environment migration (**requires Windows
real-machine acceptance**). Ordinary Desktop `setup.exe` replaces programs; it does
not invoke the unified package classifier or itself migrate data. Before importing,
Desktop must own the saved Runner process and observe its complete connected
project inventory (and own the local Server when present).

The published v0.4.6 Windows v0.4.3 classifier was defective: it compared the full
40-character source SHA against the official binaries' 12-character
`b96a59a712ca`. The v0.5 development line restores `Legacy` recognition for exactly
that short SHA or `b96a59a712ca5355ad8609cd861cd0c7acb9f99e`, retaining version,
clean-build, official Windows target/architecture, absent Environment format,
matching-component, owner and digest checks. Unified package transactions still
require a source manifest published as a GitHub Release asset; a local development
build does not satisfy that provenance requirement. See [issue #1394](https://github.com/yyjeqhc/webcodex/issues/1394).

Runner profiles that depend on retired `agent.toml` / `projects.d` discovery or the
`projects_dir` field are rejected before Desktop startup/import effects with
`legacy_runner_layout_unsupported`. Keep a full backup, restore the previous working
Runtime and explicitly reconcile the saved config and `project_registry_dir` with
the original Runner/Project identities before retrying. No automatic rename,
conversion or fallback is performed. Explicit saved config paths (including
`agent.toml`) and explicit `project_registry_dir` paths (including `projects.d`)
remain usable; removing discovery does not invalidate those bindings.

The following code is retained for concrete consumers:

| Surface | Published/current consumer and reason to retain |
|---|---|
| `crates/webcodex-environment/src/types/setup_wire.rs` | v0.4.6 writes `create/join/user_create/user_join` and may omit `service_scope` or `runner`. Scope/mode conflict checks prevent a user service from being interpreted as a system service. |
| Environment storage, migration journals, upgrade receipts and rollback | Preserve the original target, owner, credentials, data format, and uncertain-effect recovery across an upgrade. A missing optional new field is not a reason to reset an installation. |
| `upgrade/windows_package.rs` | The current Windows installer owns `Fresh`, `Legacy`, `Unconfigured`, and `Environment` classification. Official v0.4.3 `Legacy` and `Unconfigured` share sealed package receipts, backups and rollback; classification grants no service or data-migration authority. |
| Desktop schema-1 state, backup recovery and saved Runner identity recovery | These readers preserve v0.4.3 Desktop state as well as v0.4.6; losing them can discard saved projects or associate an old local Runtime with a different Runner. |
| Desktop `secrets/tunnel-config.json` and its singleton-to-profile conversion | Both the schema-2 profile catalog and the older singleton reader shipped in v0.4.6. Non-persistent runtimes still use this store. |
| Environment `tunnel.json` and private per-profile `webcodex.env` | v0.4.6 records contain `profile_id/installed/started` without `host_mode`. Missing owner mode must remain standalone, not silently become embedded. |
| Workflow Session snapshots and historical context-revision decoding | Stable retained history has an actual disk consumer. Tool renames do not authorize rewriting Sessions, Jobs, replay IDs, or audit history. |
| Update metadata absence and unsupported-format handling | A release or development build without verified installer metadata must not be treated as a safe automatic installation candidate. |
| Retired-config rejection and sensitive-path exclusions | Reject retired authority/registry settings before use; do not silently select a different default. Old secret/config paths stay protected even when discovery is retired. |
| MCP dated revisions and Runner/management protocol checks | These serve external Hosts and independently upgraded components. Their lifecycle follows observed protocol consumers, not the v0.5 package number. |
| `ActionAudit`, `ActionSession`, `ActionEvent` | Current tool audit and history infrastructure. The removed GPT Actions HTTP adapter does not make this domain obsolete. |

The scope decoder and default-value coverage are in
[`types/setup_wire.rs`](../crates/webcodex-environment/src/types/setup_wire.rs).
The Windows classifications and package transaction are in
[`upgrade/windows_package.rs`](../crates/webcodex-environment/src/upgrade/windows_package.rs).
The current installer calls are in
[`build_windows_unified_bootstrap.py`](../scripts/build_windows_unified_bootstrap.py).

## Native Tunnel replacement

v0.5 uses the native Rust Tunnel implementation. Replacing the external client's
execution/downloader/doctor path does not retire the stable configuration and
service ownership that previously launched it. The external implementation was
already removed by [#914](https://github.com/yyjeqhc/webcodex/pull/914); keeping
`standalone` means a separately managed native `webcodex-tunnel` lifecycle,
not retaining the official external `tunnel-client` implementation.

For existing profiles:

1. Keep the original profile ID, Tunnel ID, private credentials and owner.
   An upgrade does not implicitly move a standalone profile into the Server.
2. In persistent mode, EnvironmentStore owns the canonical catalog. The historical
   Desktop catalog acts as a profile/Tunnel identity conflict check; it must not
   overwrite a canonical key that has been rotated independently.
3. Treat catalog disagreement as a reconciliation problem. Do not delete the
   historical file, choose an arbitrary matching profile, or clear an uncertain
   execution marker to make startup succeed.
4. Switch an existing profile to embedded only through the explicit owner-change
   flow after the previous owner is cleanly stopped and its standalone service
   uninstalled. Windows system-service ownership transfer remains unsupported.

See [Server-owned Tunnels](architecture/server-owned-tunnels.md) for exact
configuration, proxy, owner-transfer, readiness, drain and uncertainty contracts.

### A saved-only v0.4.6 Desktop profile needs explicit reconciliation

In v0.4.6, saving a Desktop profile can precede its successful Environment
configuration. A legitimate older Desktop catalog can therefore contain a profile
missing from `tunnel.json`. Current persistent-mode Desktop reports
`tunnel_catalog_conflict` for that mismatch. The conflict check is
intentional; it is not proof that the old file is disposable or that credentials
should be copied automatically.

The existing CLI can configure the missing profile in the **same** Environment
using its **original** profile ID and Tunnel credentials:

```text
webcodex environment configure-tunnel ORIGINAL_PROFILE \
  --environment-dir ORIGINAL_ENVIRONMENT \
  --host standalone \
  --credentials-file PROTECTED_CREDENTIALS_JSON
```

Use a private JSON containing `tunnel_id` and `api_key`, or the command's hidden
input. Never put the API key in arguments or logs. This command installs and
starts the standalone service; it is **not a save-only import**. Run it only
when that lifecycle action is intended. Existing conflicting bindings are
rejected, not overwritten. A profile must use its original identity to satisfy
the Desktop conflict check; choosing a new profile name leaves the old mismatch.
Reconcile every missing profile by its original ID before expecting the complete
Desktop catalog to become available again.

Choosing `--host embedded` instead is an explicit new owner decision, with its
own platform and lifecycle preconditions. It is not a universal migration
shortcut. A dedicated save-only reconciliation flow is not implemented here.

## Removed unreleased compatibility

The old `read_pdf_chunk` App-only tool was introduced in
[#902](https://github.com/yyjeqhc/webcodex/pull/902) and superseded by
`read_app_artifact_chunk` in
[#904](https://github.com/yyjeqhc/webcodex/pull/904), on unreleased main. It is absent
from the v0.4.6 source tag. Current PDF, DOCX and spreadsheet App code all calls
the generic reader, so the old registry entry, parser variant, dispatch path,
PDF-only implementation and projection branches are removed together.

Keep the generic reader's exact grant, Project/path/size/SHA binding, bounded
range reads, stale-content rejection, and App-only admission. The Work Result
PDF metadata path (`work_result_files` / `webcodex/pdfChunk`) remains a current consumer;
its similar name does not make it part of the retired tool.

Earlier completed removals are recorded in
[v0.5 pruning](implementation/v05-pruning.md): historical model aliases, App URI
aliases, old authority-setting translation, obsolete startup discovery, and
the GPT Actions/OpenAPI adapter. Do not recreate them to accommodate a stale
cached Host schema. Reopen the reader or reconnect/refresh the MCP schema.

## Future removal criteria

The v0.5 boundary distinguishes installation paths: v0.4.6 remains the bridge for
pre-Environment Linux service handoff; official Windows v0.4.3 retains exact package
recognition and Desktop environment migration. Do not remove that recognition on
the assumption that the defective v0.4.6 classifier provides a usable bridge.
Before retiring it, name a published, verified state-preserving replacement and
complete Windows acceptance for identities, history, ownership and recovery.

Future support-floor changes should likewise name a published bridge before
removing readers or migrations. Current `Fresh/Legacy/Unconfigured/Environment` Windows
transactions, sealed receipts, owner/path checks and rollback remain installation
infrastructure rather than legacy-version support.
- Keep reject-before-use guards where silently ignoring old settings could
  change authority, execution target, registry selection, or retained data.
- Retire a dated MCP protocol only after identifying its actual remaining Host
  consumers and making a separate protocol-support decision.

Validate the smallest changed public boundary and use native upgrade acceptance
when changing installer, service, ACL, process-owner or credential behavior.
A parser unit test or Linux check cannot establish successful Windows/macOS
installation, reboot recovery, or a live Host schema refresh.
