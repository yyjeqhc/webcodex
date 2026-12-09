//! Desktop uses the same authorized, bounded product endpoints as the WebUI.
//! Plugin reload is an explicit action dispatched through the canonical Plugin gate.
//! The WebView never receives a credential or chooses a URL, header, or tool.
use crate::error::{DesktopError, DesktopResult};
use crate::models::StoredRuntime;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;
use tokio::io::AsyncReadExt;

const CHATGPT_CHECK_ROUTE: &str = "/api/runtime-console/chatgpt-check";
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkspaceRequest {
    Overview {},
    Projects {},
    RunnerDetails {},
    BrowserStatus {},
    ChatgptCheck {},
    Windows {},
    Sessions {
        project: String,
    },
    Session {
        project: String,
        session_id: String,
    },
    Window {
        client_window_key: String,
    },
    Extensions {
        project: String,
    },
    ProjectGit {
        project: String,
    },
    Instruction {
        project: String,
        source_scope: String,
        path: String,
        fingerprint: String,
    },
    PluginReload {
        project: String,
        plugin: String,
    },
}

fn route_stage(route: &str) -> &'static str {
    match route.split_once('?').map_or(route, |(path, _)| path) {
        "/api/runtime-console/overview" => "workspace_overview",
        "/api/runtime-console/projects" => "workspace_projects",
        "/api/runtime-console/runner" => "workspace_runner",
        "/api/runtime-console/browser-status" => "workspace_browser_status",
        CHATGPT_CHECK_ROUTE => "workspace_chatgpt_check",
        "/api/runtime-console/windows" => "workspace_windows",
        "/api/runtime-console/window" => "workspace_window",
        "/api/runtime-console/workflow-sessions" => "workspace_sessions",
        "/api/runtime-console/workflow-session" => "workspace_session",
        "/api/runtime-console/extensions" => "workspace_extensions",
        "/api/runtime-console/project-git" => "workspace_project_git",
        "/api/runtime-console/instruction" => "workspace_instruction",
        "/api/runtime-console/plugin-reload" => "workspace_plugin_reload",
        _ => "workspace_request",
    }
}

pub fn unavailable() -> DesktopError {
    DesktopError::new(
        "workspace_unavailable",
        "Workspace could not be refreshed",
        "Check the Server and Runner, then refresh.",
    )
}

fn authentication_required() -> DesktopError {
    DesktopError::new(
        "workspace_authentication_required",
        "Server authentication is missing or expired",
        "Restore the saved user credential, then refresh.",
    )
}

fn response_error(status: reqwest::StatusCode) -> DesktopError {
    match status {
        reqwest::StatusCode::UNAUTHORIZED => authentication_required(),
        reqwest::StatusCode::FORBIDDEN => DesktopError::new(
            "workspace_permission_denied",
            "The user cannot access this Server view",
            "Check the existing user's permissions on the Server.",
        ),
        _ => unavailable(),
    }
    .with_http_status(status.as_u16())
}

fn unreachable() -> DesktopError {
    DesktopError::new(
        "workspace_server_unreachable",
        "The Server could not be reached",
        "Check the Server address and connection, then refresh.",
    )
}

fn runner_body(client_id: &str) -> Value {
    json!({"client_id": client_id, "project_limit": 200})
}

