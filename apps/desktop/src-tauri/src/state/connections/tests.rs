use super::*;
use crate::connections::ConnectionRuntimeSnapshot;
use crate::models::{Enrollment, Exposure, RunnerTopology, RuntimeTopology};
use crate::tunnel_config::TunnelProfileConfigSnapshot;

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        Self(std::env::temp_dir().join(format!(
            "webcodex-connection-state-{}",
            uuid::Uuid::new_v4()
        )))
    }
    fn app(&self) -> AppState {
        AppState::new(self.0.clone(), self.0.join("resources")).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn native_connection_observations_survive_desktop_state_reads() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let mut published = app.published.write().unwrap();
    published.persistent_environment = Some("fixture-environment".into());
    published.connections.profiles = vec![TunnelConnectionSnapshot {
        config: TunnelProfileConfigSnapshot {
            oauth_dynamic_registration_enabled: false,
            provider: webcodex_environment::TunnelProvider::Openai,
            configuration_id: None,
            id: TunnelProfileId::new().to_string(),
            name: "ChatGPT".into(),
            tunnel_id: Some("fixture".into()),
            credential_present: true,
            enabled: true,
            autostart: true,
            revision: 1,
            source: crate::models::TunnelConfigSource::File,
            host_mode: webcodex_environment::TunnelHostMode::Standalone,
            server_restart_required: false,
        },
        runtime: ConnectionRuntimeSnapshot {
            lifecycle: ConnectionLifecycle::Running,
            health: ConnectionHealth::Healthy,
            ready: true,
            process_started: true,
            process_ready: true,
            tunnel_ready: Some(true),
            local_mcp_ready: Some(true),
            ..Default::default()
        },
    }];
    published.connections.recount();
    let expected = published.connections.clone();
    drop(published);
    for _ in 0..3 {
        assert_eq!(app.get_state().connections, expected);
    }
}

#[tokio::test]
async fn connection_resume_uses_current_profile_preferences_without_enabling_stopped_profiles() {
    let fixture = Fixture::new();
    let app = fixture.app();
    {
        let mut slot = app.core.lock().await;
        let core = slot.as_mut().unwrap();
        core.config.persistent_environment = None;
        core.tunnel_config = TunnelConfig::default();
        core.config.runtime_autostart = Some(false);
        core.config.topology = Some(RuntimeTopology {
            experience: Experience::Full,
            server: ServerTopology::Local,
            runner: RunnerTopology::Local,
            exposure: Exposure::None,
            enrollment: Enrollment::ManagedPairing,
        });
        core.snapshot.readiness.runtime_ready = true;
        let path = fixture.0.join("tunnels.json");
        for autostart in [false, true] {
            let id = core
                .tunnel_config
                .update_profile(
                    &path,
                    TunnelProfileRequest {
                        expected_target: None,
                        oauth_dynamic_registration_enabled: None,
                        provider: webcodex_environment::TunnelProvider::Openai,
                        cloudflare_token: None,
                        id: None,
                        name: format!("Manual-{autostart}"),
                        tunnel_id: format!("fixture-{autostart}"),
                        api_key: Some("fixture-key".into()),
                        autostart,
                        host_mode: webcodex_environment::TunnelHostMode::Standalone,
                        expected_revision: None,
                    },
                )
                .unwrap();
            if autostart {
                core.tunnel_config.set_enabled(&path, id, false).unwrap();
            }
        }
    }
    let state = app.resume_saved_connections().await.unwrap();
    assert!(!state.runtime_autostart);
    assert_eq!(state.connections.profiles.len(), 2);
    assert!(state.connections.profiles.iter().all(|profile| {
        profile.runtime.lifecycle == ConnectionLifecycle::Stopped
            && profile.runtime.last_error.is_none()
    }));
    assert!(state
        .connections
        .profiles
        .iter()
        .any(|profile| !profile.config.enabled && profile.config.autostart));
    assert!(app
        .supervisor
        .lock()
        .await
        .snapshot(ProcessKey::LocalServer)
        .is_none());
    assert!(app
        .supervisor
        .lock()
        .await
        .snapshot(ProcessKey::LocalRunner)
        .is_none());
}

fn service_status(running: bool) -> webcodex_environment::service::ServiceStatus {
    webcodex_environment::service::ServiceStatus {
        id: "webcodex".into(),
        ownership: webcodex_environment::service::Ownership::Owned,
        installed: true,
        enabled: Some(true),
        running: Some(running),
        detail: None,
    }
}

