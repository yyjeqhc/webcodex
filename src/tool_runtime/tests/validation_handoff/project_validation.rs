use super::*;
use crate::tool_runtime::dispatch::DispatchContext;
use crate::tool_runtime::return_timing::ToolReturnTimingPolicy;
use webcodex_core::project_validation::*;

async fn setup(grace_ms: u64) -> ToolRuntime {
    let runtime = runtime_with_agent_project("project-validation")
        .with_validation_sync_wait(std::time::Duration::from_millis(grace_ms));
    register_agent(
        &runtime,
        "project-validation",
        None,
        RunnerCapabilities {
            async_shell_jobs: true,
            structured_validation_argv: true,
            structured_cargo_check_packages: true,
            project_validation_v1: true,
            project_validation_rust_clippy_v1: true,
            project_validation_rust_clippy_offline_v1: true,
            project_dependency_resolution_offline_v1: true,
            project_dependency_policy_v1: true,
            project_go_single_module_v1: true,
            project_validation_package_scope_v1: true,
            project_all_packages_v1: true,
            project_workspace_exclusions_v1: false,
            project_validation_test_options_v1: true,
            project_validation_python_pytest_v1: true,
            project_validation_python_ruff_v1: true,
            project_validation_node_tap_v1: true,
            project_validation_node_json_v1: true,
            structured_go_test_json: true,
            structured_go_test_tool: true,
            structured_go_test_packages: true,
            structured_cargo_test_count_assertion: true,
            structured_cargo_test_execution_policy: true,
            ..Default::default()
        },
    )
    .await;
    runtime
}
async fn reply_plan(
    runtime: &ToolRuntime,
    backend: &str,
    action: ProjectValidationAction,
) -> (crate::runner_protocol::RunnerRequest, String) {
    super::reply_project_validation_plan(
        runtime,
        "project-validation",
        "agent-proj",
        backend,
        action,
    )
    .await
}
fn call(action: ProjectValidationAction, session_id: Option<String>) -> ToolCall {
    call_with_scope(action, session_id, None)
}

fn call_with_scope(
    action: ProjectValidationAction,
    session_id: Option<String>,
    packages: Option<Vec<String>>,
) -> ToolCall {
    ToolCall::ProjectValidate {
        project: agent_test_project_id("project-validation"),
        session_id,
        cwd: None,
        action,
        adapter: None,
        scope: packages.map(|packages| ProjectValidationScope {
            packages,
            all_packages: false,
            exclude_packages: Vec::new(),
        }),
        dependency_policy: None,
        dependency_resolution_policy: None,
        test: None,
        timeout_secs: Some(60),
    }
}
#[tokio::test]
async fn project_validation_dispatcher_applies_trusted_handoff_cap() {
    let runtime = setup(1).await;
    let task = tokio::spawn({
        let runtime = runtime.clone();
        async move {
            runtime
                .dispatch_cargo_tool(
                    call(ProjectValidationAction::Check, None),
                    None,
                    Some(&auth_context(None, true)),
                    Some(4),
                )
                .await
        }
    });
    let (request, job_id) = reply_plan(&runtime, "rust", ProjectValidationAction::Check).await;
    let validation = request
        .job_context
        .as_ref()
        .and_then(|context| context.validation.as_ref())
        .expect("project validation metadata");
    assert_eq!(validation.sync_wait_secs, 4);
    assert_eq!(
        validation.effective_timeout_secs, 60,
        "trusted return policy must not shorten execution lifetime"
    );
    runtime
        .runner_registry
        .update_job(cargo_test_update(
            "project-validation",
            &request.request_id,
            &job_id,
            "running",
            "Checking project validation handoff\n",
            "",
            None,
            running_progress("check"),
            false,
        ))
        .await
        .unwrap();
    let result = task.await.unwrap();
    assert!(result.success, "{result:?}");
    assert!(
        matches!(
            result.output["execution_state"].as_str(),
            Some("queued" | "running")
        ),
        "handoff may race the Runner running update: {result:?}"
    );
    assert_eq!(result.output["sync_wait_secs"], 4);
    assert_eq!(result.output["effective_timeout_secs"], 60);
    assert_eq!(
        result.output["continuation"]["arguments"]["items"][0]["job_id"],
        job_id
    );
}

#[tokio::test]
async fn project_validation_governance_preserves_trusted_handoff_cap() {
    let runtime = setup(1).await;
    let task = tokio::spawn({
        let runtime = runtime.clone();
        async move {
            let auth = auth_context(None, true);
            let (result, _, _) = runtime
                .dispatch_canonical(
                    call(ProjectValidationAction::Check, None),
                    DispatchContext {
                        return_timing: ToolReturnTimingPolicy::handoff_max_secs(4),
                        ..DispatchContext::internal(
                            Some(&auth),
                            crate::tool_runtime::sessions::SessionTransport::Api,
                            None,
                        )
                    },
                )
                .await;
            result
        }
    });

    let (request, job_id) = reply_plan(&runtime, "rust", ProjectValidationAction::Check).await;
    let validation = request
        .job_context
        .as_ref()
        .and_then(|context| context.validation.as_ref())
        .expect("project validation metadata");
    assert_eq!(
        validation.sync_wait_secs, 4,
        "trusted return policy must reach project_validate through governance and routing"
    );
    assert_eq!(
        validation.effective_timeout_secs, 60,
        "return timing must not shorten project validation execution lifetime"
    );

    runtime
        .runner_registry
        .update_job(cargo_test_update(
            "project-validation",
            &request.request_id,
            &job_id,
            "running",
            "Checking project validation governance handoff\n",
            "",
            None,
            running_progress("check"),
            false,
        ))
        .await
        .unwrap();

    let result = task.await.unwrap();
    assert!(result.success, "{result:?}");
    assert_eq!(result.output["sync_wait_secs"], 4);
    assert_eq!(result.output["effective_timeout_secs"], 60);
    assert_eq!(
        result.output["continuation"]["arguments"]["items"][0]["job_id"],
        job_id
    );
}

