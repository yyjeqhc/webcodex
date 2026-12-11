#![recursion_limit = "512"]

use crate::route_metadata::RouteId;
use salvo::cors::Cors;
use salvo::prelude::*;
#[cfg(test)]
use std::path::PathBuf;
use std::sync::Arc;
use tracing_subscriber::EnvFilter;
#[cfg(test)]
use uuid::Uuid;

mod action_audit;
mod action_audit_sessions;
mod admin_http;
mod admin_project_lifecycle;
#[cfg(test)]
mod agent_continuation_tests;
mod agent_wake;
mod goal_wake_recovery;
mod audit_http;
mod auth;
mod client_window;
mod config;
mod project_quality_policy;

mod console_web;
mod db;
pub(crate) use webcodex_core::job_observation;
mod job_receipts;
mod job_terminal_attention;
mod json_digest;
mod json_measurement;
mod management_http;
mod mcp;
mod mcp_gateway;
mod mcp_host;
mod model_surface;
mod model_workflow;
pub(crate) use webcodex_store::models;
mod cloudflare_host;
mod cloudflare_ingress;
mod oauth_http;
mod public_ingress_auth;
pub use cloudflare_host::run_cloudflare_tunnel_with_stop;
pub use project_entry::cloudflare_transport::prepare_user_cloudflare_component;

mod pairing_http;
mod plugin_gateway;
mod project_entry;
mod projects;
mod route_metadata;
mod runner_http;
mod runner_quic;
mod runner_session;
mod runner_tokens_http;
mod runner_ws;
mod runtime_console_http;
mod runtime_http;
mod upgrade_http;
mod upgrade_maintenance_store;
pub(crate) use webcodex_store::ServerInstanceGuard;
mod server_listener;
mod server_shutdown;
mod server_tunnels;
mod ssh_resource_gateway;
mod startup;
#[cfg(test)]
mod test_support;
mod tool_request_trace;
mod tool_runtime;
mod users_http;
mod workspace_activity_store;

#[cfg(test)]
pub(crate) use webcodex_admin as admin_cli;
pub(crate) use webcodex_build_info as build_info;
pub(crate) use webcodex_core::{
    apply_edits_shared, apply_patch_shared, artifact_policy, lsp_bridge, runner_protocol,
    sensitive_paths,
};
pub(crate) use webcodex_runner_config as runner_config;
pub(crate) use webcodex_workspace::project_overview;
#[cfg(all(test, feature = "workspace-checkpoints"))]
pub(crate) use webcodex_workspace::workspace_checkpoint;

pub(crate) use auth::{get_db, json_error, AuthMiddleware};
pub(crate) use config::load_startup_env_files;
#[cfg(test)]
pub(crate) use config::parse_env_file_line;
pub use config::Config;
pub use config::OAuth2Config;
pub use db::{Database, RotateResult};

pub(crate) use runner_http::RunnerRegistry;
pub use startup::{
    is_project_command, run_project_command, run_regular_server_tunnel, CliCommandOutput,
    RegularServerTunnelOptions,
};
pub async fn run_regular_server_tunnel_with_stop(
    options: RegularServerTunnelOptions,
    stop: impl std::future::Future<Output = ()>,
) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let mut service_log = webcodex_environment::service::ServiceLogGuard::from_managed_env(
        webcodex_environment::service::Component::Tunnel,
    )?;
    let result = startup::run_regular_server_tunnel_with_stop(options, stop).await;
    #[cfg(target_os = "macos")]
    if result.is_ok() {
        if let Some(log) = service_log.as_mut() {
            log.stopped()?;
        }
    }
    result
}
pub use webcodex_store::models::{ActionEventRecord, ActionSessionRecord};

#[handler]
async fn healthz(res: &mut Response) {
    res.status_code(StatusCode::OK);
}

// ============================================================================
// Main
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerBinaryAction {
    Run {
        stop_on_stdin_eof: bool,
        env_file: Option<std::path::PathBuf>,
    },
    Exit {
        code: i32,
        stdout: String,
        stderr: String,
    },
}

pub fn server_binary_action<I, S>(args: I) -> ServerBinaryAction
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let args: Vec<String> = args
        .into_iter()
        .map(|arg| arg.as_ref().to_string())
        .collect();
    match args.as_slice() {
        [] => ServerBinaryAction::Run {
            stop_on_stdin_eof: false,
            env_file: None,
        },
        [arg] if arg == "--stop-on-stdin-eof" => ServerBinaryAction::Run {
            stop_on_stdin_eof: true,
            env_file: None,
        },
        [flag, path] if flag == "--env-file" && !path.is_empty() && !path.starts_with('-') => ServerBinaryAction::Run {
            stop_on_stdin_eof: false,
            env_file: Some(path.into()),
        },
        [flag, path, parent] | [parent, flag, path]
            if flag == "--env-file" && parent == "--stop-on-stdin-eof"
                && !path.is_empty() && !path.starts_with('-') => ServerBinaryAction::Run {
            stop_on_stdin_eof: true,
            env_file: Some(path.into()),
        },
        [arg] if matches!(arg.as_str(), "--help" | "-h") => ServerBinaryAction::Exit {
            code: 0,
            stdout: "Usage: webcodex-server [OPTIONS]\n\nRun the WebCodex server runtime.\n\nOptions:\n      --env-file PATH     Load the selected private Server environment\n      --stop-on-stdin-eof  Stop when the invoking parent closes stdin\n  -h, --help               Print help and exit\n  -V, --version            Print version and exit\n".to_string(),
            stderr: String::new(),
        },
        [arg] if arg == "--build-info-json" => ServerBinaryAction::Exit {
            code: 0, stdout: build_info::build_info_json("webcodex-server"), stderr: String::new(),
        },
        [arg] if matches!(arg.as_str(), "--version" | "-V") => ServerBinaryAction::Exit {
            code: 0,
            stdout: build_info::version_output("webcodex-server"),
            stderr: String::new(),
        },
        _ => ServerBinaryAction::Exit {
            code: 2,
            stdout: String::new(),
            stderr: format!(
                "unknown argument(s): {}\nRun `webcodex-server --help` for usage.\n",
                args.join(" ")
            ),
        },
    }
}

