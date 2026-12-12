use super::*;

#[tokio::test]
async fn project_active_job_batch_preserves_visibility_lifecycle_and_bounds() {
    use crate::state::{JobLifecycleState, JobRecoveryPhase, JobRecoveryState, ShellJobVisibility};
    let registry = RunnerRegistry::default();
    register_with_instance(&registry, "oe", "batch-inst").await;
    let target = "agent:oe:target";
    let other = "agent:oe:other";
    let empty = "agent:oe:empty";
    let mut ids = Vec::new();
    for index in 0..112 {
        let mut request = shell_job_start_request("oe", "echo fixture-only", Some(60));
        request.context.project_id = Some(target.into());
        let job = registry
            .start_job(request, "alice".into(), None, None)
            .await
            .unwrap();
        ids.push(job.job_id);
        let mut inner = registry.inner.lock().await;
        let job = inner.jobs_by_id.get_mut(ids.last().unwrap()).unwrap();
        match index {
            0 => job.visibility = ShellJobVisibility::HiddenUntilHandoff,
            1 => job.visibility = ShellJobVisibility::CleanupPending,
            2 => job.lifecycle = JobLifecycleState::Completed,
            3 => job.project_id = None,
            4 => job.project_id = Some(other.into()),
            5 => {
                job.lifecycle = JobLifecycleState::Running;
                job.recovery = JobRecoveryState {
                    phase: Some(JobRecoveryPhase::Recovering),
                    recovering_since: Some(now_ts() - job_recovery_grace_secs() - 1),
                    ..Default::default()
                };
            }
            6 => {
                job.lifecycle = JobLifecycleState::Running;
                job.recovery = JobRecoveryState {
                    phase: Some(JobRecoveryPhase::Recovering),
                    recovering_since: Some(now_ts()),
                    ..Default::default()
                };
            }
            7 => job.auth_group = shared_key_access("foreign").group,
            _ => {}
        }
    }
    let alice = auth_context(Some("alice"), false);
    let bob = auth_context(Some("bob"), false);
    assert_eq!(registry.project_job_scan_count_for_test(), 0);
    let counts = registry
        .count_active_jobs_for_projects(Some(&alice), &[target, other, empty, target])
        .await;
    assert_eq!(registry.project_job_scan_count_for_test(), 1);
    assert_eq!(counts.len(), 3);
    assert_eq!(counts[target], 105); // 104 queued + one still-recovering Job.
    assert_eq!(counts[other], 1);
    assert_eq!(counts[empty], 0);
    assert_eq!(
        registry.inner.lock().await.jobs_by_id[&ids[5]].lifecycle,
        JobLifecycleState::Lost
    );
    let denied = registry
        .count_active_jobs_for_projects(Some(&bob), &[target, other])
        .await;
    assert!(denied.values().all(|count| *count == 0));
    let grouped = registry
        .count_active_jobs_for_projects(Some(&shared_key_access("foreign")), &[target])
        .await;
    assert_eq!(grouped[target], 1);
    let global = registry
        .count_active_jobs_for_projects(None, &[target])
        .await;
    assert_eq!(global[target], 106);
    assert!(!global.contains_key(other));
    let scans = registry.project_job_scan_count_for_test();
    assert!(registry
        .count_active_jobs_for_projects(None, &[])
        .await
        .is_empty());
    assert_eq!(registry.project_job_scan_count_for_test(), scans);
    assert_eq!(
        registry
            .count_active_jobs_for_project(Some(&alice), target)
            .await,
        counts[target]
    );
}