#[tokio::test]
async fn project_validation_fast_rust_check_records_resolved_evidence() {
    let runtime = setup(500).await;
    let session = runtime
        .sessions
        .start_session(Some(agent_test_project_id("project-validation")), None);
    let task = tokio::spawn({
        let runtime = runtime.clone();
        let id = session.session_id.clone();
        async move {
            runtime
                .dispatch_with_auth(
                    call(ProjectValidationAction::Check, Some(id)),
                    Some(&auth_context(None, true)),
                )
                .await
        }
    });
    // Registered path /tmp/agent-proj need not exist on the Server. Only the
    // Runner's planning response supplies the recipe; Server never probes it.
    let (request, job_id) = reply_plan(&runtime, "rust", ProjectValidationAction::Check).await;
    let metadata = request
        .job_context
        .as_ref()
        .unwrap()
        .validation
        .as_ref()
        .unwrap();
    assert_eq!(metadata.tool, "project_validate");
    assert_eq!(metadata.adapter, "cargo_check");
    assert!(metadata.is_valid());
    runtime
        .runner_registry
        .update_job(cargo_test_update(
            "project-validation",
            &request.request_id,
            &job_id,
            "completed",
            "",
            "Finished dev profile\n",
            Some(0),
            completed_progress(),
            true,
        ))
        .await
        .unwrap();
    let result = task.await.unwrap();
    assert!(result.success, "{:?}", result);
    assert_eq!(
        result.output["source_state"]["observed_mutation_fence"],
        "uncrossed"
    );
    assert_eq!(result.output["source_state"]["freshness"], "unproven");
    assert!(result.output.get("backend").is_none());
    assert!(result.output.get("action").is_none());
    assert!(result.output.get("diagnostics").is_none());
    assert_eq!(result.output["adapter"], "cargo_check");
    assert_model_cargo_result_matches_schema("project_validate", &result);
    assert!(runtime.runner_registry.list_jobs(Some(10)).await.is_empty());
    let summary = runtime
        .sessions
        .summary(&session.session_id, Some(50))
        .unwrap();
    let validation = validation_summary_for_session(&summary);
    assert_eq!(validation["status"], "passed", "{validation}");
    assert_eq!(
        validation["latest"]["identity"],
        "target:f9d553ae448eadebf9aaae0e"
    );
}
#[tokio::test]
async fn project_validation_pending_returns_same_job_and_unproven_go_count_fails_closed() {
    let runtime = setup(1).await;
    let task = tokio::spawn({
        let runtime = runtime.clone();
        async move {
            runtime
                .dispatch_with_auth(
                    call(ProjectValidationAction::Test, None),
                    Some(&auth_context(None, true)),
                )
                .await
        }
    });
    let (request, job_id) = reply_plan(&runtime, "go", ProjectValidationAction::Test).await;
    let result = task.await.unwrap();
    assert!(result.success, "{:?}", result);
    assert_eq!(result.output["execution_state"], "pending");
    assert_eq!(
        result.output["continuation"]["arguments"]["items"][0]["job_id"],
        job_id
    );
    assert_model_cargo_result_matches_schema("project_validate", &result);
    assert!(probe_patch_agent_request(&runtime, "project-validation")
        .await
        .is_none());
    runtime
        .runner_registry
        .update_job(cargo_test_update(
            "project-validation",
            &request.request_id,
            &job_id,
            "completed",
            "{\"Action\":\"pass\",\"Package\":\"example/pkg\"}\n",
            "",
            Some(0),
            completed_progress(),
            true,
        ))
        .await
        .unwrap();
    let status = runtime
        .query_job_status_for_auth(&job_id, None)
        .await
        .unwrap();
    let status_validation = status.validation.unwrap().into_value();
    assert_eq!(status_validation["passed"], false, "{status_validation:?}");
    assert_eq!(
        status_validation["test_count_assertion"]["status"],
        "unproven"
    );
    assert_eq!(
        status_validation["test_count_assertion"]["reason_code"],
        "test_count_unproven"
    );
}
#[tokio::test]
async fn project_validation_capability_mismatch_starts_nothing() {
    let runtime = runtime_with_agent_project("project-validation");
    register_agent(
        &runtime,
        "project-validation",
        None,
        RunnerCapabilities::default(),
    )
    .await;
    let result = runtime
        .dispatch_with_auth(
            call(ProjectValidationAction::Check, None),
            Some(&auth_context(None, true)),
        )
        .await;
    assert!(!result.success);
    assert!(result.error.unwrap().contains("project_validation_v1"));
    assert!(runtime.runner_registry.list_jobs(Some(10)).await.is_empty());
    assert!(probe_patch_agent_request(&runtime, "project-validation")
        .await
        .is_none());
}

#[tokio::test]
async fn project_validation_scoped_rust_check_preserves_scope_in_job_metadata() {
    let runtime = setup(500).await;
    let task = tokio::spawn({
        let runtime = runtime.clone();
        async move {
            runtime
                .dispatch_with_auth(
                    call_with_scope(
                        ProjectValidationAction::Check,
                        None,
                        Some(vec!["package-b".into(), "package-a".into()]),
                    ),
                    Some(&auth_context(None, true)),
                )
                .await
        }
    });
    let (request, job_id) = reply_plan(&runtime, "rust", ProjectValidationAction::Check).await;
    let metadata = request
        .job_context
        .as_ref()
        .unwrap()
        .validation
        .as_ref()
        .unwrap();
    assert_eq!(metadata.tool, "project_validate");
    assert_eq!(metadata.adapter, "cargo_check");
    assert_eq!(
        metadata.steps[0].args,
        [
            "check",
            "--all-targets",
            "-p",
            "package-a",
            "-p",
            "package-b"
        ]
    );
    assert_eq!(
        metadata
            .project_validation
            .as_ref()
            .unwrap()
            .request
            .scope
            .as_ref()
            .unwrap()
            .packages,
        ["package-b", "package-a"]
    );
    assert_ne!(
        metadata.validation_target_id.as_deref(),
        Some("target:f9d553ae448eadebf9aaae0e")
    );
    runtime
        .runner_registry
        .update_job(cargo_test_update(
            "project-validation",
            &request.request_id,
            &job_id,
            "completed",
            "",
            "Finished dev profile\n",
            Some(0),
            completed_progress(),
            true,
        ))
        .await
        .unwrap();
    let result = task.await.unwrap();
    assert!(result.success, "{result:?}");
}

