use super::*;
use crate::connection_id::TunnelProfileId;
use crate::connections::{
    ConnectionError, ConnectionHealth, ConnectionLifecycle, ConnectionsSnapshot,
    TunnelConnectionSnapshot,
};
use crate::tunnel_config::TunnelProfileRequest;
use serde::Deserialize;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionAction {
    Start,
    Stop,
    Restart,
    Delete,
}

impl AppState {
    pub async fn resume_saved_connections(&self) -> DesktopResult<DesktopStateSnapshot> {
        let (operation, cancellation, mut core, baseline) = self
            .begin_operation(DesktopOperationKind::RegularTunnelStart, true)
            .await?;
        let result = async {
            if core.configuration_issue.is_some() || super::environment::migration_in_progress() {
                return Err(DesktopError::new(
                    "configuration_unavailable",
                    "Saved configuration is unavailable or being migrated",
                    "Resolve the configuration issue before reconnecting.",
                ));
            }
            core.autostart_connections(&cancellation).await?;
            core.get_state().await
        }
        .await;
        self.finish_operation(operation, cancellation, core, baseline, result)
            .await
    }

    pub async fn save_tunnel_profile(
        &self,
        request: TunnelProfileRequest,
    ) -> DesktopResult<DesktopStateSnapshot> {
        let (operation, cancellation, mut core, baseline) = self
            .begin_operation(DesktopOperationKind::TunnelConfigUpdate, false)
            .await?;
        let result = async {
            cancellation.check()?;
            if core.config.persistent_environment.is_some() {
                core.save_persistent_tunnel_profile(request, &cancellation)
                    .await?;
                return core.get_state().await;
            }

            let previous = core.tunnel_config.clone();
            let id = core
                .mutate_tunnel_config(move |config, path| config.update_profile(path, request))
                .await?;
            core.project_connections();
            core.publish_snapshot();
            let active =
                process_is_active(core.process_snapshot(ProcessKey::RegularTunnel(id)).await);
            if active && !core.tunnel_config.same_launch_as(&previous, id) {
                core.stop_connection_process(id)
                    .await
                    .map_err(tunnel_apply_error)?;
            }
            let enabled = core
                .tunnel_config
                .profiles()
                .iter()
                .any(|profile| profile.id == id.to_string() && profile.enabled);
            if enabled && core.snapshot.readiness.runtime_ready {
                core.start_connection_process(id, &cancellation)
                    .await
                    .map_err(tunnel_apply_error)?;
            }
            core.get_state().await
        }
        .await;
        self.finish_operation(operation, cancellation, core, baseline, result)
            .await
    }

    pub async fn tunnel_profile_action(
        &self,
        id: String,
        action: ConnectionAction,
    ) -> DesktopResult<DesktopStateSnapshot> {
        self.tunnel_profile_action_at_revision(id, action, None, None)
            .await
    }

    pub async fn tunnel_profile_action_at_revision(
        &self,
        id: String,
        action: ConnectionAction,
        expected_revision: Option<u64>,
        expected_configuration_id: Option<String>,
    ) -> DesktopResult<DesktopStateSnapshot> {
        let (operation, cancellation, mut core, baseline) = self
            .begin_operation(DesktopOperationKind::TunnelConfigUpdate, false)
            .await?;
        let result = async {
            cancellation.check()?;
            if core.config.persistent_environment.is_some() {
                core.persistent_tunnel_profile_action(
                    &id,
                    action,
                    expected_revision,
                    expected_configuration_id.as_deref(),
                    &cancellation,
                )
                .await?;
                return core.get_state().await;
            }

            let id = TunnelProfileId::try_from(id).map_err(|_| connection_missing())?;
            if !core
                .tunnel_config
                .profiles()
                .iter()
                .any(|profile| profile.id == id.to_string())
            {
                return Err(connection_missing());
            }
            match action {
                ConnectionAction::Start | ConnectionAction::Restart => {
                    core.mutate_tunnel_config(move |config, path| {
                        config.set_enabled(path, id, true)
                    })
                    .await?;
                    if matches!(action, ConnectionAction::Restart) {
                        core.stop_connection_process(id).await?;
                    }
                    core.start_connection_process(id, &cancellation).await?;
                }
                ConnectionAction::Stop => {
                    // Persist the user's stop intent before touching the owned process.
                    core.mutate_tunnel_config(move |config, path| {
                        config.set_enabled(path, id, false)
                    })
                    .await?;
                    core.stop_connection_process(id).await?;
                }
                ConnectionAction::Delete => {
                    // A failed stop must retain both identity and secret for recovery.
                    core.stop_connection_process(id).await?;
                    core.mutate_tunnel_config(move |config, path| config.remove(path, id))
                        .await?;
                    core.connections.remove(id);
                }
            }
            core.get_state().await
        }
        .await;
        self.finish_operation(operation, cancellation, core, baseline, result)
            .await
    }
}