fn environment_profile(
    host_mode: webcodex_environment::TunnelHostMode,
    autostart: bool,
) -> webcodex_environment::TunnelProfileSnapshot {
    webcodex_environment::TunnelProfileSnapshot {
        oauth_dynamic_registration_enabled: false,
        configuration_id: None,
        provider: webcodex_environment::TunnelProvider::Openai,
        ingress_port: None,
        profile_id: "work".into(),
        name: "Work".into(),
        tunnel_id: "tunnel_work".into(),
        credential_present: true,
        host_mode,
        autostart,
        revision: 3,
        installed: host_mode == webcodex_environment::TunnelHostMode::Standalone,
        started: false,
    }
}

#[test]
fn persistent_projection_preserves_cli_identity_and_surfaces_one_explicit_server_restart() {
    let profile = environment_profile(webcodex_environment::TunnelHostMode::Embedded, true);
    let pending = webcodex_environment::TunnelRuntimeObservation {
        profile_id: "work".into(),
        tunnel_id: "tunnel_work".into(),
        service_status: service_status(true),
        host_mode: webcodex_environment::TunnelHostMode::Embedded,
        autostart: true,
        ready: false,
        tunnel_ready: false,
        local_mcp_ready: false,
        configured_revision: 3,
        applied_revision: Some(2),
        server_restart_required: true,
        diagnostic: None,
    };
    let projected = persistent_connection_projection(profile.clone(), Ok(pending));
    assert_eq!(projected.config.id, "work");
    assert_eq!(
        projected.config.source,
        crate::models::TunnelConfigSource::Environment
    );
    assert_eq!(
        projected.config.host_mode,
        webcodex_environment::TunnelHostMode::Embedded
    );
    assert!(projected.config.server_restart_required);
    assert_eq!(projected.runtime.lifecycle, ConnectionLifecycle::Stopped);
    assert!(projected.runtime.last_error.is_none());
    assert!(!projected.runtime.process_started);

    let applied = webcodex_environment::TunnelRuntimeObservation {
        profile_id: "work".into(),
        tunnel_id: "tunnel_work".into(),
        service_status: service_status(true),
        host_mode: webcodex_environment::TunnelHostMode::Embedded,
        autostart: true,
        ready: true,
        tunnel_ready: true,
        local_mcp_ready: true,
        configured_revision: 3,
        applied_revision: Some(3),
        server_restart_required: false,
        diagnostic: None,
    };
    let running = persistent_connection_projection(profile, Ok(applied));
    assert!(!running.config.server_restart_required);
    assert_eq!(running.runtime.lifecycle, ConnectionLifecycle::Running);
    assert_eq!(running.runtime.health, ConnectionHealth::Healthy);
    assert!(running.runtime.ready);
}

#[test]
fn persistent_display_preserves_completed_connections_and_clears_only_the_recovered_error() {
    use webcodex_environment::{SetupDiagnostic, TunnelHostMode, TunnelRuntimeObservation};
    let dir = tempfile::tempdir().unwrap();
    let config = TunnelConfig::load(&dir.path().join("tunnels.json"), false);
    let first = environment_profile(TunnelHostMode::Embedded, true);
    let mut last = environment_profile(TunnelHostMode::Standalone, true);
    last.profile_id = "last".into();
    last.tunnel_id = "tunnel_last".into();
    let ready = |profile: &webcodex_environment::TunnelProfileSnapshot| TunnelRuntimeObservation {
        profile_id: profile.profile_id.clone(),
        tunnel_id: profile.tunnel_id.clone(),
        service_status: service_status(true),
        host_mode: profile.host_mode,
        autostart: true,
        ready: true,
        tunnel_ready: true,
        local_mcp_ready: true,
        configured_revision: 3,
        applied_revision: Some(3),
        server_restart_required: false,
        diagnostic: None,
    };
    for stalled in [true, false] {
        let outcome = if stalled {
            Err(SetupDiagnostic::new(
                "service_outcomeunknown",
                "Probe incomplete",
                "Inspect again",
            ))
        } else {
            Ok(ready(&last))
        };
        let view = observed_connections(
            &config,
            Ok(vec![
                (first.clone(), Ok(ready(&first))),
                (last.clone(), outcome),
            ]),
            Some(39415),
        );
        assert_eq!(view.cloudflare_ingress_port, Some(39415));
        assert!(!view.config_error);
        assert!(view.profiles[0].runtime.ready);
        assert_eq!(view.profiles[1].runtime.ready, !stalled);
        assert_eq!(
            view.profiles[1].runtime.reason_code.as_deref(),
            stalled.then_some("service_outcomeunknown")
        );
        assert_eq!(view.needs_attention, usize::from(stalled));
    }
}