#[tokio::test]
async fn project_validation_package_scope_requires_additive_runner_capability() {
    let runtime = runtime_with_agent_project("project-validation");
    register_agent(
        &runtime,
        "project-validation",
        None,
        RunnerCapabilities {
            async_shell_jobs: true,
            structured_validation_argv: true,
            project_validation_v1: true,
            project_validation_rust_clippy_v1: true,
            project_validation_package_scope_v1: false,
            project_all_packages_v1: false,
            project_workspace_exclusions_v1: false,
            ..Default::default()
        },
    )
    .await;
    let result = runtime
        .dispatch_with_auth(
            call_with_scope(
                ProjectValidationAction::Check,
                None,
                Some(vec!["package-a".into()]),
            ),
            Some(&auth_context(None, true)),
        )
        .await;
    assert!(!result.success);
    assert!(result
        .error
        .unwrap()
        .contains("project_validation_package_scope_v1"));
    assert!(runtime.runner_registry.list_jobs(Some(10)).await.is_empty());
    assert!(probe_patch_agent_request(&runtime, "project-validation")
        .await
        .is_none());
}

#[tokio::test]
async fn project_validation_all_packages_requires_additive_runner_capability() {
    let runtime = runtime_with_agent_project("project-validation");
    register_agent(
        &runtime,
        "project-validation",
        None,
        RunnerCapabilities {
            async_shell_jobs: true,
            structured_validation_argv: true,
            project_validation_v1: true,
            project_validation_rust_clippy_v1: true,
            project_validation_package_scope_v1: true,
            project_all_packages_v1: false,
            project_workspace_exclusions_v1: false,
            ..Default::default()
        },
    )
    .await;

    let mut call = call(ProjectValidationAction::Check, None);
    let ToolCall::ProjectValidate { scope, .. } = &mut call else {
        unreachable!()
    };
    *scope = Some(ProjectValidationScope {
        packages: Vec::new(),
        all_packages: true,
        exclude_packages: Vec::new(),
    });

    let result = runtime
        .dispatch_with_auth(call, Some(&auth_context(None, true)))
        .await;
    assert!(!result.success);
    assert!(result.error.unwrap().contains("project_all_packages_v1"));
    assert!(runtime.runner_registry.list_jobs(Some(10)).await.is_empty());
    assert!(probe_patch_agent_request(&runtime, "project-validation")
        .await
        .is_none());
}

#[tokio::test]
async fn project_validation_workspace_exclusion_requires_additive_runner_capability() {
    let runtime = runtime_with_agent_project("project-validation");
    register_agent(
        &runtime,
        "project-validation",
        None,
        RunnerCapabilities {
            async_shell_jobs: true,
            structured_validation_argv: true,
            project_validation_v1: true,
            project_validation_rust_clippy_v1: true,
            project_validation_package_scope_v1: true,
            project_all_packages_v1: true,
            project_workspace_exclusions_v1: false,
            ..Default::default()
        },
    )
    .await;
    let mut scoped = call(ProjectValidationAction::Check, None);
    let ToolCall::ProjectValidate { scope, .. } = &mut scoped else {
        unreachable!()
    };
    *scope = Some(ProjectValidationScope {
        packages: Vec::new(),
        all_packages: true,
        exclude_packages: vec!["package-b".into()],
    });

    let result = runtime
        .dispatch_with_auth(scoped, Some(&auth_context(None, true)))
        .await;
    assert!(!result.success);
    assert!(result
        .error
        .unwrap()
        .contains("project_workspace_exclusions_v1"));
    assert!(runtime.runner_registry.list_jobs(Some(10)).await.is_empty());
    assert!(probe_patch_agent_request(&runtime, "project-validation")
        .await
        .is_none());
}

fn call_with_test(test: ProjectValidationTestOptions) -> ToolCall {
    let mut call = call(ProjectValidationAction::Test, None);
    if let ToolCall::ProjectValidate { test: options, .. } = &mut call {
        *options = Some(test);
    }
    call
}

#[tokio::test]
async fn project_validation_test_options_reject_before_any_plan_on_old_runner() {
    let runtime = runtime_with_agent_project("project-validation");
    register_agent(
        &runtime,
        "project-validation",
        None,
        RunnerCapabilities {
            async_shell_jobs: true,
            structured_validation_argv: true,
            project_validation_v1: true,
            project_validation_rust_clippy_v1: true,
            project_validation_package_scope_v1: true,
            project_all_packages_v1: true,
            project_workspace_exclusions_v1: false,
            ..Default::default()
        },
    )
    .await;
    for test in [
        ProjectValidationTestOptions::default(),
        ProjectValidationTestOptions {
            filter: Some("selected".into()),
            ..Default::default()
        },
        ProjectValidationTestOptions {
            require_tests: Some(false),
            ..Default::default()
        },
        ProjectValidationTestOptions {
            min_tests: Some(3),
            ..Default::default()
        },
    ] {
        let result = runtime
            .dispatch_with_auth(call_with_test(test), Some(&auth_context(None, true)))
            .await;
        assert!(!result.success);
        assert!(
            result
                .error
                .as_deref()
                .unwrap()
                .contains("project_validation_test_options_v1"),
            "{result:?}"
        );
        assert!(runtime.runner_registry.list_jobs(Some(10)).await.is_empty());
        assert!(probe_patch_agent_request(&runtime, "project-validation")
            .await
            .is_none());
    }
}

