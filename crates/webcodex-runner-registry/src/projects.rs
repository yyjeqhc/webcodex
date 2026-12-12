use super::access_control::assert_runner_access;
use super::project_inventory::reconcile_dynamic_projection;
#[cfg(any(test, feature = "root-test-support"))]
use super::validation::validate_id;
use super::validation::validate_project_summary;
use super::{RunnerFeature, RunnerFeatureSet, RunnerRegistry};
#[cfg(test)]
use std::fmt;
use webcodex_core::runner_protocol::RunnerProjectSummary;

#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RunnerLookupError {
    UnknownRunner { client_id: String },
}

#[cfg(test)]
impl fmt::Display for RunnerLookupError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownRunner { client_id } => {
                write!(formatter, "unknown shell client: {client_id}")
            }
        }
    }
}

#[cfg(test)]
impl std::error::Error for RunnerLookupError {}

fn upsert_project_summary(projects: &mut Vec<RunnerProjectSummary>, project: RunnerProjectSummary) {
    if let Some(existing) = projects.iter_mut().find(|p| p.id == project.id) {
        *existing = project;
    } else {
        projects.push(project);
        projects.sort_by(|a, b| a.id.cmp(&b.id));
        projects.dedup_by(|a, b| a.id == b.id);
    }
}

// A late Runner response must never overwrite a newer Server Project view.
fn update_cached_allow_patch(
    project: &mut RunnerProjectSummary,
    expected_revision: &str,
    revision: &str,
    root_fingerprint: &str,
    allow_patch: bool,
) -> Result<(), String> {
    if project.revision.as_deref() != Some(expected_revision)
        || project.root_fingerprint.as_deref() != Some(root_fingerprint)
    {
        return Err("Project revision or root identity changed".into());
    }
    project.allow_patch = allow_patch;
    project.revision = Some(revision.to_string());
    project.updated_at = crate::registry::now_ts();
    Ok(())
}

#[cfg(test)]
mod allow_patch_projection_tests {
    use super::*;

    #[test]
    fn update_only_one_projection_field_and_reject_stale_or_retargeted() {
        let mut project: RunnerProjectSummary = serde_json::from_value(serde_json::json!({
            "id": "demo", "name": "Keep", "path": "/source",
            "allow_patch": true, "revision": "sha256:old",
            "root_fingerprint": "sha256:root", "hooks": ["before_edit"],
            "git_branch": "main", "updated_at": 1, "shell_profile": "private-profile"
        }))
        .unwrap();
        update_cached_allow_patch(
            &mut project,
            "sha256:old",
            "sha256:new",
            "sha256:root",
            false,
        )
        .unwrap();
        assert!(!project.allow_patch);
        assert_eq!(project.revision.as_deref(), Some("sha256:new"));
        assert_eq!(project.name.as_deref(), Some("Keep"));
        assert_eq!(project.hooks, vec!["before_edit".to_string()]);
        assert_eq!(project.shell_profile.as_deref(), Some("private-profile"));
        assert_eq!(project.git_branch.as_deref(), Some("main"));
        let snapshot = serde_json::to_value(&project).unwrap();
        assert!(update_cached_allow_patch(
            &mut project,
            "sha256:old",
            "sha256:bad",
            "sha256:root",
            true
        )
        .is_err());
        assert!(update_cached_allow_patch(
            &mut project,
            "sha256:new",
            "sha256:bad",
            "sha256:retarget",
            true
        )
        .is_err());
        assert_eq!(serde_json::to_value(&project).unwrap(), snapshot);
    }
}