impl DesktopCore {
    pub(super) async fn mutate_tunnel_config<T: Send + 'static>(
        &mut self,
        change: impl FnOnce(&mut TunnelConfig, &Path) -> DesktopResult<T> + Send + 'static,
    ) -> DesktopResult<T> {
        let mut config = self.tunnel_config.clone();
        let path = self.data_dir.join("secrets/tunnel-config.json");
        let (config, result) = tokio::task::spawn_blocking(move || {
            let result = change(&mut config, &path)?;
            Ok::<_, DesktopError>((config, result))
        })
        .await
        .map_err(|_| {
            DesktopError::new(
                "tunnel_config_unavailable",
                "Connection settings could not be saved",
                "Refresh Desktop before retrying.",
            )
        })??;
        self.tunnel_config = config;
        Ok(result)
    }

    async fn save_persistent_tunnel_profile(
        &mut self,
        request: TunnelProfileRequest,
        cancellation: &CancellationContext,
    ) -> DesktopResult<()> {
        cancellation.check()?;
        let store = super::environment::store()?;
        self.tunnel_config
            .ensure_persistent_catalog_compatible(&store)?;
        let profiles = webcodex_environment::tunnel_profile_snapshots(&store)
            .map_err(super::environment::desktop_error)?;
        let profile_id = request
            .id
            .clone()
            .unwrap_or_else(|| TunnelProfileId::new().to_string());
        let existing = profiles
            .iter()
            .find(|profile| profile.profile_id == profile_id);
        if request.id.is_some() && existing.is_none() {
            return Err(connection_missing());
        }
        if request.provider != webcodex_environment::TunnelProvider::Openai {
            let saved = store
                .load_environment()
                .map_err(super::environment::desktop_error)?;
            if saved.as_ref().map(|record| record.environment_id.as_str())
                != self.config.persistent_environment.as_deref()
            {
                return Err(DesktopError::new(
                    "environment_changed",
                    "The saved Environment changed",
                    "Refresh Runtime setup before saving this connection.",
                ));
            }
            if !self.config.topology.as_ref().is_some_and(|topology| {
                topology.experience == Experience::Full
                    && matches!(topology.server, ServerTopology::Local)
            }) {
                return Err(DesktopError::new(
                    "cloudflare_environment_required",
                    "Cloudflare needs a persistent local Environment",
                    "Use Runtime setup or repair first.",
                ));
            }
            let token = request
                .cloudflare_token
                .map(webcodex_environment::Secret::new);
            let native = webcodex_environment::NativeEnvironment::new()
                .map_err(super::environment::desktop_error)?;
            native
                .configure_cloudflare_tunnel_profile(
                    &store,
                    &webcodex_environment::CloudflareTunnelProfileRequest {
                        expected_target: request.expected_target.as_ref(),
                        oauth_dynamic_registration_enabled: request
                            .oauth_dynamic_registration_enabled,
                        profile_id: &profile_id,
                        name: Some(&request.name),
                        host_mode: request.host_mode,
                        autostart: request.autostart,
                        expected_revision: request.expected_revision,
                        provider: request.provider,
                        token: token.as_ref(),
                        ingress_port: None,
                    },
                )
                .await
                .map_err(super::environment::desktop_error)?;
            return cancellation.check();
        }
        if request.cloudflare_token.is_some()
            || request.expected_target.is_some()
            || request.oauth_dynamic_registration_enabled.is_some()
        {
            return Err(connection_missing());
        }
        let tunnel_id = request.tunnel_id.trim();
        let api_key = request
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let credentials = match existing {
            Some(profile) => {
                if profile.tunnel_id != tunnel_id {
                    return Err(DesktopError::new(
                        "tunnel_binding_conflict",
                        "The persistent Tunnel already owns another identity",
                        "Keep its Tunnel ID, or use an explicit credential rotation workflow.",
                    ));
                }
                api_key.map(|api_key| webcodex_environment::TunnelCredentials {
                    tunnel_id: webcodex_environment::Secret::new(tunnel_id.to_owned()),
                    api_key: webcodex_environment::Secret::new(api_key.to_owned()),
                })
            }
            None => Some(webcodex_environment::TunnelCredentials {
                tunnel_id: webcodex_environment::Secret::new(tunnel_id.to_owned()),
                api_key: webcodex_environment::Secret::new(
                    api_key
                        .ok_or_else(|| {
                            DesktopError::new(
                                "tunnel_credentials",
                                "A Tunnel API key is required for a new connection",
                                "Enter the protected credential issued for this Tunnel.",
                            )
                        })?
                        .to_owned(),
                ),
            }),
        };
        let proxy_update = match effective_tunnel_proxy(&self.config.tunnel_proxy)?.url {
            Some(url) => webcodex_environment::TunnelProxyUpdate::Explicit(
                webcodex_environment::Secret::new(url),
            ),
            None => webcodex_environment::TunnelProxyUpdate::Direct,
        };
        let native = webcodex_environment::NativeEnvironment::new()
            .map_err(super::environment::desktop_error)?;
        native
            .configure_tunnel_profile_with_proxy(
                &store,
                &profile_id,
                Some(&request.name),
                request.host_mode,
                Some(request.autostart),
                request.expected_revision,
                credentials.as_ref(),
                &proxy_update,
                request.host_mode == webcodex_environment::TunnelHostMode::Standalone,
            )
            .await
            .map_err(super::environment::desktop_error)?;
        cancellation.check()
    }

    async fn persistent_tunnel_profile_action(
        &mut self,
        id: &str,
        action: ConnectionAction,
        expected_revision: Option<u64>,
        expected_configuration_id: Option<&str>,
        cancellation: &CancellationContext,
    ) -> DesktopResult<()> {
        cancellation.check()?;
        let store = super::environment::store()?;
        self.tunnel_config
            .ensure_persistent_catalog_compatible(&store)?;
        let native = webcodex_environment::NativeEnvironment::new()
            .map_err(super::environment::desktop_error)?;
        if action == ConnectionAction::Delete {
            if let (Some(revision), Some(configuration_id), Some(environment_id)) = (
                expected_revision,
                expected_configuration_id,
                self.config.persistent_environment.as_deref(),
            ) {
                // Cleanup may outlive removal from the catalog. Preserve the caller's
                // exact retired identity so a retry cannot delete a replacement.
                native
                    .remove_tunnel_fenced(
                        &store,
                        id,
                        Some(revision),
                        Some(environment_id),
                        Some(configuration_id),
                    )
                    .await
                    .map_err(super::environment::desktop_error)?;
                return cancellation.check();
            }
        }
        let profile = webcodex_environment::tunnel_profile_snapshots(&store)
            .map_err(super::environment::desktop_error)?
            .into_iter()
            .find(|profile| profile.profile_id == id)
            .ok_or_else(connection_missing)?;
        if profile.provider != webcodex_environment::TunnelProvider::Openai {
            let saved = store
                .load_environment()
                .map_err(super::environment::desktop_error)?;
            if saved.as_ref().map(|record| record.environment_id.as_str())
                != self.config.persistent_environment.as_deref()
            {
                return Err(DesktopError::new(
                    "environment_changed",
                    "The saved Environment changed",
                    "Refresh Runtime setup before controlling this connection.",
                ));
            }
        }
        if action == ConnectionAction::Delete {
            if profile.provider != webcodex_environment::TunnelProvider::Openai
                && (expected_revision.is_none() || expected_configuration_id.is_none())
            {
                return Err(DesktopError::new(
                    "tunnel_revision_stale",
                    "Refresh this Cloudflare profile before deleting it",
                    "Review the current connection and retry Delete.",
                ));
            }
            native
                .remove_tunnel_fenced(
                    &store,
                    id,
                    expected_revision,
                    expected_configuration_id.and(self.config.persistent_environment.as_deref()),
                    expected_configuration_id,
                )
                .await
                .map_err(super::environment::desktop_error)?;
            return cancellation.check();
        }
        if profile.provider != webcodex_environment::TunnelProvider::Openai {
            return Err(DesktopError::new(
                "cloudflare_control_required",
                "Refresh the Cloudflare connection before controlling it",
                "Use its connection controls to target the observed Server and process.",
            ));
        }
        if profile.host_mode == webcodex_environment::TunnelHostMode::Embedded {
            return Err(DesktopError::new(
                "tunnel_server_owned",
                "This connection runs with the WebCodex Server",
                "Use the explicit Server lifecycle control. Desktop will never restart a working Server implicitly.",
            ));
        }
        let observation = native
            .tunnel_status_for_control(&store, id)
            .map_err(super::environment::desktop_error)?;
        let ownership = observation.service_status.ownership;
        match action {
            ConnectionAction::Start => {
                native
                    .configure_tunnel_profile(
                        &store,
                        id,
                        None,
                        webcodex_environment::TunnelHostMode::Standalone,
                        None,
                        Some(profile.revision),
                        None,
                        true,
                    )
                    .await
                    .map_err(super::environment::desktop_error)?;
            }
            ConnectionAction::Restart => match ownership {
                webcodex_environment::service::Ownership::Owned => {
                    native
                        .control_tunnel(&store, id, webcodex_environment::ServiceOperation::Restart)
                        .await
                        .map_err(super::environment::desktop_error)?;
                }
                webcodex_environment::service::Ownership::Absent => {
                    native
                        .configure_tunnel_profile(
                            &store,
                            id,
                            None,
                            webcodex_environment::TunnelHostMode::Standalone,
                            None,
                            Some(profile.revision),
                            None,
                            true,
                        )
                        .await
                        .map_err(super::environment::desktop_error)?;
                }
                webcodex_environment::service::Ownership::Foreign
                | webcodex_environment::service::Ownership::Unknown => {
                    return Err(tunnel_owner_unverified());
                }
            },
            ConnectionAction::Stop => match ownership {
                webcodex_environment::service::Ownership::Owned => {
                    native
                        .control_tunnel(&store, id, webcodex_environment::ServiceOperation::Stop)
                        .await
                        .map_err(super::environment::desktop_error)?;
                }
                webcodex_environment::service::Ownership::Absent => {}
                webcodex_environment::service::Ownership::Foreign
                | webcodex_environment::service::Ownership::Unknown => {
                    return Err(tunnel_owner_unverified());
                }
            },
            ConnectionAction::Delete => unreachable!("handled above"),
        }
        cancellation.check()
    }

    pub(super) fn project_connections(&mut self) {
        if self.config.persistent_environment.is_some() {
            self.project_persistent_connections();
            return;
        }
        self.snapshot.connections = ConnectionsSnapshot {
            profiles: self
                .tunnel_config
                .profiles()
                .into_iter()
                .map(|config| TunnelConnectionSnapshot {
                    config,
                    runtime: Default::default(),
                })
                .collect(),
            config_error: self.tunnel_config.is_invalid(),
            ..Default::default()
        };
        self.connections.project(
            &mut self.snapshot.connections,
            self.snapshot.readiness.runtime_ready,
        );
    }

    fn project_persistent_connections(&mut self) {
        let Ok(store) = super::environment::store() else {
            self.snapshot.connections = ConnectionsSnapshot {
                config_error: true,
                ..Default::default()
            };
            return;
        };
        let profiles = webcodex_environment::tunnel_profile_observations(&store)
            .map_err(super::environment::desktop_error);
        self.snapshot.connections = observed_connections(
            &self.tunnel_config,
            profiles,
            configured_ingress(&store, self.config.persistent_environment.as_deref()),
        );
    }

    pub(super) async fn start_connection_process(
        &mut self,
        id: TunnelProfileId,
        cancellation: &CancellationContext,
    ) -> DesktopResult<()> {
        if self.config.persistent_environment.is_some() {
            cancellation.check()?;
            let store = super::environment::store()?;
            self.tunnel_config
                .ensure_persistent_catalog_compatible(&store)?;
            let profile_id = id.to_string();
            let profile = webcodex_environment::tunnel_profile_snapshots(&store)
                .map_err(super::environment::desktop_error)?
                .into_iter()
                .find(|profile| profile.profile_id == profile_id)
                .ok_or_else(connection_missing)?;
            if profile.host_mode == webcodex_environment::TunnelHostMode::Embedded {
                return Err(server_owned_connection());
            }
            webcodex_environment::NativeEnvironment::new()
                .map_err(super::environment::desktop_error)?
                .configure_tunnel_profile(
                    &store,
                    &profile_id,
                    None,
                    webcodex_environment::TunnelHostMode::Standalone,
                    None,
                    Some(profile.revision),
                    None,
                    true,
                )
                .await
                .map_err(super::environment::desktop_error)?;
            return cancellation.check();
        }
        let result = self.spawn_connection(id, cancellation).await;
        if result.is_err() {
            self.connections.fail_start(id);
        }
        result
    }

    async fn spawn_connection(
        &mut self,
        id: TunnelProfileId,
        cancellation: &CancellationContext,
    ) -> DesktopResult<()> {
        cancellation.check()?;
        if process_is_active(self.process_snapshot(ProcessKey::RegularTunnel(id)).await) {
            return Ok(());
        }
        if self.snapshot.quick_share.is_some()
            || !self.config.topology.as_ref().is_some_and(|t| {
                t.experience == Experience::Full && matches!(t.server, ServerTopology::Local)
            })
        {
            return Err(DesktopError::new(
                "unsupported_topology",
                "Connections require the shared local full runtime",
                "Start the local Server and Runner before starting a connection.",
            ));
        }
        if !self.snapshot.readiness.runtime_ready {
            return Err(DesktopError::new(
                "runtime_not_ready",
                "The local runtime is not ready",
                "Restore Server and Runner readiness before starting the connection.",
            ));
        }
        let runtime = self
            .config
            .runtime
            .as_ref()
            .ok_or_else(connection_missing)?;
        let env_file = runtime
            .server_env_file
            .clone()
            .filter(|path| path.is_file())
            .ok_or_else(|| {
                DesktopError::new(
                    "server_unavailable",
                    "Local Server configuration is unavailable",
                    "Run Local Setup again.",
                )
            })?;
        let expected_root = env_file
            .parent()
            .ok_or_else(connection_missing)?
            .join("regular-tunnel-runtime");
        let local_mcp_url = format!("{}/mcp", runtime.server_url.trim_end_matches('/'));
        self.adapter.ensure_binaries(cancellation).await?;
        let proxy = effective_tunnel_proxy(&self.config.tunnel_proxy)?;
        let auto_proxy_used =
            self.config.tunnel_proxy.mode == TunnelProxyMode::Auto && proxy.url.is_some();
        let mut command = self
            .adapter
            .regular_tunnel_command(&env_file, proxy.url.as_deref())?;
        // Use the credential belonging to this exact Desktop-managed Server file,
        // not a bootstrap credential inherited from the shell that launched Desktop.
        command.env_remove("WEBCODEX_TOKEN");
        self.tunnel_config
            .apply_profile_to_command(id, &mut command)?;
        let key = ProcessKey::RegularTunnel(id);
        let mut supervisor = self.supervisor.lock().await;
        cancellation.check()?;
        let events = supervisor
            .spawn_owned(key, command, true)
            .await?
            .ok_or_else(connection_missing)?;
        let process = supervisor.snapshot(key).ok_or_else(connection_missing)?;
        self.connections.start(
            id,
            process,
            events,
            expected_root,
            local_mcp_url,
            auto_proxy_used,
            self.supervisor.clone(),
            self.activity.clone(),
        );
        Ok(())
    }

    pub(super) async fn stop_connection_process(
        &mut self,
        id: TunnelProfileId,
    ) -> DesktopResult<()> {
        if self.config.persistent_environment.is_some() {
            let store = super::environment::store()?;
            self.tunnel_config
                .ensure_persistent_catalog_compatible(&store)?;
            let profile_id = id.to_string();
            let profile = webcodex_environment::tunnel_profile_snapshots(&store)
                .map_err(super::environment::desktop_error)?
                .into_iter()
                .find(|profile| profile.profile_id == profile_id)
                .ok_or_else(connection_missing)?;
            if profile.host_mode == webcodex_environment::TunnelHostMode::Embedded {
                return Err(server_owned_connection());
            }
            let native = webcodex_environment::NativeEnvironment::new()
                .map_err(super::environment::desktop_error)?;
            let observation = native
                .tunnel_status_for_control(&store, &profile_id)
                .map_err(super::environment::desktop_error)?;
            match observation.service_status.ownership {
                webcodex_environment::service::Ownership::Owned => {
                    native
                        .control_tunnel(
                            &store,
                            &profile_id,
                            webcodex_environment::ServiceOperation::Stop,
                        )
                        .await
                        .map_err(super::environment::desktop_error)?;
                }
                webcodex_environment::service::Ownership::Absent => {}
                webcodex_environment::service::Ownership::Foreign
                | webcodex_environment::service::Ownership::Unknown => {
                    return Err(tunnel_owner_unverified());
                }
            }
            return Ok(());
        }
        self.connections.stopping(id);
        let result = self
            .supervisor
            .lock()
            .await
            .stop_checked(ProcessKey::RegularTunnel(id))
            .await;
        self.connections.stopped(id, result.is_ok());
        result
    }

    pub(super) async fn stop_all_connection_processes(&mut self) -> DesktopResult<()> {
        self.connections.cancel_all();
        let keys = self.supervisor.lock().await.keys();
        let mut failure = None;
        for key in keys {
            if let ProcessKey::RegularTunnel(id) = key {
                if let Err(error) = self.stop_connection_process(id).await {
                    failure.get_or_insert(error);
                }
            }
        }
        failure.map_or(Ok(()), Err)
    }

    pub(super) async fn autostart_connections(
        &mut self,
        cancellation: &CancellationContext,
    ) -> DesktopResult<()> {
        if self.config.persistent_environment.is_some()
            || !self.snapshot.readiness.runtime_ready
            || self.snapshot.quick_share.is_some()
            || !self.config.topology.as_ref().is_some_and(|topology| {
                topology.experience == Experience::Full
                    && matches!(topology.server, ServerTopology::Local)
            })
        {
            return cancellation.check();
        }
        for profile in self.tunnel_config.profiles() {
            cancellation.check()?;
            if profile.enabled && profile.autostart {
                // A profile failure is local to that connection, not a setup failure.
                if let Ok(id) = TunnelProfileId::try_from(profile.id) {
                    let _ = self.start_connection_process(id, cancellation).await;
                }
            }
        }
        cancellation.check()
    }

    /// Legacy onboarding addresses only the reserved default profile.
    pub async fn start_regular_tunnel(
        &mut self,
        cancellation: &CancellationContext,
    ) -> DesktopResult<DesktopStateSnapshot> {
        if self.config.persistent_environment.is_none() {
            self.mutate_tunnel_config(|config, path| config.enable_default_onboarding(path))
                .await?;
        }
        self.start_connection_process(TunnelProfileId::DEFAULT, cancellation)
            .await?;
        self.get_state().await
    }
    pub async fn stop_regular_tunnel(
        &mut self,
        _cancellation: &CancellationContext,
    ) -> DesktopResult<DesktopStateSnapshot> {
        if self.config.persistent_environment.is_none() {
            self.mutate_tunnel_config(|config, path| {
                config.set_enabled(path, TunnelProfileId::DEFAULT, false)
            })
            .await?;
        }
        self.stop_connection_process(TunnelProfileId::DEFAULT)
            .await?;
        self.get_state().await
    }
}