#[tokio::test]
async fn project_validation_filtered_test_count_policy_survives_same_job_handoff() {
    for (backend, filter, stdout, minimum, required, expected) in [
        ("rust", "selected", "running 2 tests\ntest selected_one ... ok\ntest selected_two ... ok\ntest result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n", Some(3), true, false),
        ("go", "^Test", "{\"Action\":\"run\",\"Package\":\"example/pkg\",\"Test\":\"TestOne\"}\n{\"Action\":\"pass\",\"Package\":\"example/pkg\",\"Test\":\"TestOne\"}\n{\"Action\":\"run\",\"Package\":\"example/pkg\",\"Test\":\"TestTwo\"}\n{\"Action\":\"pass\",\"Package\":\"example/pkg\",\"Test\":\"TestTwo\"}\n{\"Action\":\"pass\",\"Package\":\"example/pkg\"}\n", Some(3), false, false),
        ("rust", "absent", "running 0 tests\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 2 filtered out\n", None, false, true),
        ("rust", "selected", "running 1 test\ntest selected_one ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n", Some(1), true, true),
    ] {
        let runtime = setup(1).await;
        let task = tokio::spawn({ let runtime = runtime.clone(); async move {
            runtime.dispatch_with_auth(call_with_test(ProjectValidationTestOptions {
                filter:Some(filter.into()), require_tests:Some(required), min_tests:minimum,
            }), Some(&auth_context(None,true))).await
        }});
        let (request, job_id) = reply_plan(&runtime, backend, ProjectValidationAction::Test).await;
        let metadata = request.job_context.as_ref().unwrap().validation.as_ref().unwrap();
        assert_eq!(metadata.minimum_tests, minimum);
        assert_eq!(metadata.require_tests, Some(required));
        assert!(metadata.steps[0].args.iter().any(|arg| arg==filter));
        let encoded = serde_json::to_vec(metadata).unwrap();
        assert_eq!(serde_json::from_slice::<crate::runner_protocol::ShellJobValidationMetadata>(&encoded).unwrap(), *metadata);
        let pending = task.await.unwrap();
        assert_eq!(pending.output["continuation"]["arguments"]["items"][0]["job_id"], job_id);
        runtime.runner_registry.update_job(cargo_test_update("project-validation", &request.request_id, &job_id,
            "completed", stdout, "", Some(0), completed_progress(), true)).await.unwrap();
        let status = runtime.query_job_status_for_auth(&job_id, None).await.unwrap();
    let status_validation = status.validation.unwrap().into_value();
        assert_eq!(status_validation["passed"], expected, "backend={backend} {status_validation:?}");
        assert!(probe_patch_agent_request(&runtime, "project-validation").await.is_none());
    }
}

#[tokio::test]
async fn project_validation_rejects_test_policy_on_non_test_before_planning() {
    let runtime = setup(1).await;
    let mut call = call_with_test(ProjectValidationTestOptions::default());
    if let ToolCall::ProjectValidate { action, .. } = &mut call {
        *action = ProjectValidationAction::Check;
    }
    let result = runtime
        .dispatch_with_auth(call, Some(&auth_context(None, true)))
        .await;
    assert!(!result.success);
    assert!(result.error.as_deref().unwrap().contains("action=test"));
    assert!(probe_patch_agent_request(&runtime, "project-validation")
        .await
        .is_none());
}

#[tokio::test]
async fn quality_policy_accepts_materialized_project_validation_job_but_not_unknown_fence() {
    use webcodex_validation::{required_project_validation_evidence, RequiredValidationStatus};
    for external_writer in [false, true] {
        let runtime = setup(1).await;
        let project = agent_test_project_id("project-validation");
        let session = runtime.sessions.start_session(Some(project.clone()), None);
        let writer = external_writer.then(|| runtime.validation_sources.begin(&project).unwrap());
        let task = tokio::spawn({
            let runtime = runtime.clone();
            let id = session.session_id.clone();
            async move {
                let mut request = call(ProjectValidationAction::Test, Some(id));
                if let ToolCall::ProjectValidate { adapter, .. } = &mut request {
                    *adapter = Some(ProjectValidationAdapter::Rust);
                }
                runtime
                    .dispatch_with_auth(request, Some(&auth_context(None, true)))
                    .await
            }
        });
        let (request, job_id) = reply_plan(&runtime, "rust", ProjectValidationAction::Test).await;
        let pending = task.await.unwrap();
        assert_eq!(pending.output["execution_state"], "pending");
        runtime.runner_registry.update_job(cargo_test_update(
            "project-validation", &request.request_id, &job_id, "completed",
            "running 2 tests\ntest one ... ok\ntest two ... ok\ntest result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n",
            "", Some(0), completed_progress(), true,
        )).await.unwrap();
        let summary = runtime.sessions.summary(&session.session_id, None).unwrap();
        let _ = runtime
            .validation_summary_for_session_with_jobs(&summary, 50, Some(&auth_context(None, true)))
            .await;
        let reconciled = runtime.refresh_validation_source_summary(
            &runtime.sessions.summary(&session.session_id, None).unwrap(),
        );
        assert_eq!(
            required_project_validation_evidence(
                &reconciled,
                ProjectValidationAdapter::Rust,
                ProjectValidationAction::Test,
                Some(2)
            ),
            if external_writer {
                RequiredValidationStatus::UnknownFence
            } else {
                RequiredValidationStatus::Satisfied
            },
            "{:?}",
            reconciled.events
        );
        drop(writer);
    }
}