/// Whole-service HTTP request timeout (defense in depth). Must stay above the
/// MCP dispatch hard bound (150s) plus response-write margin so the inner,
/// better-reported timeouts always fire first.
const REQUEST_HARD_TIMEOUT_SECS: u64 = 300;

/// Low-frequency cadence for the runtime stale-auth sweep. `Database::open`
/// purges expired/revoked/used auth material once at startup; this sweep keeps
/// a long-running Server from accumulating dead rows between restarts. Each
/// sweep deletes at most [`AUTH_PURGE_SWEEP_BATCH_PER_TABLE`] rows per table,
/// so a backlog shrinks over consecutive sweeps with bounded writer-lock time.
const AUTH_PURGE_SWEEP_INTERVAL_SECS: u64 = 6 * 60 * 60;
/// Per-table delete bound for one stale-auth sweep (see
/// `Database::purge_stale_auth_rows_batch`).
const AUTH_PURGE_SWEEP_BATCH_PER_TABLE: i64 = 200;

/// A finite request may legitimately consume the full HTTP hard timeout. Give
/// its response and connection teardown an additional bounded window before
/// Salvo escalates graceful shutdown to a forcible connection stop.
const SERVER_GRACEFUL_RESPONSE_MARGIN_SECS: u64 = 15;

/// Application-owned graceful Server drain deadline. This is deliberately
/// derived from the maximum finite HTTP request lifetime instead of being an
/// independent operational magic number.
pub const SERVER_GRACEFUL_SHUTDOWN_TIMEOUT_SECS: u64 =
    REQUEST_HARD_TIMEOUT_SECS + SERVER_GRACEFUL_RESPONSE_MARGIN_SECS;

/// systemd must outlive the application's own graceful/forced stop lifecycle
/// so PID 1 does not SIGKILL the Server before WebCodex's bounded deadline.
const SERVER_SYSTEMD_STOP_MARGIN_SECS: u64 = 15;
pub const SERVER_SYSTEMD_TIMEOUT_STOP_SECS: u64 =
    SERVER_GRACEFUL_SHUTDOWN_TIMEOUT_SECS + SERVER_SYSTEMD_STOP_MARGIN_SECS;

static PREPARED_SERVER_ENV_LOADS: std::sync::OnceLock<Vec<config::EnvFileLoad>> =
    std::sync::OnceLock::new();

/// Prepare process-global Server startup state while the binary is still
/// single-threaded. In particular this consumes systemd `LISTEN_*` metadata
/// before the Tokio runtime exists, so neither the metadata nor the activation
/// listener can leak into later child processes.
#[doc(hidden)]
pub fn prepare_server_process_environment() -> Result<(), String> {
    if PREPARED_SERVER_ENV_LOADS.get().is_some() {
        return Ok(());
    }
    let env_loads = load_startup_env_files()?;
    server_listener::prepare_activation_from_env()?;
    PREPARED_SERVER_ENV_LOADS
        .set(env_loads)
        .map_err(|_| "Server process environment was prepared concurrently".to_string())
}

/// Loads one validated service-owned environment at process startup. Tunnel
/// services use this on platforms that do not support EnvironmentFile.
pub fn load_service_environment_file(path: &std::path::Path) -> Result<(), String> {
    webcodex_environment::runtime_entry::validate_service_env_file(path)?;
    config::load_env_file(path).map(|_| ())
}

pub async fn run_server() -> Result<(), Box<dyn std::error::Error>> {
    run_server_with_parent_liveness(false).await
}

#[doc(hidden)]
pub async fn run_server_with_parent_liveness(
    stop_on_stdin_eof: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    run_server_with_shutdown(stop_on_stdin_eof, std::future::pending()).await
}