#[tokio::test]
async fn filtered_job_inventory_refreshes_only_authorized_static_candidates() {
    let registry = RunnerRegistry::default();
    register_with_instance(&registry, "oe", "filtered-inst").await;
    for (project, session) in [
        ("agent:oe:target", "session-a"),
        ("agent:oe:target", "session-b"),
        ("agent:oe:other", "session-a"),
    ] {
        let mut request = shell_job_start_request("oe", "sleep 60", Some(60));
        request.context.project_id = Some(project.to_string());
        request.context.session_id = Some(session.to_string());
        registry
            .start_job(request, "alice".to_string(), None, None)
            .await
            .unwrap();
    }
    let alice = auth_context(Some("alice"), false);
    let bob = auth_context(Some("bob"), false);
    assert_eq!(registry.filtered_job_refresh_count_for_test(), 0);

    let focused = registry
        .list_jobs_for_auth_filtered(
            Some(&alice),
            None,
            Some("agent:oe:target"),
            Some("session-a"),
        )
        .await;
    assert_eq!(focused.len(), 1);
    assert_eq!(registry.filtered_job_refresh_count_for_test(), 1);

    let by_project = registry
        .list_jobs_for_auth_filtered(Some(&alice), None, Some("agent:oe:target"), None)
        .await;
    assert_eq!(by_project.len(), 2);
    assert_eq!(registry.filtered_job_refresh_count_for_test(), 3);

    let before_denied = registry.filtered_job_refresh_count_for_test();
    assert!(registry
        .list_jobs_for_auth_filtered(Some(&bob), None, Some("agent:oe:target"), Some("session-a"),)
        .await
        .is_empty());
    assert_eq!(
        registry.filtered_job_refresh_count_for_test(),
        before_denied,
        "unauthorized Jobs must not become refresh candidates"
    );
}

