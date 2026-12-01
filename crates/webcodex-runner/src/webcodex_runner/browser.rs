use super::config::RunnerPolicy;
use super::shell::cwd_allowed;
use super::{ok_cmd, CommandResult};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::json;
#[cfg(test)]
use serde_json::Value;
use std::path::{Component, Path, PathBuf};
use std::time::Instant;
use webcodex_browser::{
    BrowserError, BrowserKey, BrowserResult, BrowserSupervisor, ExecutionState, SnapshotMode,
    MAX_PAGE_SUMMARIES, MAX_SNAPSHOT_NODES,
};
use webcodex_core::runner_operation::{RunnerBrowserOperation, RunnerBrowserOperationKind};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BatchRequest {
    browser_id: String,
    page_id: String,
    operations: Vec<serde_json::Value>,
}

fn resolve_batch_operations(
    policy: &RunnerPolicy,
    operations: Vec<serde_json::Value>,
) -> BrowserResult<Vec<webcodex_browser::BatchOperation>> {
    if operations.is_empty() || operations.len() > webcodex_browser::MAX_BATCH_OPERATIONS {
        return Err(BrowserError::not_started(
            "invalid_batch_count",
            "batch requires 1..32 operations",
        ));
    }
    operations
        .into_iter()
        .map(|mut operation| {
            if operation.get("action").and_then(serde_json::Value::as_str) == Some("upload_file") {
                let root = operation
                    .as_object_mut()
                    .and_then(|o| o.remove("project_root"))
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .ok_or_else(|| {
                        BrowserError::not_started(
                            "invalid_request",
                            "upload requires an authorized project root",
                        )
                    })?;
                let path = operation
                    .get("path")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| {
                        BrowserError::not_started(
                            "invalid_request",
                            "upload requires a project-relative path",
                        )
                    })?;
                let resolved = resolve_upload_path(policy, &root, path)?;
                operation["path"] = json!(resolved);
            }
            serde_json::from_value(operation).map_err(|_| {
                BrowserError::not_started("invalid_request", "invalid batch operation")
            })
        })
        .collect()
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AttachRequest {
    attachment_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManagedRequest {
    profile: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EmptyRequest {}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BrowserRequest {
    browser_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BeginUserHandoffRequest {
    browser_id: String,
    session_id: String,
    message_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FinishUserHandoffRequest {
    browser_id: String,
    session_id: String,
    handoff_fence: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PagesRequest {
    browser_id: String,
    #[serde(default = "default_page_limit")]
    limit: usize,
}

fn default_page_limit() -> usize {
    MAX_PAGE_SUMMARIES
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PageRequest {
    browser_id: String,
    page_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SnapshotRequest {
    browser_id: String,
    page_id: String,
    #[serde(default)]
    mode: SnapshotMode,
    #[serde(default)]
    max_nodes: Option<usize>,
    #[serde(default)]
    max_depth: Option<u32>,
    #[serde(default)]
    node_offset: Option<usize>,
    #[serde(default)]
    query: Option<webcodex_browser::BrowserSnapshotQuery>,
}

fn default_snapshot_node_limit() -> usize {
    128.min(MAX_SNAPSHOT_NODES)
}

fn default_snapshot_depth() -> u32 {
    32
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DiagnosticsRequest {
    browser_id: String,
    page_id: String,
    #[serde(default)]
    include_all_console: bool,
    #[serde(default)]
    include_all_network: bool,
    #[serde(default)]
    since_cursor: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct NavigateRequest {
    browser_id: String,
    page_id: String,
    url: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ElementRequest {
    browser_id: String,
    page_id: String,
    element_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct InputTextRequest {
    browser_id: String,
    page_id: String,
    element_id: String,
    text: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SelectOptionRequest {
    browser_id: String,
    page_id: String,
    element_id: String,
    option: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SelectChoiceRequest {
    browser_id: String,
    page_id: String,
    element_id: String,
    choice_path: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SetValueRequest {
    browser_id: String,
    page_id: String,
    element_id: String,
    value: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct UploadFileRequest {
    browser_id: String,
    page_id: String,
    element_id: String,
    project_root: String,
    path: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyRequest {
    browser_id: String,
    page_id: String,
    key: BrowserKey,
}

pub(crate) fn handle_browser_operation(
    supervisor: &BrowserSupervisor,
    policy: &RunnerPolicy,
    operation: &RunnerBrowserOperation,
) -> CommandResult {
    let start = Instant::now();
    if operation.kind == RunnerBrowserOperationKind::Batch
        && operation.payload.len() > operation.kind.max_payload_bytes()
    {
        return ok_cmd(
            start,
            json!({"ok": false, "execution_state": "not_started",
            "error": BrowserError::not_started("invalid_request", "batch payload exceeds 256 KiB")}),
        );
    }
    let output = match operation.kind {
        RunnerBrowserOperationKind::Batch => {
            parse::<BatchRequest>(&operation.payload).and_then(|request| {
                let operations = resolve_batch_operations(policy, request.operations)?;
                supervisor
                    .batch(&request.browser_id, &request.page_id, &operations)
                    .map(|v| json!(v))
            })
        }
        RunnerBrowserOperationKind::ListBrowsers => {
            parse::<EmptyRequest>(&operation.payload).map(|_| {
                let browsers = supervisor.list_browsers();
                json!({
                    "count": browsers.len(),
                    "browsers": browsers,
                })
            })
        }
        RunnerBrowserOperationKind::ListPages => parse::<PagesRequest>(&operation.payload)
            .and_then(|request| {
                supervisor
                    .pages(&request.browser_id, request.limit)
                    .map(|pages| {
                        json!({
                            "count": pages.len(),
                            "pages": pages,
                        })
                    })
            }),
        RunnerBrowserOperationKind::Snapshot => parse::<SnapshotRequest>(&operation.payload)
            .and_then(|request| {
                supervisor
                    .snapshot_query(
                        &request.browser_id,
                        &request.page_id,
                        request.mode,
                        request
                            .max_nodes
                            .unwrap_or_else(default_snapshot_node_limit),
                        request.max_depth.unwrap_or_else(default_snapshot_depth),
                        request.node_offset.unwrap_or(0),
                        request.query.as_ref(),
                    )
                    .map(|v| json!(v))
            }),
        RunnerBrowserOperationKind::Screenshot => parse::<PageRequest>(&operation.payload)
            .and_then(|request| {
                supervisor
                    .screenshot(&request.browser_id, &request.page_id)
                    .map(|v| json!(v))
            }),
        RunnerBrowserOperationKind::Console => parse::<PageRequest>(&operation.payload)
            .and_then(|request| supervisor.console(&request.browser_id, &request.page_id)),
        RunnerBrowserOperationKind::Network => parse::<PageRequest>(&operation.payload)
            .and_then(|request| supervisor.network(&request.browser_id, &request.page_id)),
        RunnerBrowserOperationKind::Diagnostics => parse::<DiagnosticsRequest>(&operation.payload)
            .and_then(|request| {
                supervisor.diagnostics(
                    &request.browser_id,
                    &request.page_id,
                    request.include_all_console,
                    request.include_all_network,
                    request.since_cursor,
                )
            }),
        RunnerBrowserOperationKind::ClearDiagnostics => parse::<PageRequest>(&operation.payload)
            .and_then(|request| {
                supervisor
                    .clear_diagnostics(&request.browser_id, &request.page_id)
                    .map(|_| json!({}))
            }),
        RunnerBrowserOperationKind::DiscoverExternal => parse::<EmptyRequest>(&operation.payload)
            .and_then(|_| {
                supervisor
                    .discover_external()
                    .map(|values| json!({"attachments": values}))
            }),
        RunnerBrowserOperationKind::AttachExternal => parse::<AttachRequest>(&operation.payload)
            .and_then(|request| {
                supervisor
                    .attach_external(&request.attachment_id)
                    .map(|value| json!(value))
            }),
        RunnerBrowserOperationKind::LaunchManaged => parse::<ManagedRequest>(&operation.payload)
            .and_then(|request| {
                supervisor
                    .launch_managed(&request.profile)
                    .map(|value| json!(value))
            }),
        RunnerBrowserOperationKind::BeginUserHandoff => {
            parse::<BeginUserHandoffRequest>(&operation.payload).and_then(|request| {
                if !cfg!(any(target_os = "macos", windows)) || super::computer_session::configured()
                {
                    return Err(BrowserError::not_started(
                        "browser_user_handoff_unavailable",
                        "Exact native user handoff is unavailable on this Runner",
                    ));
                }
                supervisor.begin_user_handoff(
                    &request.browser_id,
                    &request.session_id,
                    &request.message_id,
                    |hint, fence| {
                        let bounds = hint.bounds.map(|b| (b.x, b.y, b.width, b.height));
                        let computer = super::computer::computer_runtime();
                        let surface = computer
                            .surface_for_process_window(hint.process_id, bounds)
                            .map_err(|m| {
                                BrowserError::not_started("browser_surface_unavailable", m)
                            })?;
                        if surface.get("minimized").and_then(serde_json::Value::as_bool) == Some(true) {
                            return Err(BrowserError::not_started(
                                "browser_surface_unavailable",
                                "Activate the minimized Browser window and observe a fresh surface before user handoff",
                            ));
                        }
                        let surface_id = surface
                            .get("surface_id")
                            .and_then(serde_json::Value::as_str)
                            .ok_or_else(|| {
                                BrowserError::not_started(
                                    "browser_surface_unavailable",
                                    "Exact surface is missing",
                                )
                            })?;
                        computer
                            .begin_browser_user_handoff(surface_id, fence)
                            .map_err(|m| {
                                BrowserError::not_started("browser_user_handoff_unavailable", m)
                            })?;
                        Ok(surface_id.to_owned())
                    },
                    Box::new(|fence| {
                        let _ =
                            super::computer::computer_runtime().cancel_browser_user_handoff(fence);
                    }),
                )
            })
        }
        RunnerBrowserOperationKind::FinishUserHandoff => {
            parse::<FinishUserHandoffRequest>(&operation.payload).and_then(|request| {
                supervisor
                    .finish_user_handoff(
                        &request.browser_id,
                        &request.session_id,
                        &request.handoff_fence,
                        |fence| {
                            super::computer::computer_runtime()
                                .finish_browser_user_handoff(fence)
                                .map_err(|m| BrowserError::not_started("stale_user_handoff", m))
                        },
                    )
                    .map(|_| json!({"browser_id": request.browser_id, "needs_snapshot": true}))
            })
        }
        RunnerBrowserOperationKind::ResolveSurface => parse::<BrowserRequest>(&operation.payload)
            .and_then(|request| {
                if super::computer_session::configured() {
                    return Err(BrowserError::not_started(
                        "browser_surface_unavailable",
                        "Browser and Computer belong to different native sessions",
                    ));
                }
                supervisor.with_native_window(&request.browser_id, |hint| {
                    let bounds = hint
                        .bounds
                        .map(|bounds| (bounds.x, bounds.y, bounds.width, bounds.height));
                    super::computer::computer_runtime()
                        .surface_for_process_window(hint.process_id, bounds)
                        .map_err(|message| {
                            BrowserError::not_started("browser_surface_unavailable", message)
                        })
                })
            }),
        RunnerBrowserOperationKind::Launch => parse::<EmptyRequest>(&operation.payload)
            .and_then(|_| supervisor.launch().map(|v| json!(v))),
        RunnerBrowserOperationKind::NewPage => parse::<BrowserRequest>(&operation.payload)
            .and_then(|request| supervisor.new_page(&request.browser_id).map(|v| json!(v))),
        RunnerBrowserOperationKind::Navigate => parse::<NavigateRequest>(&operation.payload)
            .and_then(|request| {
                supervisor
                    .navigate(&request.browser_id, &request.page_id, &request.url)
                    .map(|stability| json!({"stability": stability}))
            }),
        RunnerBrowserOperationKind::Reload => {
            parse::<PageRequest>(&operation.payload).and_then(|request| {
                supervisor
                    .reload(&request.browser_id, &request.page_id)
                    .map(|stability| json!({"stability": stability}))
            })
        }
        RunnerBrowserOperationKind::Click => {
            parse::<ElementRequest>(&operation.payload).and_then(|request| {
                supervisor
                    .click(&request.browser_id, &request.page_id, &request.element_id)
                    .map(|stability| json!({"stability": stability}))
            })
        }
        RunnerBrowserOperationKind::InputText => parse::<InputTextRequest>(&operation.payload)
            .and_then(|request| {
                supervisor
                    .input_text(
                        &request.browser_id,
                        &request.page_id,
                        &request.element_id,
                        &request.text,
                    )
                    .map(|stability| json!({"stability": stability}))
            }),
        RunnerBrowserOperationKind::SelectOption => {
            parse::<SelectOptionRequest>(&operation.payload).and_then(|request| {
                supervisor
                    .select_option(
                        &request.browser_id,
                        &request.page_id,
                        &request.element_id,
                        &request.option,
                    )
                    .map(|stability| json!({"stability": stability}))
            })
        }
        RunnerBrowserOperationKind::SelectChoice => {
            parse::<SelectChoiceRequest>(&operation.payload).and_then(|request| {
                supervisor
                    .select_choice(
                        &request.browser_id,
                        &request.page_id,
                        &request.element_id,
                        &request.choice_path,
                    )
                    .map(|stability| json!({"stability": stability}))
            })
        }
        RunnerBrowserOperationKind::SetDate => parse::<SetValueRequest>(&operation.payload)
            .and_then(|request| {
                supervisor
                    .set_date(
                        &request.browser_id,
                        &request.page_id,
                        &request.element_id,
                        &request.value,
                    )
                    .map(|stability| json!({"stability": stability}))
            }),
        RunnerBrowserOperationKind::SetValue => parse::<SetValueRequest>(&operation.payload)
            .and_then(|request| {
                supervisor
                    .set_value(
                        &request.browser_id,
                        &request.page_id,
                        &request.element_id,
                        &request.value,
                    )
                    .map(|stability| json!({"stability": stability}))
            }),
        RunnerBrowserOperationKind::UploadFile => parse::<UploadFileRequest>(&operation.payload)
            .and_then(|request| {
                let path = resolve_upload_path(policy, &request.project_root, &request.path)?;
                supervisor
                    .upload_file(
                        &request.browser_id,
                        &request.page_id,
                        &request.element_id,
                        &path,
                    )
                    .map(|stability| json!({"stability": stability}))
            }),
        RunnerBrowserOperationKind::Key => {
            parse::<KeyRequest>(&operation.payload).and_then(|request| {
                supervisor
                    .key(&request.browser_id, &request.page_id, request.key)
                    .map(|stability| json!({"stability": stability}))
            })
        }
        RunnerBrowserOperationKind::ClosePage => {
            parse::<PageRequest>(&operation.payload).and_then(|request| {
                supervisor
                    .close_page(&request.browser_id, &request.page_id)
                    .map(|_| json!({}))
            })
        }
        RunnerBrowserOperationKind::CloseBrowser => parse::<BrowserRequest>(&operation.payload)
            .and_then(|request| {
                supervisor
                    .close_browser(&request.browser_id)
                    .map(|_| json!({}))
            }),
    };

    let value = match output {
        Ok(mut result) if operation.kind == RunnerBrowserOperationKind::Batch => {
            let object = result.as_object_mut().expect("serialized batch receipt");
            let execution_state = object.remove("execution_state").expect("batch certainty");
            let error = object.remove("error");
            if let Some(error) = &error {
                object.insert(
                    "stopped_execution_state".into(),
                    error["execution_state"].clone(),
                );
            }
            json!({"ok": error.is_none(), "execution_state": execution_state, "result": result, "error": error})
        }
        Ok(result) => json!({
            "ok": true,
            "execution_state": ExecutionState::Completed,
            "result": result,
        }),
        Err(error) => json!({
            "ok": false,
            "execution_state": error.execution_state,
            "error": error,
        }),
    };
    ok_cmd(start, value)
}

const MAX_BROWSER_UPLOAD_FILE_BYTES: u64 = 32 * 1024 * 1024;

fn resolve_upload_path(
    policy: &RunnerPolicy,
    project_root: &str,
    relative_path: &str,
) -> BrowserResult<PathBuf> {
    if project_root.is_empty()
        || project_root.contains('\0')
        || relative_path.is_empty()
        || relative_path.len() > 4096
        || relative_path.contains('\0')
    {
        return Err(BrowserError::not_started(
            "invalid_upload_path",
            "Browser upload requires a non-empty project root and a NUL-free project-relative path within 4096 UTF-8 bytes",
        ));
    }
    let raw_root = Path::new(project_root);
    let raw_relative = Path::new(relative_path);
    if !raw_root.is_absolute()
        || raw_relative.is_absolute()
        || raw_relative
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(BrowserError::not_started(
            "invalid_upload_path",
            "Browser upload path must be a normal project-relative path",
        ));
    }
    let root = raw_root.canonicalize().map_err(|_| {
        BrowserError::not_started(
            "upload_project_unavailable",
            "Browser upload project root is unavailable",
        )
    })?;
    if !root.is_dir() || cwd_allowed(policy, &root).is_err() {
        return Err(BrowserError::not_started(
            "upload_project_denied",
            "Browser upload project root is outside Runner path policy",
        ));
    }
    let path = root.join(raw_relative).canonicalize().map_err(|_| {
        BrowserError::not_started(
            "upload_file_unavailable",
            "Browser upload file is unavailable",
        )
    })?;
    if !webcodex_runner_config::paths::path_is_within(&path, &root)
        || cwd_allowed(policy, &path).is_err()
    {
        return Err(BrowserError::not_started(
            "upload_path_escape",
            "Browser upload file resolves outside the authorized project root",
        ));
    }
    let canonical_relative = path.strip_prefix(&root).map_err(|_| {
        BrowserError::not_started(
            "upload_path_escape",
            "Browser upload file resolves outside the authorized project root",
        )
    })?;
    if webcodex_core::sensitive_paths::is_secret_path(relative_path)
        || webcodex_core::sensitive_paths::is_secret_path(
            canonical_relative.to_string_lossy().as_ref(),
        )
    {
        return Err(BrowserError::not_started(
            "upload_sensitive_path",
            "Browser upload refuses sensitive project paths",
        ));
    }
    let metadata = std::fs::metadata(&path).map_err(|_| {
        BrowserError::not_started(
            "upload_file_unavailable",
            "Browser upload file is unavailable",
        )
    })?;
    if !metadata.is_file() {
        return Err(BrowserError::not_started(
            "upload_file_invalid",
            "Browser upload source must be a regular file",
        ));
    }
    if metadata.len() > MAX_BROWSER_UPLOAD_FILE_BYTES {
        return Err(BrowserError::not_started(
            "upload_file_too_large",
            "Browser upload file exceeds the 32 MiB bound",
        ));
    }
    Ok(path)
}

fn parse<T: DeserializeOwned>(payload: &str) -> BrowserResult<T> {
    serde_json::from_str(payload).map_err(|error| {
        BrowserError::not_started(
            "invalid_request",
            format!("Browser operation payload is invalid: {error}"),
        )
    })
}

#[cfg(test)]
mod tests {
    mod batch;
    mod user_handoff;
    use super::*;
    use webcodex_core::runner_operation::RunnerBrowserOperationKind;

    #[test]
    fn unrelated_fields_fail_closed_before_effect() {
        let operation = RunnerBrowserOperation {
            kind: RunnerBrowserOperationKind::Launch,
            payload: r#"{"executable":"/tmp/chrome"}"#.to_string(),
            timeout_secs: 30,
        };
        let result = handle_browser_operation(
            &BrowserSupervisor::new(),
            &RunnerPolicy::default(),
            &operation,
        );
        let output: Value = serde_json::from_str(result.stdout.as_deref().unwrap()).unwrap();
        assert_eq!(output["ok"], false);
        assert_eq!(output["execution_state"], "not_started");
        assert_eq!(output["error"]["kind"], "invalid_request");
    }

    #[test]
    fn enhanced_browser_requests_preserve_legacy_payload_compatibility() {
        let legacy_snapshot = parse::<SnapshotRequest>(
            r#"{"browser_id":"browser_abcdefghijklmnop","page_id":"page_abcdefghijklmnop"}"#,
        )
        .unwrap();
        assert_eq!(legacy_snapshot.mode, SnapshotMode::Auto);
        assert_eq!(legacy_snapshot.max_nodes, None);
        assert_eq!(legacy_snapshot.max_depth, None);
        assert_eq!(legacy_snapshot.node_offset, None);

        let enhanced_snapshot = parse::<SnapshotRequest>(
            r#"{"browser_id":"browser_abcdefghijklmnop","page_id":"page_abcdefghijklmnop","mode":"interactive","max_nodes":48,"max_depth":10,"node_offset":256}"#,
        )
        .unwrap();
        assert_eq!(enhanced_snapshot.mode, SnapshotMode::Interactive);
        assert_eq!(enhanced_snapshot.max_nodes, Some(48));
        assert_eq!(enhanced_snapshot.max_depth, Some(10));
        assert_eq!(enhanced_snapshot.node_offset, Some(256));
        let query = parse::<SnapshotRequest>(r#"{"browser_id":"browser_fixture","page_id":"page_fixture","query":{"text":"学校","fields_only":true}}"#).unwrap().query.unwrap();
        assert_eq!(query.text.as_deref(), Some("学校"));
        assert!(query.fields_only);
        assert!(parse::<SnapshotRequest>(r#"{"browser_id":"browser_fixture","page_id":"page_fixture","query":{"selector":"div"}}"#).is_err());

        let legacy_diagnostics = parse::<DiagnosticsRequest>(
            r#"{"browser_id":"browser_abcdefghijklmnop","page_id":"page_abcdefghijklmnop"}"#,
        )
        .unwrap();
        assert_eq!(legacy_diagnostics.since_cursor, None);

        let delta_diagnostics = parse::<DiagnosticsRequest>(
            r#"{"browser_id":"browser_abcdefghijklmnop","page_id":"page_abcdefghijklmnop","since_cursor":42}"#,
        )
        .unwrap();
        assert_eq!(delta_diagnostics.since_cursor, Some(42));
    }

    #[test]
    fn upload_path_is_project_relative_bounded_and_regular() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        std::fs::create_dir_all(&root).unwrap();
        let resume = root.join("resume.pdf");
        std::fs::write(&resume, b"fixture").unwrap();

        let mut policy = RunnerPolicy::default();
        policy.allowed_roots = vec![root.clone()];

        let resolved =
            resolve_upload_path(&policy, root.to_string_lossy().as_ref(), "resume.pdf").unwrap();
        assert_eq!(resolved, resume.canonicalize().unwrap());

        std::fs::write(root.join(".env"), b"SECRET=value").unwrap();
        let sensitive =
            resolve_upload_path(&policy, root.to_string_lossy().as_ref(), ".env").unwrap_err();
        assert_eq!(sensitive.kind, "upload_sensitive_path");

        for denied in ["", "..\\outside.pdf", "../outside.pdf", "."] {
            assert!(resolve_upload_path(&policy, root.to_string_lossy().as_ref(), denied).is_err());
        }

        let missing =
            resolve_upload_path(&policy, root.to_string_lossy().as_ref(), "subdir").unwrap_err();
        assert_eq!(missing.kind, "upload_file_unavailable");

        std::fs::create_dir_all(root.join("subdir")).unwrap();
        let directory =
            resolve_upload_path(&policy, root.to_string_lossy().as_ref(), "subdir").unwrap_err();
        assert_eq!(directory.kind, "upload_file_invalid");

        let oversized_path = root.join("oversized.pdf");
        let file = std::fs::File::create(&oversized_path).unwrap();
        file.set_len(MAX_BROWSER_UPLOAD_FILE_BYTES + 1).unwrap();
        let oversized =
            resolve_upload_path(&policy, root.to_string_lossy().as_ref(), "oversized.pdf")
                .unwrap_err();
        assert_eq!(oversized.kind, "upload_file_too_large");
    }
}