#[doc(hidden)]
pub async fn run_server_with_shutdown(
    stop_on_stdin_eof: bool,
    service_stop: impl std::future::Future<Output = ()> + Send,
) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(target_os = "macos")]
    let mut service_log = webcodex_environment::service::ServiceLogGuard::from_managed_env(
        webcodex_environment::service::Component::Server,
    )
    .map_err(std::io::Error::other)?;
    let env_loads = match PREPARED_SERVER_ENV_LOADS.get() {
        Some(prepared) => prepared.clone(),
        None => load_startup_env_files().map_err(std::io::Error::other)?,
    };
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
    for load in &env_loads {
        tracing::info!(
            "Loaded env file {} ({} variables set)",
            load.path.display(),
            load.loaded_count,
        );
    }
    let config = Config::from_env().map_err(std::io::Error::other)?;
    let mcp_tool_exposure =
        mcp::tool_exposure::ToolExposureConfig::from_env().map_err(std::io::Error::other)?;
    let mcp_host_timing =
        mcp_host::McpHostTimingOverrides::from_env().map_err(std::io::Error::other)?;
    let mcp_host_policy = mcp_host::McpHostConfig::from_env()
        .runtime_policy()
        .with_timing_overrides(mcp_host_timing);
    let model_workflow_policy =
        model_workflow::ModelWorkflowPolicy::from_env().map_err(std::io::Error::other)?;
    let project_quality_policies = project_quality_policy::ProjectQualityPolicies::from_env()
        .map_err(std::io::Error::other)?;

    let (acceptor, listener_mode, listener_addr) = server_listener::server_acceptor(&config.addr)
        .await
        .map_err(std::io::Error::other)?;
    let mut tunnels = server_tunnels::TunnelSupervisor::from_env(listener_addr)?;
    let console_asset_source = Arc::new(
        console_web::ConsoleAssetSource::from_env(&config.addr).map_err(std::io::Error::other)?,
    );
    if auth::shared_key_enabled() && auth::shared_key_requires_remote_opt_in(&config) {
        if auth::shared_key_remote_enabled() {
            tracing::warn!(
                "Direct shared-key auth is exposed to remote callers: the server bind or \
WEBCODEX_PUBLIC_URL crosses a remote boundary and WEBCODEX_SHARED_KEY_REMOTE_ENABLED=true is set. \
Anyone holding the shared key gets full shared-key access from the network."
            );
        } else {
            tracing::warn!(
                "Direct shared-key auth is configured (WEBCODEX_SHARED_KEY_ENABLED=true) but \
DISABLED: the server bind or WEBCODEX_PUBLIC_URL crosses a remote boundary and \
WEBCODEX_SHARED_KEY_REMOTE_ENABLED is not set. Set WEBCODEX_SHARED_KEY_REMOTE_ENABLED=true to \
explicitly allow remote shared-key auth."
            );
        }
    }
    let build_info = build_info::current();
    tracing::info!(
        "Starting WebCodex v{} (commit {})",
        build_info.version,
        build_info.git_commit.unwrap_or("unknown")
    );
    tracing::info!("Data directory: {:?}", config.data_dir);
    let addr = config.addr.clone();
    tracing::info!(
        "Listening on: {} (actual {}, mode {:?})",
        addr,
        listener_addr,
        listener_mode
    );
    tracing::info!("Console assets: {}", console_asset_source.mode_label());
    if let Some(directory) = console_asset_source.directory() {
        tracing::info!("Console assets directory: {}", directory.display());
    }
    std::fs::create_dir_all(&config.data_dir)?;
    let db = Database::open(&config.db_path())?;
    let server_instance_guard = ServerInstanceGuard::acquire(&db)?;
    db.recover_agent_wakes_for_server_takeover(
        &server_instance_guard,
        chrono::Utc::now().timestamp_millis(),
    )
    .map_err(anyhow::Error::from)?;
    // Any E3 delivery that crossed its durable dispatch fence in the old
    // process has an unknowable Host outcome; never retry it silently.
    db.recover_job_terminal_deliveries_after_restart(chrono::Utc::now().timestamp())
        .map_err(anyhow::Error::from)?;
    tracing::info!("Database initialized at {:?}", config.db_path());

    // Set max payload size to 2MB for text messages
    salvo::http::request::set_global_secure_max_size(config.max_text_size);

    let cors = Cors::permissive();
    let config = Arc::new(config);
    let db = Arc::new(db);
    // First-party authorize browser session store (in-memory, short-lived).
    // Holds the opaque session id -> user mapping bridging the authorize
    // login form to the consent decision. PAT/bootstrap plaintext is never
    // stored here — only the resolved user identity.
    let authorize_session_store = Arc::new(oauth_http::AuthorizeSessionStore::new());
    let job_terminal_continuations =
        job_terminal_attention::JobTerminalContinuationController::new(db.clone());
    let mut registry = job_receipts::production_registry_with_terminal_attention(
        db.clone(),
        job_terminal_continuations.clone(),
    )
    .await;
    registry
        .attach_maintenance_store(Arc::new(
            upgrade_maintenance_store::FileMaintenanceStore::new(&config.data_dir)
                .map_err(std::io::Error::other)?,
        ))
        .await
        .map_err(std::io::Error::other)?;
    let runner_registry = Arc::new(registry);
    // Root HTTP admission consults this process-local state before any
    // side-effecting handler can run. It closes the small race between the
    // authoritative drain transition and Salvo consuming its stop command.
    let shutdown_coordinator = Arc::new(server_shutdown::ShutdownCoordinator::default());
    let quic_cfg = config::QuicServerConfig::from_env();
    let project_auth = Arc::new(auth::ProjectAuthState::from_env().map_err(std::io::Error::other)?);
    let mut runtime_info =
        tool_runtime::RuntimeInfo::from_config_with_quic_config(&config, &quic_cfg);
    runtime_info.tunnels = tunnels.status();
    runtime_info.mcp_tool_exposure = mcp_tool_exposure;
    let runtime_info = Arc::new(runtime_info);
    let runtime_state_dir = config.runtime_state_dir();
    let mut tool_runtime_builder =
        tool_runtime::ToolRuntime::new(runner_registry.clone(), runtime_info.clone())
            .with_mcp_host_policy(mcp_host_policy)
            .with_model_workflow_policy(model_workflow_policy)
            .with_project_quality_policies(project_quality_policies)
            .with_window_activity_database(db.clone())
            .with_memory_database(db.clone())
            .with_project_reference_database(db.clone())
            .with_communication_database(db.clone())
            .with_job_terminal_attention(db.clone(), job_terminal_continuations)
            .with_session_database(config.db_path(), &config.session_ledger_path())?
            .with_persistent_coding_agent_observation_state(&runtime_state_dir)
            .map_err(std::io::Error::other)?;
    #[cfg(feature = "workspace-checkpoints")]
    {
        tool_runtime_builder =
            tool_runtime_builder.with_checkpoint_state_dir(runtime_state_dir.clone());
    }
    if let Some(activity_store) = db::WorkspaceActivityStore::from_env(db.clone()) {
        tool_runtime_builder =
            tool_runtime_builder.with_activity_recorder(Arc::new(activity_store));
    }
    let tool_runtime = Arc::new(tool_runtime_builder);
    tracing::info!(
        project_scoped = project_auth.is_configured(),
        "Adaptive Runtime enabled"
    );

    // Custom QUIC Runner transport. Default disabled;
    // only starts when WEBCODEX_QUIC_ENABLED=true. Runs a separate quinn UDP
    // listener in parallel with the HTTP server. HTTP/WebSocket/polling and
    // the MCP / Nginx path are completely unaffected. This is NOT
    // HTTP/3 and Nginx does not terminate QUIC.
    if quic_cfg.enabled {
        if let Err(e) = quic_cfg.validate() {
            if let Some(status) = runtime_info.quic.as_ref() {
                status
                    .lock()
                    .expect("quic runtime status mutex poisoned")
                    .mark_error(&e);
            }
            tracing::error!(
                "QUIC listener disabled due to config error: {}; check WEBCODEX_QUIC_LISTEN/CERT/KEY/ALPN",
                e
            );
        } else {
            let quic_config = config.clone();
            let quic_db = db.clone();
            let quic_registry = runner_registry.clone();
            let quic_cfg_task = quic_cfg.clone();
            let quic_status = runtime_info.quic.clone();
            tokio::spawn(async move {
                if let Err(e) = runner_quic::run_runner_quic_listener(
                    quic_config,
                    Some(quic_db),
                    quic_registry,
                    quic_cfg_task,
                    quic_status,
                )
                .await
                {
                    tracing::error!(
                        "QUIC agent listener exited with error: {}; check bind address, UDP port availability, certificate/key readability, and ALPN",
                        e
                    );
                }
            });
            tracing::info!(
                "Runner QUIC configured on UDP {} ALPN {}",
                quic_cfg.listen,
                quic_cfg.alpn
            );
        }
    }

    let cloudflare_owner = cloudflare_ingress::CloudflareOwner::from_env(
        config.clone(),
        db.clone(),
        runner_registry.clone(),
        tool_runtime.clone(),
        authorize_session_store.clone(),
        shutdown_coordinator.clone(),
    )
    .await?;
    let cloudflare_control = cloudflare_owner.as_ref().map(|owner| owner.control());
    tunnels.attach_cloudflare(cloudflare_owner);

    let authed_api_router = Router::new()
        .hoop(AuthMiddleware)
        .push(
            Router::with_path(route_metadata::api_path(RouteId::CloudflareControl))
                .post(cloudflare_ingress::cloudflare_control_handler),
        )
        .push(runtime_console_http::routes())
        .push(admin_http::routes())
        .push(
            Router::with_path(route_metadata::api_path(RouteId::ToolsList))
                .post(runtime_http::tools_list),
        )
        .push(
            Router::with_path(route_metadata::api_path(RouteId::ToolsCall))
                .post(runtime_http::tools_call),
        )
        .push(
            Router::with_path(route_metadata::api_path(RouteId::ProjectsResolveOrRegister))
                .post(runtime_http::projects_resolve_or_register),
        )
        .push(
            Router::with_path(route_metadata::api_path(RouteId::RuntimeStatus))
                .post(runtime_http::runtime_status),
        )
        .push(
            Router::with_path(route_metadata::api_path(RouteId::RuntimeUpgradeMaintenance))
                .post(upgrade_http::maintenance),
        )
        // Phase 2e-3: first-party OAuth client management API. Behind
        // AuthMiddleware; route policy is FirstPartyOnly so OAuth2 access
        // tokens are rejected even with account:manage.
        .push(
            Router::with_path(route_metadata::api_path(RouteId::OAuthClientsCreate))
                .post(oauth_http::oauth_clients_create),
        )
        .push(
            Router::with_path(route_metadata::api_path(RouteId::OAuthClientsList))
                .post(oauth_http::oauth_clients_list),
        )
        .push(
            Router::with_path(route_metadata::api_path(RouteId::OAuthClientsUpdateScopes))
                .post(oauth_http::oauth_clients_update_scopes),
        )
        .push(
            Router::with_path(route_metadata::api_path(
                RouteId::OAuthClientsAddRedirectUri,
            ))
            .post(oauth_http::oauth_clients_add_redirect_uri),
        )
        .push(
            Router::with_path(route_metadata::api_path(
                RouteId::OAuthClientsRemoveRedirectUri,
            ))
            .post(oauth_http::oauth_clients_remove_redirect_uri),
        )
        .push(
            Router::with_path(route_metadata::api_path(RouteId::OAuthClientsRevoke))
                .post(oauth_http::oauth_clients_revoke),
        )
        .push(
            Router::with_path(route_metadata::api_path(
                RouteId::OAuthSharedKeyClientProvision,
            ))
            .post(oauth_http::oauth_shared_key_client_provision),
        )
        // Phase 2 multi-user auth: user + personal API token management.
        // REST-only admin/self-management surface; intentionally NOT
        // exposed as model tools because token creation is
        // sensitive. All behind the shared AuthMiddleware Bearer auth.
        .push(
            Router::with_path(route_metadata::api_path(RouteId::UsersCreate))
                .post(users_http::users_create),
        )
        .push(
            Router::with_path(route_metadata::api_path(RouteId::UsersList))
                .post(users_http::users_list),
        )
        .push(
            Router::with_path(route_metadata::api_path(RouteId::UsersMe))
                .post(users_http::users_me),
        )
        .push(
            Router::with_path(route_metadata::api_path(RouteId::TokensCreate))
                .post(users_http::tokens_create),
        )
        .push(
            Router::with_path(route_metadata::api_path(RouteId::TokensRegisterHash))
                .post(users_http::tokens_register_hash),
        )
        .push(
            Router::with_path(route_metadata::api_path(RouteId::TokensList))
                .post(users_http::tokens_list),
        )
        .push(
            Router::with_path(route_metadata::api_path(RouteId::TokensRevoke))
                .post(users_http::tokens_revoke),
        )
        // Phase 3 agent token management: REST-only admin/self-management
        // surface for agent tokens bound to an owner + allowed_client_id.
        // Intentionally NOT exposed as model tools because
        // token creation is sensitive. All behind the shared AuthMiddleware
        // Bearer auth. Agent tokens themselves are rejected from these
        // endpoints so a leaked agent token cannot mint more tokens.
        .push(
            Router::with_path(route_metadata::api_path(RouteId::AgentTokensCreate))
                .post(runner_tokens_http::runner_tokens_create),
        )
        .push(
            Router::with_path(route_metadata::api_path(RouteId::AgentTokensRegisterHash))
                .post(runner_tokens_http::runner_tokens_register_hash),
        )
        .push(
            Router::with_path(route_metadata::api_path(RouteId::AgentTokensList))
                .post(runner_tokens_http::runner_tokens_list),
        )
        .push(
            Router::with_path(route_metadata::api_path(RouteId::AgentTokensRevoke))
                .post(runner_tokens_http::runner_tokens_revoke),
        )
        .push(runner_http::routes())
        // WebSocket Runner transport (preferred long-lived connection).
        // Polling endpoints above remain as fallback. Bearer auth is
        // enforced by the shared AuthMiddleware hoop.
        .push(
            Router::with_path(route_metadata::api_path(RouteId::RunnerWs))
                .get(runner_ws::runner_ws),
        );

    let api_router = Router::with_path("api")
        .push(
            Router::with_path(route_metadata::api_path(RouteId::PairingEnroll))
                .post(pairing_http::pairing_enroll),
        )
        .push(
            authed_api_router
                .push(
                    Router::with_path(route_metadata::api_path(RouteId::PairingCreate))
                        .post(pairing_http::pairing_create),
                )
                .push(
                    Router::with_path(route_metadata::api_path(
                        RouteId::RunnerCapabilityAuthorization,
                    ))
                    .post(pairing_http::runner_capability_authorization),
                )
                .push(
                    Router::with_path(route_metadata::api_path(RouteId::PairingRunnerCapabilities))
                        .post(pairing_http::grant_runner_capabilities),
                ),
        );

    let health_router = Router::with_path(route_metadata::root_path(RouteId::Healthz)).get(healthz);

    let runtime_root = RouteId::RuntimeWebRoot;
    let runtime_console_router = Router::with_path(route_metadata::root_path(runtime_root))
        .get(console_web::runtime_html)
        .push(
            Router::with_path(route_metadata::direct_child_path(
                runtime_root,
                RouteId::RuntimeWebAppJs,
            ))
            .get(console_web::runtime_app_js),
        )
        .push(
            Router::with_path(route_metadata::direct_child_path(
                runtime_root,
                RouteId::RuntimeWebStylesCss,
            ))
            .get(console_web::runtime_styles_css),
        );

    let admin_root = RouteId::AdminWebRoot;
    let admin_router = Router::with_path(route_metadata::root_path(admin_root))
        .get(console_web::admin_html)
        .push(
            Router::with_path(route_metadata::direct_child_path(
                admin_root,
                RouteId::AdminWebAppJs,
            ))
            .get(console_web::admin_app_js),
        )
        .push(
            Router::with_path(route_metadata::direct_child_path(
                admin_root,
                RouteId::AdminWebStylesCss,
            ))
            .get(console_web::admin_styles_css),
        );

    let mut router = Router::new()
        .hoop(server_shutdown::DrainAdmission::new(
            shutdown_coordinator.clone(),
        ))
        // Whole-service backstop: no handler may hold an HTTP request open
        // forever. Sized well above every legitimate request — sync agent
        // waits are <= ~122s and MCP dispatch is hard-bounded at 150s — so it
        // only fires on a genuinely unbounded hang, converting a permanently
        // silent request into an explicit 503. Long-lived work is unaffected:
        // Runner polling replies immediately and WebSocket connections live in
        // a task spawned after the (fast) upgrade handshake completes.
        .hoop(salvo::timeout::Timeout::new(
            std::time::Duration::from_secs(REQUEST_HARD_TIMEOUT_SECS),
        ))
        .hoop(affix_state::inject(config.clone()))
        .hoop(affix_state::inject(db.clone()))
        .hoop(affix_state::inject(authorize_session_store.clone()))
        .hoop(affix_state::inject(runner_registry.clone()))
        .hoop(affix_state::inject(tool_runtime.clone()))
        .hoop(affix_state::inject(cloudflare_control))
        .hoop(affix_state::inject(project_auth.clone()))
        .hoop(affix_state::inject(console_asset_source))
        .hoop(cors.into_handler())
        .push(api_router)
        .push(health_router)
        .push(runtime_console_router)
        .push(admin_router)
        // Public OAuth endpoints enforce their own registration and client authentication policies.
        .push(
            Router::with_path(route_metadata::root_path(RouteId::OAuthRegister))
                .post(oauth_http::oauth_register),
        )
        .push(
            Router::with_path(route_metadata::root_path(RouteId::OAuthToken))
                .post(oauth_http::oauth_token),
        )
        .push(
            Router::with_path(route_metadata::root_path(RouteId::OAuthRevoke))
                .post(oauth_http::oauth_revoke),
        )
        // /oauth/authorize is NOT behind AuthMiddleware: the handler accepts
        // either a first-party Bearer token (Bootstrap / PAT, backward
        // compatible direct code issuance) or a short-lived authorize
        // session cookie set by the login form. login/consent do their own
        // token/session validation.
        .push(
            Router::new()
                .push(
                    Router::with_path(route_metadata::root_path(RouteId::OAuthAuthorize))
                        .hoop(public_ingress_auth::ClientIngressGate::ClientId)
                        .get(oauth_http::oauth_authorize),
                )
                .push(
                    Router::with_path(route_metadata::root_path(RouteId::OAuthAuthorizeLogin))
                        .hoop(public_ingress_auth::ClientIngressGate::LoginReturnTo)
                        .post(oauth_http::oauth_authorize_login),
                )
                .push(
                    Router::with_path(route_metadata::root_path(RouteId::OAuthAuthorizeConsent))
                        .hoop(public_ingress_auth::ClientIngressGate::ClientId)
                        .post(oauth_http::oauth_authorize_consent),
                )
                .push(
                    Router::with_path(route_metadata::root_path(RouteId::OAuthAuthorizeBridge))
                        .post(oauth_http::oauth_authorize_bridge),
                )
                .push(
                    Router::with_path(route_metadata::root_path(RouteId::OAuthAuthorizeProject))
                        .post(oauth_http::oauth_authorize_project),
                ),
        )
        .push(
            Router::with_path(route_metadata::root_path(
                RouteId::WellKnownProtectedResource,
            ))
            .get(oauth_http::oauth_metadata),
        )
        .push(
            Router::with_path(route_metadata::root_path(
                RouteId::WellKnownAuthorizationServer,
            ))
            .get(oauth_http::oauth_authorization_server_metadata),
        )
        .push(
            Router::with_path(route_metadata::shared_root_path(
                RouteId::McpGet,
                RouteId::McpPost,
            ))
            .hoop(AuthMiddleware)
            .get(mcp::mcp_info)
            .post(mcp::mcp_post),
        );

    // Read-only audit query API. Admin/debug surface only: NOT part of the
    // model tool registry. All endpoints are POST + Bearer auth.
    router = router.push(
        Router::new()
            .hoop(AuthMiddleware)
            .push(
                Router::with_path(route_metadata::root_path(RouteId::AuditSessions))
                    .post(audit_http::audit_sessions),
            )
            .push(
                Router::with_path(route_metadata::root_path(RouteId::AuditSession))
                    .post(audit_http::audit_session),
            )
            .push(
                Router::with_path(route_metadata::root_path(RouteId::AuditStats))
                    .post(audit_http::audit_stats),
            ),
    );
    tracing::info!("WebCodex Server is running.");
    let port = addr.split(':').next_back().unwrap_or("8080");
    let base = format!("http://localhost:{}", port);
    tracing::info!("Runtime base: {}", base);
    tracing::info!("MCP endpoint: {}/mcp", base);
    tracing::info!(
        "Next: create a one-time login code in another terminal with `webcodex pairing create`."
    );
    tracing::info!(
        tool_request_trace = crate::config::tool_request_trace_enabled(),
        "tool_request_trace"
    );
    tracing::info!(
        mcp_compact_schemas = runtime_info.mcp_compact_schemas,
        "mcp_compact_schemas"
    );
    tracing::info!("Health: {}/healthz", base);

    tracing::info!("Runtime console: {}/runtime", base);
    tracing::info!("Runtime status: {}/api/runtime/status", base);
    tracing::info!("Runner WebSocket: {}/api/agents/ws", base);
    tracing::info!("Runner polling (fallback): {}/api/shell/agent/poll", base);
    tracing::info!("Audit API (read-only): {}/api/audit/sessions", base);
    // Periodic recovery-timeout sweep for disconnected reconciliation-capable
    // runners. A job whose runner disconnected enters `recovering`; if that
    // runner never reconnects and nobody queries the job, the on-demand
    // deadline check would never run. This background task bounds `recovering`
    // to the grace window independently of request traffic. It is pure
    // in-memory, holds the registry mutex only for bounded HashMap work, and
    // dies with the process. A server restart resets the in-memory registry;
    // the deadline is re-anchored only when a runner reconnects and submits its
    // inventory. See docs/RUNNER.md (reconnect and recovery).
    let sweep_registry = runner_registry.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(
            runner_http::RECOVERY_SWEEP_INTERVAL_SECS,
        ));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // Skip the first (immediate) tick so a sweep does not race startup
        // reconciliation before any runner has had a chance to re-register.
        interval.tick().await;
        loop {
            interval.tick().await;
            runner_http::recovery_timeout_sweep(&sweep_registry).await;
        }
    });
    // Observe durable Goal execution independently of any MCP App View.
    // Only expired unbound Attempts or never-consumed Wakes with no uncertain dispatch can be
    // requeued automatically. Consumed-turn silence remains diagnostic.
    let progress_db = db.clone();
    let progress_registry = runner_registry.clone();
    let progress_continuations = tool_runtime.agent_continuations.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(
            webcodex_store::EXECUTION_PROGRESS_SWEEP_INTERVAL_SECS,
        ));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut cursor: Option<(String, String)> = None;
        let mut seen = std::collections::HashMap::new();
        interval.tick().await;
        loop {
            interval.tick().await;
            let scan_db = progress_db.clone();
            let scan_cursor = cursor.clone();
            let result = tokio::task::spawn_blocking(move || {
                scan_db.execution_progress_page(
                    chrono::Utc::now().timestamp_millis(),
                    scan_cursor.as_ref().map(|(g, t)| (g.as_str(), t.as_str())),
                )
            }).await;
            match result {
                Ok(Ok(page)) => {
                    cursor = page.next_cursor;
                    let projects: Vec<&str> = page.observations.iter()
                        .filter_map(|row| row.project_id.as_deref()).collect();
                    let active_jobs = progress_registry.count_watchdog_active_project_jobs(&projects).await;
                    for row in page.observations {
                        let state = row.state_with_active_project_jobs(row.project_id.as_ref()
                            .and_then(|project| active_jobs.get(project)).copied().unwrap_or(0));
                        if matches!(state,webcodex_store::ExecutionProgressState::AttemptExpired |
                            webcodex_store::ExecutionProgressState::UnconsumedRecoveryExhausted |
                            webcodex_store::ExecutionProgressState::ConsumedAttemptExpired)
                            && goal_wake_recovery::recover_expired_attempt(
                                &progress_db, &progress_registry, progress_continuations.as_ref(), &row,
                            ).await
                        {
                            continue;
                        }
                        if seen.len() >= 1024 { seen.clear(); }
                        let key = (row.goal_id.clone(), row.attempt_id.clone(), row.attempt_controller_generation);
                        if seen.insert(key, state) == Some(state) { continue; }
                        use webcodex_store::ExecutionProgressState::*;
                        match state {
                            ProjectAdmissionBlocked => {
                                tracing::warn!(goal_id = %row.goal_id, task_id = %row.task_id,
                                    attempt_id = %row.attempt_id,
                                    "Project admission blocked by durable Fence conflict; no automatic replacement until the dependency changes");
                            }
                            ExternalDependencyBlocked => {
                                tracing::info!(goal_id = %row.goal_id, task_id = %row.task_id,
                                    attempt_id = %row.attempt_id,
                                    "Goal controller parked for external dependency; no automatic successor");
                            }
                            UnconsumedRecoveryExhausted | ConsumedRecoveryExhausted => {
                                tracing::warn!(goal_id = %row.goal_id, task_id = %row.task_id,
                                    attempt_id = %row.attempt_id,
                                    "Automatic Wake recovery budget exhausted; explicit owner recovery required");
                            }
                            ConsumedAttemptExpired => {
                                tracing::warn!(goal_id = %row.goal_id, task_id = %row.task_id,
                                    attempt_id = %row.attempt_id,
                                    "Consumed Attempt expired without terminal handoff; replacement blocked until prior execution is fenced");
                            }
                            WakeUnconsumed | AttemptExpired | NoObservedStart | NoRecentExecutionEvidence | CheckpointOverdue => {
                                tracing::warn!(goal_id = %row.goal_id, task_id = %row.task_id,
                                    attempt_id = %row.attempt_id, state = ?state,
                                    "Execution progress watchdog: correlated evidence overdue; recovery authority not established");
                            }
                            _ => tracing::debug!(goal_id = %row.goal_id, attempt_id = %row.attempt_id,
                                state = ?state, "Execution progress watchdog observation"),
                        }
                    }
                }
                Ok(Err(error)) => tracing::warn!("execution progress scan failed: {error}"),
                Err(error) => tracing::warn!("execution progress scan worker failed: {error}"),
            }
        }
    });
    // Low-frequency bounded cleanup of expired/revoked/used authentication
    // material (same predicates as the startup purge in `Database::open`).
    // Long-running Servers accumulate dead rows between restarts; each sweep
    // deletes at most a small batch per table so the writer connection is
    // never held for an unbounded bulk delete. The task dies with the process
    // like the recovery sweep above; no shutdown coordination is needed.
    let purge_db = db.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(
            AUTH_PURGE_SWEEP_INTERVAL_SECS,
        ));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // Skip the first (immediate) tick: startup already purged.
        interval.tick().await;
        loop {
            interval.tick().await;
            let purge_db = purge_db.clone();
            // Bounded synchronous SQLite work stays off the async worker.
            let purged = tokio::task::spawn_blocking(move || {
                purge_db.purge_stale_auth_rows_batch(
                    chrono::Utc::now().timestamp(),
                    AUTH_PURGE_SWEEP_BATCH_PER_TABLE,
                )
            })
            .await;
            match purged.unwrap_or_else(|error| Err(anyhow::anyhow!("purge task failed: {error}")))
            {
                Ok(0) => {}
                Ok(count) => tracing::debug!("stale-auth sweep deleted {count} rows"),
                Err(error) => tracing::warn!("stale-auth sweep failed: {error}"),
            }
        }
    });
    #[cfg(target_os = "macos")]
    if let Some(log) = service_log.as_ref() {
        log.ready().map_err(std::io::Error::other)?;
    }
    #[cfg(windows)]
    if let Some(log) = webcodex_environment::service::ServiceLog::from_managed_env()
        .map_err(std::io::Error::other)?
    {
        log.record(
            webcodex_environment::service::Component::Server,
            webcodex_environment::service::ServiceLogEvent::Ready,
        )
        .map_err(std::io::Error::other)?;
    }
    server_shutdown::serve_until_termination(
        Server::new(acceptor),
        router,
        shutdown_coordinator,
        std::time::Duration::from_secs(SERVER_GRACEFUL_SHUTDOWN_TIMEOUT_SECS),
        stop_on_stdin_eof,
        service_stop,
        tunnels,
    )
    .await?;
    #[cfg(target_os = "macos")]
    if let Some(log) = service_log.as_mut() {
        log.stopped().map_err(std::io::Error::other)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_parent_liveness_is_explicit_opt_in() {
        assert_eq!(
            server_binary_action(std::iter::empty::<&str>()),
            ServerBinaryAction::Run {
                stop_on_stdin_eof: false,
                env_file: None,
            }
        );
        assert_eq!(
            server_binary_action(["--stop-on-stdin-eof"]),
            ServerBinaryAction::Run {
                stop_on_stdin_eof: true,
                env_file: None,
            }
        );
    }

    #[test]
    fn server_binary_accepts_the_existing_user_task_environment_argument() {
        let path = r"C:\Users\owner\AppData\Roaming\WebCodex\server\webcodex.env";
        assert_eq!(
            server_binary_action(["--env-file", path]),
            ServerBinaryAction::Run {
                stop_on_stdin_eof: false,
                env_file: Some(path.into()),
            }
        );
        for args in [
            ["--env-file", path, "--stop-on-stdin-eof"],
            ["--stop-on-stdin-eof", "--env-file", path],
        ] {
            assert_eq!(
                server_binary_action(args),
                ServerBinaryAction::Run {
                    stop_on_stdin_eof: true,
                    env_file: Some(path.into()),
                }
            );
        }
        for args in [
            vec!["--env-file"],
            vec!["--env-file", ""],
            vec!["--env-file", "--version"],
            vec!["--env-file", path, "--env-file", path],
            vec!["--env-file", path, "unknown"],
        ] {
            assert!(matches!(
                server_binary_action(args),
                ServerBinaryAction::Exit { code: 2, .. }
            ));
        }
    }

    #[test]
    fn test_parse_env_file_line_basic() {
        let parsed = parse_env_file_line("WEBCODEX_ADDR=127.0.0.1:8080")
            .unwrap()
            .unwrap();
        assert_eq!(parsed.0, "WEBCODEX_ADDR");
        assert_eq!(parsed.1, "127.0.0.1:8080");
    }

    #[test]
    fn test_parse_env_file_line_quotes_and_export() {
        let parsed = parse_env_file_line("export RUST_LOG='info,codex.metrics=info'")
            .unwrap()
            .unwrap();
        assert_eq!(parsed.0, "RUST_LOG");
        assert_eq!(parsed.1, "info,codex.metrics=info");
    }

    #[test]
    fn test_parse_env_file_line_ignores_empty_and_comments() {
        assert!(parse_env_file_line("").is_none());
        assert!(parse_env_file_line("  # comment").is_none());
    }

    #[test]
    fn test_parse_env_file_line_rejects_invalid_key() {
        assert!(parse_env_file_line("webcodex_token=x").unwrap().is_err());
        assert!(parse_env_file_line("DROP TOKEN=x").unwrap().is_err());
    }

    #[test]
    fn test_uuid_generation_not_empty() {
        let id = Uuid::new_v4().to_string();
        assert!(!id.is_empty());
        assert_eq!(id.len(), 36); // UUID v4 with hyphens
        assert!(id.contains('-'));
    }

    #[test]
    fn test_uuid_generation_unique() {
        let id1 = Uuid::new_v4().to_string();
        let id2 = Uuid::new_v4().to_string();
        assert_ne!(id1, id2);
    }

    #[test]
    fn test_config_from_env_defaults() {
        let mut env = crate::test_support::TestEnvGuard::new();
        // Clear env vars to test defaults; Drop restores the process environment.
        env.remove("WEBCODEX_ADDR");
        env.remove("WEBCODEX_DATA");
        env.set("WEBCODEX_TOKEN", "test-bootstrap");

        let config = Config::from_env().unwrap();
        assert_eq!(config.addr, "127.0.0.1:8080");
        assert_eq!(config.data_dir, PathBuf::from("./data"));
        assert!(config.is_auth_enabled());
        assert_eq!(config.max_text_size, 2 * 1024 * 1024);
    }

    #[test]
    fn test_config_validate_token() {
        let config = Config {
            addr: "0.0.0.0:8080".to_string(),
            data_dir: PathBuf::from("./data"),
            token: Some("secret123".to_string()),
            max_text_size: 2 * 1024 * 1024,
            oauth2: crate::OAuth2Config::default(),
        };
        assert!(config.is_auth_enabled());
        assert!(config.validate_token("secret123"));
        assert!(!config.validate_token("wrong"));
        assert!(!config.validate_token(""));
    }

    #[test]
    fn test_config_validate_token_none() {
        let config = Config {
            addr: "0.0.0.0:8080".to_string(),
            data_dir: PathBuf::from("./data"),
            token: None,
            max_text_size: 2 * 1024 * 1024,
            oauth2: crate::OAuth2Config::default(),
        };
        assert!(!config.is_auth_enabled());
        // When no token is set, validation always returns false
        assert!(!config.validate_token("anything"));
    }

    #[test]
    fn test_filename_sanitization() {
        // Test that path separators are stripped from display names
        let filename = "test/file\\name.txt";
        let safe: String = filename
            .chars()
            .filter(|c| !matches!(c, '/' | '\\' | '\0' | '\r' | '\n'))
            .collect();
        assert_eq!(safe, "testfilename.txt");
    }

    #[test]
    fn test_filename_sanitization_quotes() {
        let filename = "file\"name.txt";
        let safe = filename.replace('"', "_");
        assert_eq!(safe, "file_name.txt");
    }
}