#[test]
fn persistent_projection_fails_closed_when_runtime_identity_differs_from_catalog() {
    let profile = environment_profile(webcodex_environment::TunnelHostMode::Embedded, true);
    let observation = webcodex_environment::TunnelRuntimeObservation {
        profile_id: "work".into(),
        tunnel_id: "tunnel_other".into(),
        service_status: service_status(true),
        host_mode: webcodex_environment::TunnelHostMode::Embedded,
        autostart: true,
        ready: true,
        tunnel_ready: true,
        local_mcp_ready: true,
        configured_revision: 3,
        applied_revision: Some(3),
        server_restart_required: false,
        diagnostic: None,
    };
    let projected = persistent_connection_projection(profile, Ok(observation));
    assert_eq!(projected.runtime.lifecycle, ConnectionLifecycle::Error);
    assert_eq!(
        projected.runtime.last_error,
        Some(ConnectionError::StartFailed)
    );
    assert!(!projected.runtime.ready);
}

#[test]
fn persistent_projection_preserves_binding_failure_instead_of_inventing_local_mcp_failure() {
    for code in [
        "tunnel_protected_history_binding_changed",
        "tunnel_receipts_binding_changed",
        "tunnel_archive_binding_changed",
        "tunnel_restart_uncertain",
    ] {
        let profile = environment_profile(webcodex_environment::TunnelHostMode::Embedded, true);
        let observation = webcodex_environment::TunnelRuntimeObservation {
            profile_id: "work".into(),
            tunnel_id: "tunnel_work".into(),
            service_status: service_status(true),
            host_mode: webcodex_environment::TunnelHostMode::Embedded,
            autostart: true,
            ready: false,
            tunnel_ready: false,
            local_mcp_ready: false,
            configured_revision: 3,
            applied_revision: Some(3),
            server_restart_required: false,
            diagnostic: Some(code.into()),
        };
        let projected = persistent_connection_projection(profile.clone(), Ok(observation.clone()));
        assert_eq!(projected.runtime.reason_code.as_deref(), Some(code));
        assert_eq!(
            projected.runtime.last_error,
            Some(ConnectionError::TunnelUnavailable)
        );
        assert!(!projected.runtime.ready);
        assert_eq!(projected.runtime.local_mcp_ready, Some(false));

        let mut stale_revision = observation.clone();
        stale_revision.applied_revision = Some(2);
        stale_revision.server_restart_required = true;
        let pending = persistent_connection_projection(profile.clone(), Ok(stale_revision));
        assert!(pending.runtime.reason_code.is_none());
        assert!(pending.runtime.last_error.is_none());

        let mut stopped = observation.clone();
        stopped.service_status = service_status(false);
        let stopped = persistent_connection_projection(profile, Ok(stopped));
        assert!(stopped.runtime.reason_code.is_none());
        assert!(!stopped.runtime.ready);

        // Published older observations did not contain a diagnostic field.
        let mut legacy = serde_json::to_value(&observation).unwrap();
        legacy.as_object_mut().unwrap().remove("diagnostic");
        let legacy: webcodex_environment::TunnelRuntimeObservation =
            serde_json::from_value(legacy).unwrap();
        assert!(legacy.diagnostic.is_none());
    }
}

#[test]
fn disabled_server_owned_profile_is_not_misreported_as_failed_while_server_runs() {
    let profile = environment_profile(webcodex_environment::TunnelHostMode::Embedded, false);
    let observation = webcodex_environment::TunnelRuntimeObservation {
        profile_id: "work".into(),
        tunnel_id: "tunnel_work".into(),
        service_status: service_status(true),
        host_mode: webcodex_environment::TunnelHostMode::Embedded,
        autostart: false,
        ready: false,
        tunnel_ready: false,
        local_mcp_ready: false,
        configured_revision: 3,
        applied_revision: Some(3),
        server_restart_required: false,
        diagnostic: None,
    };
    let projected = persistent_connection_projection(profile, Ok(observation));
    assert!(!projected.config.enabled);
    assert_eq!(projected.runtime.lifecycle, ConnectionLifecycle::Stopped);
    assert!(projected.runtime.last_error.is_none());
    assert_eq!(projected.runtime.tunnel_ready, None);
}
