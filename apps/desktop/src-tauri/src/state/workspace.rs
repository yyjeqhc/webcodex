use super::*;

impl AppState {
    pub async fn workspace_query(
        &self,
        request: crate::workspace::WorkspaceRequest,
    ) -> DesktopResult<serde_json::Value> {
        if self.shutdown_signal.is_cancelled() || self.operations.current().is_some() {
            return Err(crate::workspace::unavailable());
        }
        let generation = self.operations.generation();
        let overview = matches!(
            &request,
            crate::workspace::WorkspaceRequest::RunnerDetails {}
        );
        let chatgpt_check = matches!(
            &request,
            crate::workspace::WorkspaceRequest::ChatgptCheck {}
        );
        let (runtime, runner, topology) = {
            let slot = self.core.lock().await;
            let core = slot.as_ref().ok_or_else(crate::workspace::unavailable)?;
            let runtime = core
                .config
                .runtime
                .clone()
                .ok_or_else(crate::workspace::unavailable)?;
            let runner = if chatgpt_check {
                if !core.snapshot.readiness.runtime_ready {
                    return Err(crate::workspace::unavailable());
                }
                Some(
                    runner_identity_from_config(&core.config)
                        .ok_or_else(crate::workspace::unavailable)?,
                )
            } else {
                None
            };
            (runtime, runner, core.config.topology.clone())
        };
        // Never keep the state mutex across an HTTP request.
        let value = if let Some(identity) = &runner {
            // A remote setup never reads the operator file, even for a loopback URL.
            let owned_local = topology.as_ref().is_some_and(|t| {
                t.experience == Experience::Full
                    && t.server == ServerTopology::Local
                    && t.runner == RunnerTopology::Local
            });
            crate::workspace::chatgpt_check(&runtime, &identity.client_id, owned_local).await?
        } else {
            crate::workspace::query(&runtime, request).await?
        };
        let mut slot = self.core.lock().await;
        let core = slot.as_mut().ok_or_else(crate::workspace::unavailable)?;
        if self.shutdown_signal.is_cancelled()
            || self.operations.current().is_some()
            || self.operations.generation() != generation
            || core.config.runtime.as_ref() != Some(&runtime)
            || (chatgpt_check
                && (!core.snapshot.readiness.runtime_ready
                    || runner_identity_from_config(&core.config) != runner
                    || core.config.topology != topology))
        {
            return Err(crate::workspace::unavailable());
        }
        if overview && core.config.persistent_environment.is_none() {
            core.reconcile_inventory(&value).await;
        }
        Ok(value)
    }
}

impl AppState {
    pub async fn prepare_project_unregister(
        &self,
        project: &str,
    ) -> DesktopResult<crate::project_inventory::UnregisterObservation> {
        if self.operations.current().is_some() || self.shutdown_signal.is_cancelled() {
            return Err(crate::workspace::unavailable());
        }
        let runtime = {
            let slot = self.core.lock().await;
            slot.as_ref()
                .and_then(|core| core.config.runtime.clone())
                .ok_or_else(crate::workspace::unavailable)?
        };
        let observation = crate::project_inventory::observe(&runtime, project).await?;
        let slot = self.core.lock().await;
        if self.operations.current().is_some()
            || self.shutdown_signal.is_cancelled()
            || slot.as_ref().and_then(|core| core.config.runtime.as_ref()) != Some(&runtime)
        {
            return Err(crate::workspace::unavailable());
        }
        Ok(observation)
    }

    pub async fn prepare_projects_unregister(
        &self,
        projects: Vec<String>,
    ) -> DesktopResult<Vec<crate::project_inventory::UnregisterObservation>> {
        if self.operations.current().is_some() || self.shutdown_signal.is_cancelled() {
            return Err(crate::workspace::unavailable());
        }
        let runtime = {
            let slot = self.core.lock().await;
            slot.as_ref()
                .and_then(|core| core.config.runtime.clone())
                .ok_or_else(crate::workspace::unavailable)?
        };
        let observations = crate::project_inventory::observe_many(&runtime, &projects).await?;
        let slot = self.core.lock().await;
        if self.operations.current().is_some()
            || self.shutdown_signal.is_cancelled()
            || slot.as_ref().and_then(|core| core.config.runtime.as_ref()) != Some(&runtime)
        {
            return Err(crate::workspace::unavailable());
        }
        Ok(observations)
    }