#[tokio::test]
async fn project_validation_readonly_adapters_preserve_source_fence_through_handoff() {
    for (backend, action, adapter, stdout) in [
        ("rust", ProjectValidationAction::FormatCheck, "cargo_fmt", ""),
        ("rust", ProjectValidationAction::Test, "cargo_test", "running 1 test\ntest example ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n"),
        ("go", ProjectValidationAction::Check, "go_vet", ""),
        ("go", ProjectValidationAction::Test, "go_test", "{\"Action\":\"run\",\"Package\":\"example/pkg\",\"Test\":\"TestOne\"}\n{\"Action\":\"pass\",\"Package\":\"example/pkg\",\"Test\":\"TestOne\"}\n{\"Action\":\"pass\",\"Package\":\"example/pkg\"}\n"),
        ("python", ProjectValidationAction::Test, "python:pytest:test", "1 passed in 0.01s\n"),
        ("node", ProjectValidationAction::Test, "node:tap:test",
            "TAP version 13\n# Subtest: example\nok 1 - example\n1..1\n# tests 1\n# suites 0\n# pass 1\n# fail 0\n# cancelled 0\n# skipped 0\n# todo 0\n# duration_ms 5.0\n"),
        ("python", ProjectValidationAction::Check, "python:ruff:check", ""),
        ("python", ProjectValidationAction::FormatCheck, "python:ruff:format", "1 file already formatted\n"),
    ] {
        for external_writer in [false, true] {
            let runtime = setup(1).await;
            let project = agent_test_project_id("project-validation");
            let session = runtime.sessions.start_session(Some(project.clone()), None);
            let before = runtime.validation_sources.capture(&project).unwrap();
            let writer = external_writer.then(|| runtime.validation_sources.begin(&project).unwrap());
            let task = tokio::spawn({
                let runtime = runtime.clone();
                let id = session.session_id.clone();
                async move { runtime.dispatch_with_auth(call(action, Some(id)), Some(&auth_context(None, true))).await }
            });
            let (request, job_id) = reply_plan(&runtime, backend, action).await;
            let metadata = request.job_context.as_ref().unwrap().validation.as_ref().unwrap();
            assert_eq!(metadata.adapter, adapter);
            assert_eq!(metadata.source_fence.as_ref().unwrap().quiescent, !external_writer);
            let pending = task.await.unwrap();
            assert_eq!(pending.output["execution_state"], "pending");
            assert_eq!(pending.output["continuation"]["arguments"]["items"][0]["job_id"], job_id);
            runtime.runner_registry.update_job(cargo_test_update(
                "project-validation", &request.request_id, &job_id, "completed", stdout, "", Some(0), completed_progress(), true,
            )).await.unwrap();
            let status = runtime.query_job_status_for_auth(&job_id, None).await.unwrap();
    let status_validation = status.validation.unwrap().into_value();
            assert_eq!(status_validation["source_state"]["observed_mutation_fence"], if external_writer { "unknown" } else { "uncrossed" }, "{status_validation:?}");
            assert_eq!(status_validation["passed"], true, "{status_validation:?}");
            let summary = runtime.sessions.summary(&session.session_id, None).unwrap();
            let _ = runtime.validation_summary_for_session_with_jobs(&summary, 50, Some(&auth_context(None, true))).await;
            let reconciled = runtime.sessions.summary(&session.session_id, None).unwrap();
            let terminal = reconciled.events.iter().filter(|event| event.kind == "validation_job_terminal" && event.job_id.as_deref() == Some(job_id.as_str())).collect::<Vec<_>>();
            assert_eq!(terminal.len(), 1, "adapter={adapter}");
            assert_eq!(terminal[0].tool_name, "project_validate");
            assert_eq!(terminal[0].validation_output_summary.as_ref().unwrap()["adapter"], adapter);
            let encoded = serde_json::to_value(terminal[0]).unwrap();
            assert!(encoded.to_string().contains(if external_writer { "unknown" } else { "uncrossed" }), "{encoded}");
            let after = runtime.validation_sources.capture(&project).unwrap();
            assert_eq!(after.generation, before.generation + u64::from(external_writer));
            assert!(probe_patch_agent_request(&runtime, "project-validation").await.is_none());
            drop(writer);
        }
    }
}

#[tokio::test]
async fn project_validation_python_pytest_success_and_count_failures_record_session_evidence() {
    for (stdout, exit, options, expected) in [
        ("==== 2 passed in 0.01s ====\n", 0, None, true),
        ("==== 1 failed, 1 passed in 0.01s ====\n", 1, None, false),
        ("no tests ran in 0.01s\n", 5, None, false),
        ("==== 2 skipped in 0.01s ====\n", 0, None, false),
        (
            "==== 2 skipped in 0.01s ====\n",
            0,
            Some(ProjectValidationTestOptions {
                require_tests: Some(false),
                ..Default::default()
            }),
            true,
        ),
        (
            "==== 2 passed in 0.01s ====\n",
            0,
            Some(ProjectValidationTestOptions {
                min_tests: Some(3),
                ..Default::default()
            }),
            false,
        ),
        ("progress without summary\n", 0, None, false),
        (
            "progress without summary\n",
            0,
            Some(ProjectValidationTestOptions {
                require_tests: Some(false),
                ..Default::default()
            }),
            true,
        ),
        ("==== 1 error in 0.01s ====\n", 2, None, false),
        ("==== 1 failed, 1 passed in 0.01s ====\n", 0, None, false),
        ("==== 1 passed in 0.01s ====\n", 5, None, false),
    ] {
        let runtime = setup(500).await;
        let session = runtime
            .sessions
            .start_session(Some(agent_test_project_id("project-validation")), None);
        let mut tool = call(
            ProjectValidationAction::Test,
            Some(session.session_id.clone()),
        );
        if let ToolCall::ProjectValidate { adapter, test, .. } = &mut tool {
            *adapter = Some(ProjectValidationAdapter::Python);
            *test = options;
        }
        let task = tokio::spawn({
            let runtime = runtime.clone();
            async move {
                runtime
                    .dispatch_with_auth(tool, Some(&auth_context(None, true)))
                    .await
            }
        });
        let (request, job_id) = reply_plan(&runtime, "python", ProjectValidationAction::Test).await;
        let metadata = request
            .job_context
            .as_ref()
            .unwrap()
            .validation
            .as_ref()
            .unwrap();
        assert!(metadata.is_valid());
        assert_eq!(metadata.adapter, "python:pytest:test");
        runtime
            .runner_registry
            .update_job(cargo_test_update(
                "project-validation",
                &request.request_id,
                &job_id,
                if exit == 0 { "completed" } else { "failed" },
                stdout,
                "",
                Some(exit),
                completed_progress(),
                true,
            ))
            .await
            .unwrap();
        let result = task.await.unwrap();
        assert_eq!(result.success, expected, "{result:?}");
        assert_eq!(result.output["backend"], "python");
        assert_eq!(result.output["adapter"], "python:pytest:test");
        if exit != 0 {
            assert_eq!(result.output["exit_code"], exit);
        }
        assert_model_cargo_result_matches_schema("project_validate", &result);
        let summary = runtime
            .sessions
            .summary(&session.session_id, Some(50))
            .unwrap();
        let validation = validation_summary_for_session(&summary);
        assert_eq!(
            validation["status"],
            if exit != 0 {
                "failed"
            } else if expected {
                "passed"
            } else {
                "inconclusive"
            },
            "{validation}"
        );
    }
}