fn request_body(
    request: WorkspaceRequest,
    runner: Option<&str>,
) -> DesktopResult<(&'static str, Value)> {
    // These selectors are identities, not paths. Authorization remains at the Server.
    let valid = |value: &str| {
        !value.is_empty() && value.len() <= 512 && !value.chars().any(char::is_control)
    };
    let own_project = |value: &str| {
        runner.is_some_and(|runner| valid(value) && value.starts_with(&format!("agent:{runner}:")))
    };
    Ok(match request {
        WorkspaceRequest::Overview {} => ("overview", json!({})),
        WorkspaceRequest::Projects {} => ("projects", json!({"limit": 200})),
        WorkspaceRequest::RunnerDetails {} => {
            ("runner", runner_body(runner.ok_or_else(unavailable)?))
        }
        WorkspaceRequest::BrowserStatus {} if runner.is_some() => {
            ("browser-status", json!({"client_id": runner}))
        }
        WorkspaceRequest::Windows {} => ("windows", json!({"limit": 64})),
        WorkspaceRequest::Sessions { project } if valid(&project) => (
            "workflow-sessions",
            json!({"project": project, "limit": 50}),
        ),
        WorkspaceRequest::Session {
            project,
            session_id,
        } if valid(&project) && valid(&session_id) => (
            "workflow-session",
            json!({"project": project, "session_id": session_id, "limit": 50}),
        ),
        WorkspaceRequest::Window { client_window_key } if valid(&client_window_key) => (
            "window",
            json!({"client_window_key": client_window_key, "activity_limit": 30, "session_limit": 20}),
        ),
        WorkspaceRequest::Extensions { project } if valid(&project) => {
            ("extensions", json!({"project": project}))
        }
        WorkspaceRequest::ProjectGit { project } if valid(&project) => {
            ("project-git", json!({"project": project}))
        }
        WorkspaceRequest::Instruction {
            project,
            source_scope,
            path,
            fingerprint,
        } if valid(&project)
            && matches!(source_scope.as_str(), "runner" | "project")
            && path.len() <= 4096
            && fingerprint.len() <= 128 =>
        {
            (
                "instruction",
                json!({"project":project,"source_scope":source_scope,"path":path,"fingerprint":fingerprint}),
            )
        }
        WorkspaceRequest::PluginReload { project, plugin }
            if own_project(&project) && valid(&plugin) && plugin.len() <= 64 =>
        {
            ("plugin-reload", json!({"project":project,"plugin":plugin}))
        }
        _ => return Err(unavailable()),
    })
}

pub(crate) async fn observe_runner(
    runtime: &StoredRuntime,
    client_id: &str,
) -> DesktopResult<Value> {
    post(
        runtime,
        "/api/runtime-console/runner?include_sessions=false",
        runner_body(client_id),
        Duration::from_secs(12),
    )
    .await
}