    pub async fn unregister_projects(
        &self,
        request: crate::project_inventory::BatchUnregisterRequest,
    ) -> DesktopResult<crate::project_inventory::BatchUnregisterResult> {
        let (operation, cancellation, mut core, baseline) = self
            .begin_operation(DesktopOperationKind::ProjectUnregister, false)
            .await?;
        let result = async {
            if core.config.persistent_environment.is_some() {
                return Err(crate::workspace::unavailable());
            }
            let runtime = core
                .config
                .runtime
                .clone()
                .ok_or_else(crate::workspace::unavailable)?;
            // Capture exact identity and path before mutation; a revision conflict
            // must never be treated as confirmation of removal.
            let ids: Vec<String> = request
                .items
                .iter()
                .map(|item| item.project.clone())
                .collect();
            let observations = crate::project_inventory::observe_many(&runtime, &ids).await?;
            for (item, observed) in request.items.iter().zip(observations.iter()) {
                if observed.expected_revision != item.expected_revision {
                    return Err(crate::project_inventory::revision_changed());
                }
            }
            let items =
                crate::project_inventory::unregister_batch(&runtime, &request.items).await?;
            for (item, observed) in items.iter().zip(observations.iter()) {
                if item.success {
                    crate::project_inventory::forget(
                        &mut core.config,
                        &item.project,
                        &observed.path,
                    );
                }
            }
            if items.iter().any(|item| item.success) {
                core.clear_absent_project_observation();
                core.inventory_persistence_pending = true;
                if core.save_config().await.is_ok() {
                    core.inventory_persistence_pending = false;
                }
            }
            Ok(crate::project_inventory::BatchUnregisterResult {
                items,
                state: core.get_state().await?,
            })
        }
        .await;
        // Preserve the operation lifecycle even for partial and unconfirmed outcomes.
        let (items, snapshot) = match result {
            Ok(value) => (value.items, Ok(value.state)),
            Err(error) => (Vec::new(), Err(error)),
        };
        let state = self
            .finish_operation(operation, cancellation, core, baseline, snapshot)
            .await?;
        Ok(crate::project_inventory::BatchUnregisterResult { items, state })
    }

    pub async fn unregister_project(
        &self,
        request: crate::project_inventory::UnregisterRequest,
    ) -> DesktopResult<DesktopStateSnapshot> {
        let (operation, cancellation, mut core, baseline) = self
            .begin_operation(DesktopOperationKind::ProjectUnregister, false)
            .await?;
        let result = async {
            if core.config.persistent_environment.is_some() {
                if !request.confirmed {
                    return Err(DesktopError::new(
                        "project_confirmation_required",
                        "Project removal requires confirmation",
                        "Review the current project and confirm removal.",
                    ));
                }
                let runtime = core
                    .config
                    .runtime
                    .clone()
                    .ok_or_else(crate::workspace::unavailable)?;
                crate::webcodex::settings::verify_target(&runtime, &request.target)?;
                let observed =
                    crate::project_inventory::observe(&runtime, &request.project).await?;
                if observed.expected_revision != request.expected_revision {
                    return Err(crate::project_inventory::revision_changed());
                }
                let store = super::environment::store()?;
                let mut native = webcodex_environment::NativeEnvironment::new()
                    .map_err(super::environment::desktop_error)?;
                let result = native
                    .remove_project(&store, &request.project, Some(&request.expected_revision))
                    .await
                    .map_err(super::environment::desktop_error)?;
                core.project_environment_result(&store, result).await?;
                crate::project_inventory::forget(
                    &mut core.config,
                    &request.project,
                    &observed.path,
                );
                core.save_config().await?;
                return core.get_state().await;
            }
            let runtime = core
                .config
                .runtime
                .clone()
                .ok_or_else(crate::workspace::unavailable)?;
            let path = crate::project_inventory::unregister(&runtime, &request).await?;
            crate::project_inventory::forget(&mut core.config, &request.project, &path);
            // Remote removal is already confirmed. Never roll it back or redispatch on a local persistence failure.
            core.clear_absent_project_observation();
            core.inventory_persistence_pending = true;
            if core.save_config().await.is_ok() {
                core.inventory_persistence_pending = false;
            } else {
                core.activity.push(
                    ActivityEventKind::StateRecovered,
                    "desktop",
                    ActivityLevel::Warning,
                    "Project registration removed; Desktop will retry saving local history",
                );
            }
            core.get_state().await
        }
        .await;
        self.finish_operation(operation, cancellation, core, baseline, result)
            .await
    }
}

impl DesktopCore {
    pub(super) async fn reconcile_inventory(&mut self, value: &Value) {
        let changed = crate::project_inventory::reconcile(&mut self.config, value);
        if changed || self.inventory_persistence_pending {
            // Keep confirmed inventory in memory even when disk is unavailable.
            // A later observation retries this local write, never unregister.
            self.inventory_persistence_pending = true;
            if self.save_config().await.is_ok() {
                self.inventory_persistence_pending = false;
            }
            self.clear_absent_project_observation();
            self.publish_snapshot();
        }
    }

    fn clear_absent_project_observation(&mut self) {
        if self.config.project.is_none() {
            self.snapshot.project = None;
            self.snapshot.chatgpt_activity = None;
            self.snapshot.readiness = aggregate_readiness(
                self.snapshot.readiness.server.clone(),
                self.snapshot.readiness.runner.clone(),
                self.snapshot.readiness.exposure.clone(),
                ProjectReadiness::None,
            );
        }
    }
}