#[tokio::test]
async fn project_validation_python_pytest_handoff_observes_same_job_and_cancelled_evidence() {
    for cancel in [false, true] {
        let runtime = setup(1).await;
        let task = tokio::spawn({
            let runtime = runtime.clone();
            async move {
                runtime
                    .dispatch_with_auth(
                        call(ProjectValidationAction::Test, None),
                        Some(&auth_context(None, true)),
                    )
                    .await
            }
        });
        let (request, job_id) = reply_plan(&runtime, "python", ProjectValidationAction::Test).await;
        let result = task.await.unwrap();
        assert_eq!(result.output["execution_state"], "pending");
        assert_eq!(
            result.output["continuation"]["arguments"]["items"][0]["job_id"],
            job_id
        );
        assert_model_cargo_result_matches_schema("project_validate", &result);
        runtime
            .runner_registry
            .update_job(cargo_test_update(
                "project-validation",
                &request.request_id,
                &job_id,
                if cancel { "stopped" } else { "completed" },
                "1 passed in 0.01s\n",
                "",
                Some(if cancel { -1 } else { 0 }),
                completed_progress(),
                true,
            ))
            .await
            .unwrap();
        let status = runtime
            .query_job_status_for_auth(&job_id, None)
            .await
            .unwrap();
        let status_validation = status.validation.unwrap().into_value();
        if cancel {
            assert_eq!(status_validation["state"], "cancelled");
            assert!(status_validation["tests_run_count"].is_null());
        } else {
            assert_eq!(status_validation["passed"], true);
            assert_eq!(status_validation["tests_run_count"], 1);
        }
        assert!(probe_patch_agent_request(&runtime, "project-validation")
            .await
            .is_none());
    }
}

#[tokio::test]
async fn project_validation_python_pytest_old_runner_rejects_before_planning() {
    let runtime = runtime_with_agent_project("project-validation");
    register_agent(
        &runtime,
        "project-validation",
        None,
        RunnerCapabilities {
            project_validation_v1: true,
            project_validation_rust_clippy_v1: true,
            ..Default::default()
        },
    )
    .await;
    let mut tool = call(ProjectValidationAction::Test, None);
    if let ToolCall::ProjectValidate { adapter, .. } = &mut tool {
        *adapter = Some(ProjectValidationAdapter::Python);
    }
    let result = runtime
        .dispatch_with_auth(tool, Some(&auth_context(None, true)))
        .await;
    assert!(!result.success);
    assert!(result
        .error
        .unwrap()
        .contains("project_validation_python_pytest_v1"));
    assert!(probe_patch_agent_request(&runtime, "project-validation")
        .await
        .is_none());
    assert!(runtime.runner_registry.list_jobs(Some(10)).await.is_empty());
}

#[tokio::test]
async fn project_validation_all_packages_dispatches_and_completes_same_wire_job() {
    for action in [
        ProjectValidationAction::Check,
        ProjectValidationAction::Test,
    ] {
        let runtime = setup(1).await;
        let mut request_call = call(action, None);
        let ToolCall::ProjectValidate { scope, .. } = &mut request_call else {
            unreachable!()
        };
        *scope = Some(ProjectValidationScope {
            packages: Vec::new(),
            all_packages: true,
            exclude_packages: Vec::new(),
        });
        let task = tokio::spawn({
            let runtime = runtime.clone();
            async move {
                runtime
                    .dispatch_with_auth(request_call, Some(&auth_context(None, true)))
                    .await
            }
        });
        let (request, job_id) = reply_plan(&runtime, "rust", action).await;
        assert_eq!(request.kind, "start_validation_job");
        assert_eq!(request.job_id.as_deref(), Some(job_id.as_str()));
        assert!(request.decode_operation().is_ok());
        let metadata = request
            .job_context
            .as_ref()
            .unwrap()
            .validation
            .as_ref()
            .unwrap();
        assert!(metadata.is_valid());
        assert!(metadata.steps[0]
            .args
            .iter()
            .any(|arg| arg == "--workspace"));
        assert!(
            metadata
                .project_validation
                .as_ref()
                .unwrap()
                .request
                .scope
                .as_ref()
                .unwrap()
                .all_packages
        );
        let pending = task.await.unwrap();
        assert_eq!(
            pending.output["continuation"]["arguments"]["items"][0]["job_id"],
            job_id
        );
        let mut running = cargo_test_update(
            "project-validation",
            &request.request_id,
            &job_id,
            "running",
            "",
            "",
            None,
            running_progress(action.kind()),
            false,
        );
        running.activity = Some(ShellJobActivity {
            state: ShellJobActivityState::Working,
            phase: ShellJobActivityPhase::CargoCompiling,
            source: ShellJobActivitySource::CargoOutput,
        });
        runtime.runner_registry.update_job(running).await.unwrap();
        let stdout = if action == ProjectValidationAction::Test {
            "running 1 test\ntest selected ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n"
        } else {
            ""
        };
        runtime
            .runner_registry
            .update_job(cargo_test_update(
                "project-validation",
                &request.request_id,
                &job_id,
                "completed",
                stdout,
                "",
                Some(0),
                completed_progress(),
                true,
            ))
            .await
            .unwrap();
        let status = runtime
            .query_job_status_for_auth(&job_id, None)
            .await
            .unwrap();
        let status_validation = status.validation.unwrap().into_value();
        assert_eq!(status_validation["passed"], true, "{status_validation:?}");
        assert!(probe_patch_agent_request(&runtime, "project-validation")
            .await
            .is_none());
    }
}

#[tokio::test]
async fn project_validation_mismatched_evidence_profile_starts_nothing() {
    for (backend, identity) in [
        ("rust", "cargo_test"),
        ("rust", "go_vet"),
        ("go", "cargo_check"),
        ("python", "cargo_test"),
        ("rust", "unknown_check"),
    ] {
        let runtime = setup(1).await;
        let task = tokio::spawn({
            let runtime = runtime.clone();
            async move {
                runtime
                    .dispatch_with_auth(
                        call(ProjectValidationAction::Check, None),
                        Some(&auth_context(None, true)),
                    )
                    .await
            }
        });
        let request = wait_for_patch_agent_request(&runtime, "project-validation").await;
        assert_eq!(request.kind, "plan_project_validation");
        let semantic: ProjectValidationRequest =
            serde_json::from_str(request.content.as_deref().unwrap()).unwrap();
        let operation = webcodex_validation::project_validation_operation(
            "rust",
            webcodex_validation::SemanticCheck::Check,
            None,
            false,
        )
        .unwrap();
        let plan = ProjectValidationPlan {
            provenance: ProjectValidationProvenance {
                request: semantic,
                backend: backend.into(),
                recipe_root: ".".into(),
                root_digest: "a".repeat(64),
                manifest_digest: "b".repeat(64),
                invocation_digest: "c".repeat(64),
            },
            adapter: identity.into(),
            step: operation.build_readonly_plan().unwrap().structured_step,
            validation_target_id: operation.validation_target_id(Some(".")).unwrap(),
        };
        complete_sync_shell_lifecycle(
            &runtime,
            "project-validation",
            request.request_id,
            ShellCommandExecutionState::Completed,
            Some(0),
            &serde_json::to_string(&ProjectValidationPlanningResult::Ready { plan }).unwrap(),
            "",
            None,
        )
        .await;
        let result = task.await.unwrap();
        assert!(!result.success, "{backend}/{identity}");
        assert!(runtime.runner_registry.list_jobs(Some(10)).await.is_empty());
        assert!(probe_patch_agent_request(&runtime, "project-validation")
            .await
            .is_none());
    }
}