#[tokio::test]
async fn project_active_job_query_is_not_truncated_and_unregister_fences_starts() {
    let registry = RunnerRegistry::default();
    register_with_instance(&registry, "oe", "inst-jobs").await;
    let request = |command: &str, project: &str| {
        let mut request = shell_job_start_request("oe", command, Some(60));
        request.context.project_id = Some(project.to_string());
        request
    };
    let target = "agent:oe:target";
    let target_job = registry
        .start_job(
            request("sleep 60", target),
            "tester".to_string(),
            None,
            None,
        )
        .await
        .unwrap();
    {
        let mut inner = registry.inner.lock().await;
        inner
            .jobs_by_id
            .get_mut(&target_job.job_id)
            .unwrap()
            .created_at = 0;
    }
    for index in 0..101 {
        registry
            .start_job(
                request(&format!("echo {index}"), &format!("agent:oe:other-{index}")),
                "tester".to_string(),
                None,
                None,
            )
            .await
            .unwrap();
    }
    assert_eq!(registry.list_jobs(Some(100)).await.len(), 100);
    assert_eq!(
        registry.count_active_jobs_for_project(None, target).await,
        1
    );
    assert_eq!(
        registry
            .begin_project_unregister(None, target)
            .await
            .unwrap(),
        1
    );

    {
        let mut inner = registry.inner.lock().await;
        let job = inner.jobs_by_id.get_mut(&target_job.job_id).unwrap();
        job.lifecycle = super::super::state::JobLifecycleState::Completed;
        job.ended_at = Some(now_ts());
    }
    assert_eq!(
        registry
            .begin_project_unregister(None, target)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        registry
            .begin_project_unregister(None, target)
            .await
            .unwrap(),
        0
    );
    registry.end_project_unregister(target).await;
    let blocked = registry
        .start_job(
            request("echo blocked", target),
            "tester".to_string(),
            None,
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(blocked.to_string(), "project_unregister_in_progress");
    registry.end_project_unregister(target).await;
    registry
        .start_job(
            request("echo allowed", target),
            "tester".to_string(),
            None,
            None,
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn goal_project_quiescence_requires_live_inventory_and_no_pending_or_active_work() {
    let registry = RunnerRegistry::default();
    let access = auth_context(Some("alice"), false);
    let foreign = auth_context(Some("bob"), false);
    let project = "agent:oe:repo";
    let check = || registry.with_goal_project_quiescence(Some(&access), project, |quiet| quiet);
    assert!(!check().await);
    register_with_instance(&registry, "oe", "goal-fence").await;
    let mut registered = project_summary("repo", "/fixture");
    registered.registration_incarnation = Some(uuid::Uuid::new_v4().to_string());
    registry.upsert_runner_project_for_instance("oe", "goal-fence", registered).await.unwrap();
    assert!(check().await);
    // A validated invocation may still be between admission and Runner enqueue.
    // Handoff and the watchdog must both see it as busy.
    let permit = registry.admit_goal_project_call(project, || Ok::<_, ()>(())).await.unwrap();
    assert!(!check().await, "admitted call blocks transition before any Job exists");
    let second = registry.admit_goal_project_call(project, || Ok::<_, ()>(())).await.unwrap();
    drop(permit);
    assert!(!check().await, "all admitted calls must leave before transition");
    drop(second);
    assert!(check().await);
    assert!(registry.admit_goal_project_call(project, || Err::<(), _>("stale attempt")).await.is_err());
    assert!(check().await, "rejected admission must not leave a phantom permit");
    assert!(!registry.with_goal_project_quiescence(Some(&foreign), project, |quiet| quiet).await);
    // Another Project's exact admitted Job and pending start must not block this
    // Goal on the shared Runner. Unknown/missing attribution remains blocking.
    let other = "agent:oe:other";
    let mut registered_other = project_summary("other", "/other-fixture");
    registered_other.registration_incarnation = Some(uuid::Uuid::new_v4().to_string());
    registry.upsert_runner_project_for_instance("oe", "goal-fence", registered_other).await.unwrap();
    let mut other_request = shell_job_start_request("oe", "echo other", Some(60));
    other_request.context.project_id = Some(other.into());
    let other_job = registry.start_job(other_request, "alice".into(), None, None).await.unwrap();
    assert!(check().await, "exact unrelated Project work must not block handoff");
    let other_request_id = {
        let mut inner = registry.inner.lock().await;
        let job = inner.jobs_by_id.get_mut(&other_job.job_id).unwrap();
        let id = job.request_id.clone().unwrap();
        job.project_id = None;
        id
    };
    assert!(!check().await, "missing Project attribution fails closed");
    {
        let mut inner = registry.inner.lock().await;
        let job = inner.jobs_by_id.get_mut(&other_job.job_id).unwrap();
        job.project_id = Some(other.into());
        job.lifecycle = crate::state::JobLifecycleState::Completed;
        inner.pending_by_id.remove(&other_request_id).unwrap();
    }
    assert!(check().await);

    let mut request = shell_job_start_request("oe", "echo fixture", Some(60));
    request.context.project_id = Some(project.into());
    let job = registry.start_job(request, "alice".into(), None, None).await.unwrap();
    assert!(!check().await);
    let request_id = {
        let mut inner = registry.inner.lock().await;
        let job = inner.jobs_by_id.get_mut(&job.job_id).unwrap();
        job.visibility = crate::state::ShellJobVisibility::HiddenUntilHandoff;
        job.lifecycle = crate::state::JobLifecycleState::Completed;
        job.request_id.clone().unwrap()
    };
    // A pending request remains authoritative even if the Job is terminal.
    assert!(!check().await);
    registry.inner.lock().await.pending_by_id.remove(&request_id).unwrap();
    assert!(check().await);
    {
        let mut inner = registry.inner.lock().await;
        inner.jobs_by_id.get_mut(&job.job_id).unwrap().lifecycle = crate::state::JobLifecycleState::Running;
    }
    assert!(!check().await, "hidden active work blocks transition");
    {
        let mut inner = registry.inner.lock().await;
        inner.jobs_by_id.get_mut(&job.job_id).unwrap().lifecycle = crate::state::JobLifecycleState::Completed;
        inner.runners.get_mut("oe").unwrap().last_seen = 0;
    }
    assert!(!check().await, "offline Runner is not quiescence proof");
}

#[tokio::test]
async fn goal_quiescence_does_not_starve_on_exact_other_project_job() {
    let registry = RunnerRegistry::default();
    let access = auth_context(Some("alice"), false);
    register_with_instance(&registry, "oe", "goal-fence").await;
    for (id, path) in [("repo", "/fixture"), ("other", "/other-fixture")] {
        let mut registered = project_summary(id, path);
        registered.registration_incarnation = Some(uuid::Uuid::new_v4().to_string());
        registry.upsert_runner_project_for_instance("oe", "goal-fence", registered).await.unwrap();
    }
    let quiet = || registry.with_goal_project_quiescence(Some(&access), "agent:oe:repo", |quiet| quiet);
    let mut request = shell_job_start_request("oe", "echo fixture", Some(60));
    request.context.project_id = Some("agent:oe:other".into());
    let job = registry.start_job(request, "alice".into(), None, None).await.unwrap();
    assert!(quiet().await, "a correlated different-project start must not starve this Goal");
    assert!(!registry.with_goal_project_quiescence(Some(&access), "agent:oe:other", |quiet| quiet).await);
    {
        let mut inner = registry.inner.lock().await;
        let request_id = inner.jobs_by_id[&job.job_id].request_id.clone().unwrap();
        inner.pending_by_id.get_mut(&request_id).unwrap().job_id = None;
    }
    assert!(!quiet().await, "missing authoritative pending/Job correlation remains fail-closed");
}

#[tokio::test]
async fn legacy_session_binding_observes_jobs_and_pending_requests_without_dispatching() {
    let registry = RunnerRegistry::default();
    let access = auth_context(Some("alice"), false);
    register_with_instance(&registry, "oe", "instance").await;
    let project = "agent:oe:repo";
    let session = "session-a";
    let mut registered = project_summary("repo", "/fixture");
    registered.registration_incarnation = Some(uuid::Uuid::new_v4().to_string());
    registry
        .upsert_runner_project_for_instance("oe", "instance", registered)
        .await
        .unwrap();
    let busy =
        || registry.with_live_session_registration(Some(&access), project, session, |_, busy| busy);
    assert_eq!(busy().await, Some(false));
    let mut request = shell_job_start_request("oe", "echo fixture", Some(60));
    request.context.project_id = Some(project.into());
    request.context.session_id = Some(session.into());
    let job = registry
        .start_job(request, "alice".into(), None, None)
        .await
        .unwrap();
    assert_eq!(busy().await, Some(true));
    let request_id = {
        let mut inner = registry.inner.lock().await;
        let job = inner.jobs_by_id.get_mut(&job.job_id).unwrap();
        job.lifecycle = crate::state::JobLifecycleState::Completed;
        job.request_id.clone().unwrap()
    };
    assert_eq!(
        busy().await,
        Some(true),
        "pending exact request still owns work"
    );
    {
        let mut inner = registry.inner.lock().await;
        assert!(!inner.pending_by_id.remove(&request_id).unwrap().dispatched);
    }
    assert_eq!(busy().await, Some(false));
    // A recoverable Job that missed its reconciliation deadline becomes Lost
    // even if no operator has inspected it since the restart.
    {
        let mut inner = registry.inner.lock().await;
        let job = inner.jobs_by_id.get_mut(&job.job_id).unwrap();
        job.lifecycle = crate::state::JobLifecycleState::Running;
        job.recovery = crate::state::JobRecoveryState {
            phase: Some(crate::state::JobRecoveryPhase::Recovering),
            recovering_since: Some(now_ts() - job_recovery_grace_secs() - 1),
            ..Default::default()
        };
    }
    assert_eq!(busy().await, Some(false));
    assert_eq!(
        registry.inner.read().await.jobs_by_id[&job.job_id].lifecycle,
        crate::state::JobLifecycleState::Lost
    );
}