impl RunnerRegistry {
    /// Keep registration, current Runner ownership, and Session-bound work stable
    /// while staging the first binding of a v0.5.0 Session.
    pub async fn with_live_session_registration<R>(
        &self,
        access: Option<&crate::RunnerAccess>,
        runtime_project: &str,
        session: &str,
        decide: impl FnOnce(&str, bool) -> R,
    ) -> Option<R> {
        use webcodex_core::runner_operation::RunnerOperation;
        let (client, project) = runtime_project.strip_prefix("agent:")?.split_once(':')?;
        let mut inner = self.inner.lock().await;
        let runner = inner.runners.get(client)?;
        let now = crate::now_ts();
        if !self.runner_visible_for_snapshot(access, &inner, runner, now)
            || (access.is_some() && assert_runner_access(access, runner).is_err())
            || now.saturating_sub(runner.last_seen) > crate::RUNNER_ONLINE_WINDOW_SECS
            || runner.project_inventory.status.sync_state != "complete"
            || inner.unregistering_projects.contains_key(runtime_project)
        {
            return None;
        }
        let registered = runner
            .projects
            .iter()
            .find(|p| p.id == project && !p.disabled)?;
        if registered.deferred_root_path.is_some() && registered.root_fingerprint.is_none() {
            return None;
        }
        let identity = webcodex_core::runner_protocol::workflow_project_identity(
            registered.root_fingerprint.as_deref(),
            &registered.path,
            registered.registration_incarnation.as_deref(),
        )?;
        // Refresh matching active Jobs through the normal recovery deadline.
        // Retained receipts and Session ledger entries do not own running work.
        let busy = inner.jobs_by_id.active_ids().into_iter().any(|id| {
            if inner.jobs_by_id[&id].session_id.as_deref() != Some(session) {
                return false;
            }
            crate::jobs::refresh_job_status_locked(&mut inner, &id);
            inner.jobs_by_id[&id].lifecycle.is_active()
        }) || inner
            .pending_by_id
            .values()
            .any(|pending| match &pending.operation {
                RunnerOperation::PersistentShell(op) => op.request.workflow_session_id == session,
                RunnerOperation::RunShell(op) => {
                    op.job_context
                        .as_ref()
                        .and_then(|c| c.workflow_session_id.as_deref())
                        == Some(session)
                }
                RunnerOperation::Job(op) => {
                    op.context().and_then(|c| c.workflow_session_id.as_deref()) == Some(session)
                }
                _ => false,
            });
        Some(decide(&identity, busy))
    }

    /// Serialize a short, synchronous Goal transition with Runner admission.
    /// The callback must not enqueue work or await the registry. A false
    /// observation can still resolve an exact durable replay, but must not
    /// authorize a new handoff/recovery. This is a quiescence fence, NOT proof
    /// that a model turn ended or that historical effects were reconciled.
    pub async fn with_goal_project_quiescence<R>(
        &self,
        access: Option<&crate::RunnerAccess>,
        runtime_project: &str,
        decide: impl FnOnce(bool) -> R,
    ) -> R {
        self.with_goal_project_quiescence_mode(access,runtime_project,false,decide).await
    }

    /// Consumed recovery is more conservative than ordinary handoff: pre-mode
    /// or unattributed kernel requests must also drain before takeover.
    pub async fn with_goal_consumed_recovery_quiescence<R>(
        &self,
        runtime_project: &str,
        decide: impl FnOnce(bool)->R,
    )->R {
        self.with_goal_project_quiescence_mode(None,runtime_project,true,decide).await
    }

    async fn with_goal_project_quiescence_mode<R>(
        &self,
        access:Option<&crate::RunnerAccess>,
        runtime_project:&str,
        require_kernel_idle:bool,
        decide:impl FnOnce(bool)->R,
    )->R {
        let Some((client, project)) = runtime_project.strip_prefix("agent:").and_then(|id| id.split_once(':')) else {
            return decide(false);
        };
        let mut inner = self.inner.lock().await;
        let now = crate::now_ts();
        let live = inner.runners.get(client).is_some_and(|runner| {
            self.runner_visible_for_snapshot(access, &inner, runner, now)
                && (access.is_none() || assert_runner_access(access, runner).is_ok())
                && now.saturating_sub(runner.last_seen) <= crate::RUNNER_ONLINE_WINDOW_SECS
                && runner.project_inventory.status.sync_state == "complete"
                && !inner.unregistering_projects.contains_key(runtime_project)
                && runner.projects.iter().any(|registered| {
                    registered.id == project && !registered.disabled
                        && (registered.deferred_root_path.is_none() || registered.root_fingerprint.is_some())
                })
        });
        // Exclude another Project's pending start only when the canonical
        // operation, pending correlation and retained Job receipt all agree.
        // Unknown targets and non-start operations stay conservative.
        let busy = inner.pending_by_id.values().any(|pending| {
            if pending.request.client_id != client { return false; }
            let Some(op) = pending.operation.job() else { return true; };
            let Some(target) = op.context().and_then(|c| c.runtime_project_id.as_deref()) else { return true; };
            if target == runtime_project { return true; }
            let Some((other_client, other_project)) = target.strip_prefix("agent:").and_then(|id| id.split_once(':')) else { return true; };
            if other_client != client || other_project.is_empty() { return true; }
            if pending.job_id.as_deref() != Some(op.job_id()) { return true; }
            !inner.jobs_by_id.get(op.job_id()).is_some_and(|job| {
                job.client_id == client && job.project_id.as_deref() == Some(target)
                    && job.request_id.as_deref() == Some(pending.request.request_id.as_str())
            })
        })
            || inner.jobs_by_id.active_ids().into_iter().any(|id| {
                inner.jobs_by_id.get(&id).is_some_and(|job| {
                    job.lifecycle.is_active() && job.client_id == client
                        && (job.project_id.is_none() || job.project_id.as_deref() == Some(runtime_project))
                })
            });
        // Keep the registry guard until after the SQLite transition returns:
        // new pending requests/Jobs cannot enter during check + commit.
        let admitted_call = inner.goal_project_calls.get(runtime_project)
            .is_some_and(|count| count.load(std::sync::atomic::Ordering::SeqCst) != 0);
        let kernel_idle=!require_kernel_idle ||
            inner.runtime_calls.load(std::sync::atomic::Ordering::SeqCst)==0;
        let result = decide(live && !busy && !admitted_call && kernel_idle);
        drop(inner);
        result
    }