pub async fn query(runtime: &StoredRuntime, request: WorkspaceRequest) -> DesktopResult<Value> {
    let (route, body) = request_body(request, runtime.runner_client_id.as_deref())?;
    post(
        runtime,
        &format!("/api/runtime-console/{route}"),
        body,
        Duration::from_secs(12),
    )
    .await
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum CheckScope {
    Account,
    LocalServer,
}

#[derive(Deserialize, Serialize)]
struct RunnerCheck {
    client_id: String,
    scope: CheckScope,
    last_check_at_ms: Option<i64>,
}

pub(super) async fn chatgpt_check(
    runtime: &StoredRuntime,
    runner: &str,
    owned_local: bool,
) -> DesktopResult<Value> {
    let read = |token, scope| async move {
        let check: RunnerCheck = post_authorized(
            runtime,
            CHATGPT_CHECK_ROUTE,
            json!({"client_id":runner}),
            Duration::from_secs(12),
            token,
        )
        .await?;
        if check.client_id != runner || check.scope != scope {
            return Err(unavailable());
        }
        Ok(check)
    };
    // Only the native local binding can supply the second credential. Complete
    // the personal read last, so an expired account or inaccessible Runner wins.
    let local = if owned_local {
        Some(
            match crate::state::read_local_operator_token(runtime).await {
                Ok(operator) => read(operator, CheckScope::LocalServer).await,
                Err(error) => Err(error),
            },
        )
    } else {
        None
    };
    let personal = read_user_token(runtime, route_stage(CHATGPT_CHECK_ROUTE)).await?;
    let account = read(personal, CheckScope::Account).await?;
    let latest = match local {
        Some(Ok(check)) if check.last_check_at_ms > account.last_check_at_ms => check,
        Some(Err(error)) if account.last_check_at_ms.is_none() => return Err(error),
        _ => account,
    };
    serde_json::to_value(latest).map_err(|_| unavailable())
}

// Native callers choose fixed routes and schemas; never expose a generic WebView dispatch.
pub(crate) async fn post(
    runtime: &StoredRuntime,
    route: &str,
    body: Value,
    timeout: Duration,
) -> DesktopResult<Value> {
    let token = read_user_token(runtime, route_stage(route)).await?;
    post_authorized(runtime, route, body, timeout, token).await
}

async fn read_user_token(runtime: &StoredRuntime, stage: &'static str) -> DesktopResult<String> {
    let token_path = runtime
        .user_token_file
        .as_ref()
        .ok_or_else(|| authentication_required().with_stage(stage))?;
    let mut token = String::new();
    tokio::fs::File::open(token_path)
        .await
        .map_err(|_| authentication_required().with_stage(stage))?
        .take(16_385)
        .read_to_string(&mut token)
        .await
        .map_err(|_| authentication_required().with_stage(stage))?;
    if token.len() > 16_384 || token.trim().is_empty() {
        return Err(authentication_required().with_stage(stage));
    }
    Ok(token)
}

async fn post_authorized<T: DeserializeOwned>(
    runtime: &StoredRuntime,
    route: &str,
    body: Value,
    timeout: Duration,
    token: String,
) -> DesktopResult<T> {
    let stage = route_stage(route);
    let mut url =
        url::Url::parse(&runtime.server_url).map_err(|_| unavailable().with_stage(stage))?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(unavailable().with_stage(stage));
    }
    let (path, query) = route
        .split_once('?')
        .map_or((route, None), |(path, query)| (path, Some(query)));
    url.set_path(path);
    url.set_query(query);
    url.set_fragment(None);
    let mut builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(timeout);
    if matches!(
        url.host_str(),
        Some("localhost" | "127.0.0.1" | "[::1]" | "::1")
    ) {
        builder = builder.no_proxy();
    }
    let client = builder
        .build()
        .map_err(|_| unavailable().with_stage(stage))?;
    let mut response = client
        .post(url)
        .bearer_auth(token.trim())
        .json(&body)
        .send()
        .await
        .map_err(|_| unreachable().with_stage(stage))?;
    drop(token);
    if !response.status().is_success() {
        return Err(response_error(response.status()).with_stage(stage));
    }
    if response
        .content_length()
        .is_some_and(|size| size > MAX_RESPONSE_BYTES as u64)
    {
        return Err(unavailable().with_stage(stage));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| unavailable().with_stage(stage))?
    {
        if bytes.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
            return Err(unavailable().with_stage(stage));
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| unavailable().with_stage(stage))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn response_failures_preserve_authentication_and_permission_boundaries() {
        assert_eq!(
            response_error(reqwest::StatusCode::UNAUTHORIZED).code,
            "workspace_authentication_required"
        );
        assert_eq!(
            response_error(reqwest::StatusCode::FORBIDDEN).code,
            "workspace_permission_denied"
        );
        assert_eq!(
            response_error(reqwest::StatusCode::INTERNAL_SERVER_ERROR).code,
            "workspace_unavailable"
        );
    }
    #[test]
    fn request_vocabulary_is_closed_and_selectors_are_bounded() {
        assert!(serde_json::from_value::<WorkspaceRequest>(
            json!({"kind":"overview","url":"https://other.example"})
        )
        .is_err());
        assert!(serde_json::from_value::<WorkspaceRequest>(json!({"kind":"run_shell"})).is_err());
        assert!(request_body(
            WorkspaceRequest::Sessions {
                project: "x".repeat(513)
            },
            Some("runner")
        )
        .is_err());
        assert!(request_body(WorkspaceRequest::ChatgptCheck {}, None).is_err());
        assert!(request_body(WorkspaceRequest::ChatgptCheck {}, Some("mini")).is_err());
        assert_eq!(
            request_body(WorkspaceRequest::Overview {}, Some("mini"))
                .unwrap()
                .1,
            json!({})
        );
    }
}