#[tokio::test]
async fn node_json_project_validation_handoff_owns_counts_and_keeps_freshness_unproven() {
    use webcodex_core::validation_evidence::CargoTestCountEvidenceStatus;
    use webcodex_core::validation_identity::{
        structured_validation_target_identity, ToolValidationIdentityKind,
    };
    for framework in ["vitest", "jest"] {
        for count in [Some(2), Some(0), None] {
            let runtime = setup(1).await;
            let project = agent_test_project_id("project-validation");
            let session = runtime.sessions.start_session(Some(project), None);
            let task = tokio::spawn({
                let runtime = runtime.clone();
                let id = session.session_id.clone();
                async move {
                    runtime
                        .dispatch_with_auth(
                            call(ProjectValidationAction::Test, Some(id)),
                            Some(&auth_context(None, true)),
                        )
                        .await
                }
            });
            let planning = wait_for_patch_agent_request(&runtime, "project-validation").await;
            assert_eq!(planning.kind, "plan_project_validation");
            let semantic: ProjectValidationRequest =
                serde_json::from_str(planning.content.as_deref().unwrap()).unwrap();
            let plan = ProjectValidationPlan {
                provenance: ProjectValidationProvenance {
                    request: semantic,
                    backend: "node".into(),
                    recipe_root: ".".into(),
                    root_digest: "a".repeat(64),
                    manifest_digest: "b".repeat(64),
                    invocation_digest: "c".repeat(64),
                },
                adapter: format!("node:{framework}:test"),
                step: crate::runner_protocol::ShellJobValidationStep::node_json_test(framework)
                    .unwrap(),
                validation_target_id: structured_validation_target_identity(
                    if framework == "vitest" {
                        ToolValidationIdentityKind::NodeVitestTest
                    } else {
                        ToolValidationIdentityKind::NodeJestTest
                    },
                    &json!({"cwd":"."}),
                )
                .unwrap(),
            };
            complete_sync_shell_lifecycle(
                &runtime,
                "project-validation",
                planning.request_id,
                ShellCommandExecutionState::Completed,
                Some(0),
                &serde_json::to_string(&ProjectValidationPlanningResult::Ready { plan }).unwrap(),
                "",
                None,
            )
            .await;
            let (request, job_id) = poll_start_validation_job(&runtime, "project-validation").await;
            let metadata = request
                .job_context
                .as_ref()
                .unwrap()
                .validation
                .as_ref()
                .unwrap();
            assert!(metadata.is_valid());
            assert_eq!(metadata.adapter, format!("node:{framework}:test"));
            let pending = task.await.unwrap();
            assert_eq!(pending.output["execution_state"], "pending", "{pending:?}");
            let mut update = cargo_test_update(
                "project-validation",
                &request.request_id,
                &job_id,
                "completed",
                "arbitrary log: 999 tests passed",
                "",
                Some(0),
                completed_progress(),
                true,
            );
            update.test_count_evidence = Some(crate::runner_protocol::ShellJobTestCountEvidence {
                tests_detected: count.is_some(),
                tests_run_count: count,
                tests_passed: count,
                tests_failed: count.map(|_| 0),
                status: if count.is_some() {
                    CargoTestCountEvidenceStatus::CompleteSummary
                } else {
                    CargoTestCountEvidenceStatus::NoCompleteSummary
                },
            });
            runtime.runner_registry.update_job(update).await.unwrap();
            let status = runtime
                .query_job_status_for_auth(&job_id, None)
                .await
                .unwrap();
            let status_validation = status.validation.unwrap().into_value();
            assert_eq!(
                status_validation["passed"],
                count == Some(2),
                "{status_validation:?}"
            );
            assert_eq!(status_validation["tests_run_count"], json!(count));
            assert_eq!(status_validation["source_state"]["freshness"], "unproven");
            let summary = runtime.sessions.summary(&session.session_id, None).unwrap();
            let evidence = runtime
                .validation_summary_for_session_with_jobs(
                    &summary,
                    50,
                    Some(&auth_context(None, true)),
                )
                .await;
            assert_eq!(
                evidence["latest"]["success"],
                count == Some(2),
                "{evidence}"
            );
            assert_eq!(evidence["latest"]["tests_run_count"], json!(count));
            assert_eq!(evidence["latest"]["source_state"]["freshness"], "unproven");
            assert_eq!(
                evidence["current_evidence"]["status"],
                if count == Some(2) {
                    "unproven"
                } else {
                    "inconclusive"
                }
            );
            assert!(probe_patch_agent_request(&runtime, "project-validation")
                .await
                .is_none());
        }
    }
}