    /// Authorize historical data against the current credential partition and
    /// Runner owner. A disabled Project remains hidden. A removed Project
    /// does not invalidate an owned Session.
    pub async fn project_history_visible(
        &self,
        access: Option<&crate::RunnerAccess>,
        client_id: &str,
        project_id: &str,
    ) -> bool {
        let inner = self.inner.read().await;
        let Some(runner) = inner.runners.get(client_id) else {
            return false;
        };
        self.runner_visible_for_snapshot(access, &inner, runner, crate::now_ts())
            && (access.is_none() || assert_runner_access(access, runner).is_ok())
            && !runner
                .projects
                .iter()
                .any(|project| project.id == project_id && project.disabled)
    }

    /// Return an immutable clone of the canonical feature truth for one
    /// registered Runner. This is an internal semantic query, never a wire
    /// projection.
    pub async fn get_runner_feature_set(
        &self,
        client_id: &str,
    ) -> Result<RunnerFeatureSet, String> {
        self.prune_expired_shared_key_runners().await;
        let inner = self.inner.lock().await;
        let runner = inner
            .runners
            .get(client_id)
            .ok_or_else(|| format!("unknown shell client: {client_id}"))?;
        Ok(runner.runner_features.clone())
    }

    /// Check whether a registered Runner supports a named capability.
    /// Recognized capability names: `shell`, `file_read`, `file_write`,
    /// `structured_file_delete`, `apply_text_edit_occurrence`,
    /// `git`, `jobs`, `async_jobs`, `async_shell_jobs`,
    /// `ssh_shell`, `persistent_shell`, `structured_validation_argv`,
    /// `structured_cargo_test_count_assertion`, `structured_go_test_json`,
    /// `structured_go_test_tool`,
    /// `structured_process_argv`, `structured_script_payload`,
    /// `internal_posix_script`, `structured_execution_jobs`,
    /// `lsp_read_only_navigation`, `lsp_call_hierarchy`, `project_lifecycle`,
    /// `project_path_registration`, `job_state_reconciliation`, `coding_agent_runs`,
    /// `computer_observe`. Unknown capability names return `false`.
    #[cfg(test)]
    pub(crate) async fn runner_supports(
        &self,
        client_id: &str,
        capability: &str,
    ) -> Result<bool, RunnerLookupError> {
        self.prune_expired_shared_key_runners().await;
        let inner = self.inner.lock().await;
        let runner =
            inner
                .runners
                .get(client_id)
                .ok_or_else(|| RunnerLookupError::UnknownRunner {
                    client_id: client_id.to_string(),
                })?;
        Ok(RunnerFeature::from_wire_name(capability)
            .is_some_and(|feature| runner.supports(feature)))
    }

    pub async fn runner_supports_for_auth(
        &self,
        client_id: &str,
        capability: &str,
        auth: Option<&crate::RunnerAccess>,
    ) -> Result<bool, String> {
        self.prune_expired_shared_key_runners().await;
        let inner = self.inner.lock().await;
        let runner = inner
            .runners
            .get(client_id)
            .ok_or_else(|| format!("unknown shell client: {}", client_id))?;
        assert_runner_access(auth, runner)?;
        Ok(RunnerFeature::from_wire_name(capability)
            .is_some_and(|feature| runner.supports(feature)))
    }

    /// Test-only accessor for projects registered to a runner.
    #[cfg(any(test, feature = "root-test-support"))]
    pub async fn list_runner_projects(
        &self,
        client_id: &str,
    ) -> Result<Vec<RunnerProjectSummary>, String> {
        validate_id(client_id, "client_id")?;
        self.prune_expired_shared_key_runners().await;
        let inner = self.inner.lock().await;
        let Some(runner) = inner.runners.get(client_id) else {
            return Err(format!("unknown shell client: {}", client_id));
        };
        Ok(runner.projects.clone())
    }