pub(super) fn configured_ingress(
    store: &webcodex_environment::EnvironmentStore,
    expected: Option<&str>,
) -> Option<u16> {
    let record = store.load_environment().ok()??;
    if record.environment_id != expected?
        || !matches!(
            record.request.mode,
            webcodex_environment::EnvironmentMode::Create { .. }
        )
    {
        return None;
    }
    webcodex_environment::cloudflare_ingress_port(store)
        .ok()
        .flatten()
}

pub(super) fn observed_connections(
    config: &TunnelConfig,
    profiles: DesktopResult<webcodex_environment::ObservedTunnelProfiles>,
    cloudflare_ingress_port: Option<u16>,
) -> ConnectionsSnapshot {
    let profiles = profiles.and_then(|profiles| {
        config.ensure_observed_catalog_compatible(profiles.iter().map(|(profile, _)| profile))?;
        Ok(profiles)
    });
    let Ok(profiles) = profiles else {
        return ConnectionsSnapshot {
            config_error: true,
            ..Default::default()
        };
    };
    let mut snapshot = ConnectionsSnapshot {
        cloudflare_ingress_port,
        profiles: profiles
            .into_iter()
            .map(|(profile, observation)| persistent_connection_projection(profile, observation))
            .collect(),
        ..Default::default()
    };
    snapshot.recount();
    snapshot
}