/// The Runner's missing-Clippy prestart failure must survive the validated
/// Registry Job update and the model-facing project_validate MCP result.
#[tokio::test]
async fn project_validation_prestart_clippy_preserves_runner_failure_kind() {
    let runtime = setup(1_000).await;
    let task = tokio::spawn({
        let runtime = runtime.clone();
        async move {
            let auth = auth_context(None, true);
            let (result, _, _) = runtime
                .dispatch_canonical(
                    call(ProjectValidationAction::Lint, None),
                    DispatchContext::internal(Some(&auth), SessionTransport::Mcp, None),
                )
                .await;
            result
        }
    });
    let (request, job_id) = reply_plan(&runtime, "rust", ProjectValidationAction::Lint).await;
    let mut update = cargo_test_update(
        "project-validation",
        &request.request_id,
        &job_id,
        "failed",
        "",
        "",
        None,
        ShellJobValidationProgress {
            completed: 0,
            current_step: None,
            failed_step: None,
        },
        true,
    );
    update.error = Some(VALIDATION_TOOL_UNAVAILABLE_CODE.to_string());
    update.command_execution_state = Some(ShellCommandExecutionState::NotStarted);
    runtime.runner_registry.update_job(update).await.unwrap();
    let result = task.await.unwrap();
    assert!(!result.success, "{result:?}");
    assert_eq!(result.output["execution_state"], "not_started");
    assert_eq!(result.output["command_started"], false);
    assert_eq!(result.output["command_completed"], false);
    assert_eq!(
        result.output["failure_kind"],
        VALIDATION_TOOL_UNAVAILABLE_CODE
    );
    assert_eq!(result.output["terminal"], true);
    assert!(result
        .error
        .as_deref()
        .unwrap_or_default()
        .contains(VALIDATION_TOOL_UNAVAILABLE_CODE));
    assert_model_cargo_result_matches_schema("project_validate", &result);
}

#[tokio::test]
async fn rust_clippy_pending_observes_same_job_and_exit_status_controls_outcome() {
    for offline in [false, true] {
        for (exit, status, stderr) in [
            (
                0,
                "completed",
                "warning: unused variable: `x`\n --> src/lib.rs:1:5\n",
            ),
            (
                101,
                "failed",
                "error: impossible comparison\n --> src/lib.rs:1:5\n",
            ),
        ] {
            let runtime = setup(1).await;
            let task = tokio::spawn({
                let runtime = runtime.clone();
                async move {
                    let mut invocation = call(ProjectValidationAction::Lint, None);
                    if offline {
                        let ToolCall::ProjectValidate {
                            dependency_resolution_policy,
                            dependency_policy,
                            ..
                        } = &mut invocation
                        else {
                            unreachable!()
                        };
                        *dependency_resolution_policy =
                            Some(ProjectDependencyResolutionPolicy::Offline);
                        *dependency_policy = Some(ProjectDependencyPolicy {
                            mode: ProjectDependencyMode::Locked,
                        });
                    }
                    runtime
                        .dispatch_with_auth(invocation, Some(&auth_context(None, true)))
                        .await
                }
            });
            let (request, job_id) =
                reply_plan(&runtime, "rust", ProjectValidationAction::Lint).await;
            // Exercise the real Server emission contract across the JSON transport
            // boundary; a typed planning mock alone cannot prove wire decoding.
            let wire: crate::runner_protocol::RunnerRequest =
                serde_json::from_slice(&serde_json::to_vec(&request).unwrap()).unwrap();
            let decoded = wire.decode_operation();
            assert!(
                matches!(
                    decoded,
                    Ok(webcodex_core::runner_operation::RunnerOperation::Job(
                        webcodex_core::runner_operation::RunnerJobOperation::StartValidation(_)
                    ))
                ),
                "emitted validation wire must decode: {decoded:?}"
            );
            let envelope = crate::runner_protocol::RunnerEnvelope::Request {
                request: wire.clone(),
            };
            let encoded = envelope.to_json().unwrap();
            let envelope = crate::runner_protocol::RunnerEnvelope::from_slice(encoded.as_bytes())
                .expect("actual validation transport envelope must deserialize");
            let crate::runner_protocol::RunnerEnvelope::Request {
                request: transported,
            } = envelope
            else {
                panic!("expected validation request transport envelope");
            };
            let transported_operation = transported.decode_operation();
            assert!(
                matches!(
                    transported_operation,
                    Ok(webcodex_core::runner_operation::RunnerOperation::Job(
                        webcodex_core::runner_operation::RunnerJobOperation::StartValidation(_)
                    ))
                ),
                "actual validation envelope must preserve operation: {transported_operation:?}"
            );
            let context = wire.job_context.as_ref().unwrap();
            assert!(context
                .runtime_project_id
                .as_ref()
                .unwrap()
                .starts_with("agent:project-validation:"));
            assert!(context
                .validation
                .as_ref()
                .unwrap()
                .source_fence
                .as_ref()
                .is_some_and(|fence| fence.is_valid()));
            let metadata = request
                .job_context
                .as_ref()
                .unwrap()
                .validation
                .as_ref()
                .unwrap();
            assert_eq!(metadata.adapter, "cargo_clippy");
            assert_eq!(metadata.kind, "lint");
            assert_eq!(
                metadata.steps[0].args.contains(&"--offline".into()),
                offline
            );
            assert_eq!(metadata.steps[0].args.contains(&"--locked".into()), offline);
            assert!(metadata.is_valid());
            let result = task.await.unwrap();
            assert!(result.success, "{result:?}");
            assert_eq!(
                result.output["continuation"]["arguments"]["items"][0]["job_id"],
                job_id
            );
            assert_model_cargo_result_matches_schema("project_validate", &result);
            assert!(probe_patch_agent_request(&runtime, "project-validation")
                .await
                .is_none());
            runtime
                .runner_registry
                .update_job(cargo_test_update(
                    "project-validation",
                    &request.request_id,
                    &job_id,
                    status,
                    "",
                    stderr,
                    Some(exit),
                    completed_progress(),
                    true,
                ))
                .await
                .unwrap();
            let observed = runtime
                .query_job_status_for_auth(&job_id, None)
                .await
                .unwrap();
            let observed_validation = observed.validation.unwrap().into_value();
            assert_eq!(
                observed_validation["passed"],
                exit == 0,
                "{observed_validation:?}"
            );
            assert_eq!(observed_validation["adapter"], "cargo_clippy");
            assert_eq!(
                observed_validation.get("warnings_count"),
                Some(&json!(u64::from(exit == 0)))
            );
            assert_eq!(
                observed_validation.get("errors_count"),
                Some(&json!(u64::from(exit != 0)))
            );
            // Re-observation retains the same Job and its structured evidence.
            let retained = runtime
                .query_job_status_for_auth(&job_id, None)
                .await
                .unwrap();
            let retained_validation = retained.validation.unwrap().into_value();
            assert_eq!(retained_validation, observed_validation);
            assert!(probe_patch_agent_request(&runtime, "project-validation")
                .await
                .is_none());
        }
    }
}