    /// Commit a targeted observation only to the exact still-active registration.
    pub async fn record_deferred_project_root(
        &self,
        access: Option<&crate::RunnerAccess>,
        client_id: &str,
        instance: &str,
        id: &str,
        path: &str,
        revision: &str,
        incarnation: &str,
        fingerprint: &str,
        canonical_path: &str,
    ) -> Result<(), String> {
        let mut inner = self.inner.lock().await;
        let runner = inner.runners.get_mut(client_id).ok_or("unknown Runner")?;
        if runner.runner_instance_id != instance
            || runner.disconnected_at.is_some()
            || runner.project_inventory.status.sync_state != "complete"
            || (access.is_some() && assert_runner_access(access, runner).is_err())
        {
            return Err("stale Runner identity observation".into());
        }
        let project = runner
            .projects
            .iter_mut()
            .find(|p| p.id == id)
            .ok_or("Project no longer registered")?;
        if project.deferred_root_path.as_deref() != Some(path)
            || project.revision.as_deref() != Some(revision)
            || project.registration_incarnation.as_deref() != Some(incarnation)
        {
            return Err("stale Project identity observation".into());
        }
        let mut observed = project.clone();
        observed.root_fingerprint = Some(fingerprint.to_owned());
        observed.path = canonical_path.to_owned();
        validate_project_summary(&observed).map_err(str::to_string)?;
        *project = observed;
        Ok(())
    }

    /// Insert or replace a single project summary in the cached project list
    /// for `client_id`. Called by the runtime after a successful
    /// `register_project` / `create_project` Runner operation so that
    /// `list_projects` sees the new project immediately, without waiting for
    /// the Runner's next register/poll cycle. If a project with the same id
    /// already exists it is replaced; otherwise the new summary is appended
    /// and the list is re-sorted by id (matching `normalize_project_summaries`).
    pub async fn upsert_runner_project_for_instance(
        &self,
        client_id: &str,
        runner_instance_id: &str,
        project: RunnerProjectSummary,
    ) -> Result<(), String> {
        validate_project_summary(&project).map_err(str::to_string)?;
        let mut inner = self.inner.lock().await;
        let Some(runner) = inner.runners.get_mut(client_id) else {
            return Err(format!("unknown shell client: {}", client_id));
        };
        if runner.runner_instance_id != runner_instance_id {
            return Err(format!(
                "runner {} is no longer the active instance (stale or replaced)",
                client_id
            ));
        }
        upsert_project_summary(&mut runner.projects, project);
        reconcile_dynamic_projection(runner, crate::registry::now_ts());
        Ok(())
    }

    /// CAS only the requested permission on the live Server projection.
    pub async fn update_runner_project_allow_patch_for_instance(
        &self,
        client_id: &str,
        runner_instance_id: &str,
        project_id: &str,
        expected_revision: &str,
        revision: &str,
        root_fingerprint: &str,
        allow_patch: bool,
    ) -> Result<(), String> {
        let mut inner = self.inner.lock().await;
        let runner = inner
            .runners
            .get_mut(client_id)
            .ok_or_else(|| format!("unknown shell client: {client_id}"))?;
        if runner.runner_instance_id != runner_instance_id {
            return Err("runner instance changed during Project update".into());
        }
        let project = runner
            .projects
            .iter_mut()
            .find(|p| p.id == project_id)
            .ok_or_else(|| "Project removed during update".to_string())?;
        update_cached_allow_patch(
            project,
            expected_revision,
            revision,
            root_fingerprint,
            allow_patch,
        )?;
        reconcile_dynamic_projection(runner, crate::registry::now_ts());
        Ok(())
    }

    pub async fn remove_runner_project_for_instance(
        &self,
        client_id: &str,
        runner_instance_id: &str,
        project_id: &str,
    ) -> Result<bool, String> {
        let mut inner = self.inner.lock().await;
        let Some(runner) = inner.runners.get_mut(client_id) else {
            return Err(format!("unknown shell client: {}", client_id));
        };
        if runner.runner_instance_id != runner_instance_id {
            return Err(format!(
                "runner {} is no longer the active instance (stale or replaced)",
                client_id
            ));
        }
        let before = runner.projects.len();
        runner.projects.retain(|project| project.id != project_id);
        let changed = runner.projects.len() != before;
        reconcile_dynamic_projection(runner, crate::registry::now_ts());
        Ok(changed)
    }

    #[cfg(test)]
    pub async fn upsert_runner_project(
        &self,
        client_id: &str,
        project: RunnerProjectSummary,
    ) -> Result<(), String> {
        let instance = self
            .get_runner_view(client_id)
            .await
            .ok_or_else(|| format!("unknown shell client: {}", client_id))?
            .runner_instance_id;
        self.upsert_runner_project_for_instance(client_id, &instance, project)
            .await
    }
}