fn persistent_connection_projection(
    profile: webcodex_environment::TunnelProfileSnapshot,
    observation: webcodex_environment::SetupResultValue<
        webcodex_environment::TunnelRuntimeObservation,
    >,
) -> TunnelConnectionSnapshot {
    let server_restart_required = profile.provider == webcodex_environment::TunnelProvider::Openai
        && observation
            .as_ref()
            .is_ok_and(|status| status.server_restart_required);
    let enabled = match profile.host_mode {
        webcodex_environment::TunnelHostMode::Embedded => profile.autostart,
        webcodex_environment::TunnelHostMode::Standalone => observation
            .as_ref()
            .is_ok_and(|status| status.service_status.running == Some(true)),
    };
    let runtime = persistent_runtime_projection(&profile, observation);
    TunnelConnectionSnapshot {
        config: crate::tunnel_config::TunnelProfileConfigSnapshot {
            oauth_dynamic_registration_enabled: profile.oauth_dynamic_registration_enabled,
            provider: profile.provider.clone(),
            configuration_id: profile.configuration_id.clone(),
            id: profile.profile_id,
            name: profile.name,
            tunnel_id: Some(profile.tunnel_id),
            credential_present: profile.credential_present,
            enabled,
            autostart: profile.autostart,
            revision: profile.revision,
            source: crate::models::TunnelConfigSource::Environment,
            host_mode: profile.host_mode,
            server_restart_required,
        },
        runtime,
    }
}

fn persistent_runtime_projection(
    profile: &webcodex_environment::TunnelProfileSnapshot,
    observation: webcodex_environment::SetupResultValue<
        webcodex_environment::TunnelRuntimeObservation,
    >,
) -> crate::connections::ConnectionRuntimeSnapshot {
    let status = match observation {
        Ok(status) => status,
        Err(error) => {
            return crate::connections::ConnectionRuntimeSnapshot {
                lifecycle: ConnectionLifecycle::Error,
                last_error: Some(ConnectionError::StartFailed),
                failure_stage: error.stage.or_else(|| Some("tunnel_status".to_string())),
                reason_code: crate::error::sanitize_safe_identifier(&error.code)
                    .or_else(|| Some("tunnel_status_unavailable".to_string())),
                ..Default::default()
            };
        }
    };
    if status.profile_id != profile.profile_id
        || status.tunnel_id != profile.tunnel_id
        || status.host_mode != profile.host_mode
        || status.autostart != profile.autostart
    {
        return crate::connections::ConnectionRuntimeSnapshot {
            lifecycle: ConnectionLifecycle::Error,
            last_error: Some(ConnectionError::StartFailed),
            failure_stage: Some("tunnel_identity_check".to_string()),
            reason_code: Some("tunnel_identity_mismatch".to_string()),
            ..Default::default()
        };
    }
    if matches!(
        status.service_status.ownership,
        webcodex_environment::service::Ownership::Foreign
            | webcodex_environment::service::Ownership::Unknown
    ) {
        let reason = match status.service_status.ownership {
            webcodex_environment::service::Ownership::Foreign => "service_foreignservice",
            _ => "service_ownershipunknown",
        };
        return crate::connections::ConnectionRuntimeSnapshot {
            lifecycle: ConnectionLifecycle::Error,
            last_error: Some(ConnectionError::StartFailed),
            failure_stage: Some("tunnel_service_ownership".to_string()),
            reason_code: Some(reason.to_string()),
            ..Default::default()
        };
    }
    let owner_running = status.service_status.running == Some(true);
    let selected_at_startup =
        profile.host_mode == webcodex_environment::TunnelHostMode::Standalone || profile.autostart;
    let process_started = owner_running && selected_at_startup && !status.server_restart_required;
    let ready = process_started && status.ready;
    let lifecycle = if process_started {
        ConnectionLifecycle::Running
    } else {
        ConnectionLifecycle::Stopped
    };
    let (last_error, failure_stage, reason_code) = if process_started && !ready {
        if let Some(diagnostic) = status.diagnostic {
            (
                Some(if diagnostic == "local_mcp_unavailable" {
                    ConnectionError::LocalMcpUnavailable
                } else {
                    ConnectionError::TunnelUnavailable
                }),
                Some("tunnel_readiness".to_string()),
                Some(diagnostic),
            )
        } else if !status.local_mcp_ready {
            (
                Some(ConnectionError::LocalMcpUnavailable),
                Some("tunnel_readiness".to_string()),
                Some("local_mcp_unavailable".to_string()),
            )
        } else {
            (
                Some(ConnectionError::TunnelUnavailable),
                Some("tunnel_readiness".to_string()),
                Some("tunnel_unavailable".to_string()),
            )
        }
    } else {
        (None, None, None)
    };
    crate::connections::ConnectionRuntimeSnapshot {
        lifecycle,
        pid: None,
        health: if ready {
            ConnectionHealth::Healthy
        } else if process_started {
            ConnectionHealth::Degraded
        } else {
            ConnectionHealth::Unknown
        },
        last_error,
        ready,
        process_started,
        process_ready: ready,
        tunnel_ready: process_started.then_some(status.tunnel_ready),
        local_mcp_ready: process_started.then_some(status.local_mcp_ready),
        failure_stage,
        reason_code,
        ..Default::default()
    }
}

fn tunnel_owner_unverified() -> DesktopError {
    DesktopError::new(
        "tunnel_owner",
        "The separate Tunnel service owner cannot be verified",
        "Inspect the actual service owner before starting, stopping, or restarting it.",
    )
}

fn server_owned_connection() -> DesktopError {
    DesktopError::new(
        "tunnel_server_owned",
        "This connection runs with the WebCodex Server",
        "Use the explicit Server lifecycle control. Desktop will never restart a working Server implicitly.",
    )
}

fn connection_missing() -> DesktopError {
    DesktopError::new(
        "tunnel_profile_missing",
        "This connection is unavailable",
        "Refresh Connections before retrying.",
    )
}
