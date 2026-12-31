//! The Server owns public admission even when a separate service owns cloudflared.
use crate::project_entry::cloudflare_transport::{
    prepare_cloudflared, prepare_cloudflared_interactive, start_failure_code, CloudflareTransport,
};
use crate::public_ingress_auth::{ClientIngressGate, PublicIngressRequest};
use salvo::conn::{Listener, TcpListener};
use salvo::prelude::*;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use tokio::sync::{watch, Notify};
#[cfg(not(windows))]
use webcodex_environment::EnvironmentStore;
use webcodex_environment::{CloudflareTunnelRuntimeProfile, TunnelHostMode, TunnelProvider};
use webcodex_store::{PublicIngressEntry, PublicIngressEntrySpec, PublicIngressMode};

const FORWARDING_PROBE_ROUTE: crate::route_metadata::RouteId =
    crate::route_metadata::RouteId::CloudflareForwardingProbe;
const START_TIMEOUT: Duration = Duration::from_secs(60);
// A fresh Quick hostname may remain unavailable to the local resolver after
// the connector registers. Keep its exact forwarding proof pending long enough
// for DNS publication and cached negative answers to settle.
const QUICK_FORWARDING_TIMEOUT: Duration = Duration::from_secs(120);
const LEASE_TIMEOUT: Duration = Duration::from_secs(8);
const NAMED_RECOVERY_FAILURE_THRESHOLD: u8 = 5;
#[cfg(not(windows))]
const CONFIGURATION_LOCK_TIMEOUT: Duration = Duration::from_secs(5);

const DISCOVERY_MIN_INTERVAL: Duration = Duration::from_secs(15);
const DISCOVERY_MAX_INTERVAL: Duration = Duration::from_secs(120);

struct OwnedTask(tokio::task::JoinHandle<()>);
impl Drop for OwnedTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct CloudflareStatus {
    pub configuration_id: String,
    pub profile_id: String,
    pub server_instance_id: String,
    pub process_generation: i64,
    pub lifecycle: String,
    pub public_origin: Option<String>,
    pub oauth_configured: bool,
    pub observed_authorization: bool,
    pub registration_available: bool,
    pub observed_tool_call: bool,
    pub configured_revision: u64,
    pub applied_revision: Option<u64>,
    pub local_target: String,
    pub reason_code: Option<String>,
}

struct Attempt {
    configuration_id: String,
    profile_id: String,
    revision: u64,
    runtime_revision: u64,
    readiness_path: PathBuf,
    local_target: String,
    network_ready: bool,
    public_failure_count: u8,
    recovery_requested: bool,
    recovery_notify: Arc<Notify>,
    observed_tool_call: bool,
    discovery_verified: Option<bool>,
    discovery_task: Option<OwnedTask>,
    discovery_next_check: Instant,
    discovery_retry_delay: Duration,
    generation: i64,
    probe_nonce: String,
    entry: Option<PublicIngressEntry>,
    last_heartbeat: Instant,
    standalone: bool,
    lifecycle: &'static str,
    reason: Option<&'static str>,
    task: Option<OwnedTask>,
}

impl Attempt {
    fn observe_forwarding(
        &mut self,
        local_ready: bool,
        public_ready: bool,
        recoverable_named: bool,
    ) -> bool {
        if public_ready {
            self.public_failure_count = 0;
            let admission_open = self
                .entry
                .as_ref()
                .is_some_and(|entry| entry.admission_open);
            self.network_ready = local_ready && admission_open;
            if admission_open {
                self.recovery_requested = false;
            }
            if !self.network_ready {
                self.discovery_task.take();
                self.discovery_verified = None;
                self.discovery_retry_delay = DISCOVERY_MIN_INTERVAL;
            }
            return false;
        }
        self.network_ready = false;
        self.discovery_task.take();
        self.discovery_verified = None;
        self.discovery_retry_delay = DISCOVERY_MIN_INTERVAL;
        if !local_ready || !recoverable_named {
            self.public_failure_count = 0;
            return false;
        }
        self.public_failure_count = self.public_failure_count.saturating_add(1);
        if self.public_failure_count >= NAMED_RECOVERY_FAILURE_THRESHOLD && !self.recovery_requested
        {
            self.recovery_requested = true;
            return true;
        }
        false
    }

    // The network observer is the only scheduler. Status polls never create work.
    fn next_discovery_probe(&mut self, now: Instant) -> Option<PublicIngressEntry> {
        if !self.network_ready
            || self.lifecycle != "running"
            || self.discovery_verified == Some(true)
            || self
                .discovery_task
                .as_ref()
                .is_some_and(|task| !task.0.is_finished())
            || now < self.discovery_next_check
        {
            return None;
        }
        let entry = self
            .entry
            .as_ref()
            .filter(|entry| entry.oauth_dynamic_registration_enabled)?;
        self.discovery_next_check = now + self.discovery_retry_delay;
        Some(entry.clone())
    }
}

pub(crate) struct CloudflareControl {
    root: PathBuf,
    ingress_port: u16,
    db: Arc<crate::Database>,
    registry: Arc<crate::RunnerRegistry>,
    config: Arc<crate::Config>,
    instance_id: String,
    generation: std::sync::atomic::AtomicI64,
    attempt: Mutex<Option<Attempt>>,
}

#[derive(Clone, Serialize, Deserialize)]
struct PreparedIngress {
    profile_id: String,
    server_instance_id: String,
    process_generation: i64,
    local_target: String,
    probe_nonce: String,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum ControlRequest {
    Status {
        profile_id: String,
    },
    Start {
        profile_id: String,
        expected_revision: u64,
        server_instance_id: String,
        expected_generation: Option<i64>,
        expected_configuration_id: Option<String>,
    },
    Prepare {
        profile_id: String,
        expected_revision: u64,
        server_instance_id: String,
    },
    Activate {
        profile_id: String,
        expected_revision: u64,
        server_instance_id: String,
        process_generation: i64,
        origin: String,
    },
    Heartbeat {
        profile_id: String,
        server_instance_id: String,
        process_generation: i64,
    },
    Stop {
        profile_id: String,
        server_instance_id: String,
        process_generation: i64,
    },
    ConfigureOauth {
        profile_id: String,
        server_instance_id: String,
        process_generation: i64,
        redirect_uri: String,
        #[serde(default)]
        scopes: Vec<String>,
        #[serde(default)]
        replace: bool,
    },
}

impl CloudflareControl {
    fn profile(&self, id: &str) -> Result<CloudflareTunnelRuntimeProfile, &'static str> {
        #[cfg(not(windows))]
        let profile = {
            let store =
                EnvironmentStore::open(self.root.clone()).map_err(|_| "environment_unavailable")?;
            webcodex_environment::cloudflare_tunnel_profile(&store, id)
                .map_err(|_| "cloudflare_profile_unavailable")?
        };
        #[cfg(windows)]
        let profile = webcodex_environment::load_cloudflare_server_materializations(
            &self.root.join("server"),
        )
        .map_err(|_| "cloudflare_restart_server_required")?
        .into_iter()
        .find(|profile| profile.profile_id == id)
        .ok_or("cloudflare_restart_server_required")?;
        if profile.ingress_port != self.ingress_port {
            return Err("cloudflare_restart_server_required");
        }
        Ok(profile)
    }

    fn current(&self, id: &str, instance: &str, generation: i64) -> bool {
        instance == self.instance_id
            && self.attempt.lock().is_ok_and(|guard| {
                guard.as_ref().is_some_and(|attempt| {
                    attempt.profile_id == id
                        && attempt.generation == generation
                        && matches!(attempt.lifecycle, "starting" | "running")
                })
            })
    }

    fn status(&self, id: &str) -> Result<CloudflareStatus, &'static str> {
        let profile = self.profile(id)?;
        let entry = self
            .db
            .get_public_ingress_entry_for_profile(id)
            .map_err(|_| "ingress_store_unavailable")?;
        let oauth_configured = entry.as_ref().is_some_and(|entry| {
            self.db
                .list_manual_oauth_clients_for_public_ingress(&entry.entry_id)
                .is_ok_and(|clients| !clients.is_empty())
        });
        let guard = self
            .attempt
            .lock()
            .map_err(|_| "ingress_state_unavailable")?;
        let attempt = guard.as_ref().filter(|attempt| attempt.profile_id == id);
        let current = attempt.filter(|attempt| {
            attempt.lifecycle == "running"
                && attempt.configuration_id == profile.configuration_id
                && attempt.runtime_revision == profile.runtime_revision
        });
        let admitted = entry.as_ref().filter(|entry| {
            entry.active
                && entry.admission_open
                && current
                    .and_then(|attempt| attempt.entry.as_ref())
                    .is_some_and(|running| running.fence() == entry.fence())
        });
        let observed_authorization = admitted.is_some_and(|entry| {
            self.db
                .public_ingress_has_observed_authorization(&entry.fence())
                .unwrap_or(false)
        });
        // Activation already verified forwarding to this exact generation. Use the
        // same live owner/epoch/policy check as the discovery endpoint.
        let registration_available = current.is_some_and(|attempt| {
            attempt.network_ready && attempt.discovery_verified == Some(true)
        }) && admitted.is_some_and(|entry| {
            self.db
                .public_ingress_registration_available(&entry.fence())
                .unwrap_or(false)
        });
        Ok(CloudflareStatus {
            configuration_id: profile.configuration_id.clone(),
            profile_id: id.to_owned(),
            server_instance_id: self.instance_id.clone(),
            process_generation: attempt.map_or(0, |attempt| attempt.generation),
            lifecycle: attempt
                .map_or("stopped", |attempt| {
                    if attempt.lifecycle == "running" && !attempt.network_ready {
                        "disconnected"
                    } else {
                        attempt.lifecycle
                    }
                })
                .to_owned(),
            public_origin: admitted.map(|entry| entry.origin.clone()),
            oauth_configured,
            observed_authorization,
            registration_available,
            observed_tool_call: admitted.is_some()
                && current.is_some_and(|attempt| attempt.observed_tool_call),
            configured_revision: profile.revision,
            // Metadata edits keep the same runtime revision and applied identity.
            applied_revision: attempt.filter(|a| a.lifecycle == "running").map(|a| {
                if current.is_some() {
                    profile.revision
                } else {
                    a.revision
                }
            }),
            local_target: profile.local_target,
            reason_code: attempt
                .and_then(|attempt| {
                    attempt.reason.or_else(|| {
                        if attempt.lifecycle == "running" && current.is_none() {
                            return Some("cloudflare_revision_conflict");
                        }
                        if attempt.lifecycle == "running"
                            && attempt.network_ready
                            && profile.oauth_dynamic_registration_enabled
                        {
                            match attempt.discovery_verified {
                                None => return Some("cloudflare_discovery_pending"),
                                Some(false) => return Some("cloudflare_discovery_unavailable"),
                                Some(true) => {}
                            }
                        }

                        (attempt.lifecycle == "running" && !attempt.network_ready)
                            .then_some("network_disconnected")
                    })
                })
                .map(str::to_owned),
        })
    }

    fn prepare(
        &self,
        id: &str,
        revision: u64,
        standalone: bool,
        expected_generation: Option<i64>,
        expected_configuration_id: Option<&str>,
    ) -> Result<PreparedIngress, &'static str> {
        let profile = self.profile(id)?;
        if profile.revision != revision
            || expected_configuration_id.is_some_and(|id| id != profile.configuration_id)
        {
            return Err("cloudflare_revision_conflict");
        }
        if standalone != (profile.host_mode == TunnelHostMode::Standalone) {
            return Err("cloudflare_owner_conflict");
        }
        let user = self
            .db
            .get_user_by_username(&profile.owner_username)
            .map_err(|_| "cloudflare_identity_unavailable")?
            .filter(|user| !user.is_disabled())
            .ok_or("cloudflare_identity_repair_required")?;
        let generation = self
            .generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            .checked_add(1)
            .ok_or("cloudflare_generation_exhausted")?;
        let mut guard = self
            .attempt
            .lock()
            .map_err(|_| "ingress_state_unavailable")?;
        if expected_generation.is_some_and(|generation| {
            generation
                != guard
                    .as_ref()
                    .filter(|a| a.profile_id == id)
                    .map_or(0, |a| a.generation)
        }) {
            return Err("cloudflare_stale_attempt");
        }
        if guard
            .as_ref()
            .is_some_and(|attempt| matches!(attempt.lifecycle, "starting" | "running"))
        {
            return Err("cloudflare_already_active");
        }
        let origin = match &profile.provider {
            TunnelProvider::CloudflareNamed { public_origin, .. } => public_origin.clone(),
            _ => "https://pending.invalid".to_owned(),
        };
        self.db
            .reconcile_public_ingress_configuration(id, &profile.configuration_id)
            .map_err(|_| "ingress_store_unavailable")?;
        let prior = self
            .db
            .get_public_ingress_entry_for_profile(id)
            .map_err(|_| "ingress_store_unavailable")?;
        let spec = PublicIngressEntrySpec {
            oauth_dynamic_registration_enabled: profile.oauth_dynamic_registration_enabled,
            entry_id: prior.as_ref().map_or_else(
                || uuid::Uuid::new_v4().to_string(),
                |entry| entry.entry_id.clone(),
            ),
            profile_id: id.to_owned(),
            mode: if matches!(profile.provider, TunnelProvider::CloudflareNamed { .. }) {
                PublicIngressMode::Named
            } else {
                PublicIngressMode::Quick
            },
            origin,
            owner_user_id: user.id,
            process_generation: generation,
            server_instance_id: self.instance_id.clone(),
        };
        let entry = self
            .db
            .prepare_public_ingress_entry(&spec, prior.as_ref().map(|entry| entry.runtime_revision))
            .map_err(|_| "ingress_store_unavailable")?
            .ok_or("cloudflare_revision_conflict")?;
        let probe_nonce = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        *guard = Some(Attempt {
            configuration_id: profile.configuration_id,
            profile_id: id.to_owned(),
            revision,
            runtime_revision: profile.runtime_revision,
            readiness_path: profile.readiness_path,
            local_target: profile.local_target.clone(),
            network_ready: false,
            public_failure_count: 0,
            recovery_requested: false,
            recovery_notify: Arc::new(Notify::new()),
            observed_tool_call: false,
            discovery_verified: None,
            discovery_task: None,
            discovery_next_check: Instant::now(),
            discovery_retry_delay: DISCOVERY_MIN_INTERVAL,
            generation,
            probe_nonce: probe_nonce.clone(),
            entry: Some(entry),
            last_heartbeat: Instant::now(),
            standalone,
            lifecycle: "starting",
            reason: None,
            task: None,
        });
        Ok(PreparedIngress {
            profile_id: id.to_owned(),
            server_instance_id: self.instance_id.clone(),
            process_generation: generation,
            local_target: profile.local_target,
            probe_nonce,
        })
    }

    async fn activate(
        &self,
        prepared: &PreparedIngress,
        revision: u64,
        origin: &str,
    ) -> Result<PublicIngressEntry, &'static str> {
        if !self.current(
            &prepared.profile_id,
            &prepared.server_instance_id,
            prepared.process_generation,
        ) {
            return Err("cloudflare_stale_attempt");
        }
        let profile = self.profile(&prepared.profile_id)?;
        if profile.revision != revision {
            return Err("cloudflare_revision_conflict");
        }
        match &profile.provider {
            TunnelProvider::CloudflareNamed { public_origin, .. } if origin == public_origin => {}
            TunnelProvider::CloudflareQuick
                if crate::project_entry::cloudflare_transport::valid_quick_origin(origin) => {}
            _ => return Err("cloudflare_origin_mismatch"),
        }
        self.verify_owner(&profile).await?;
        verify_forwarding(origin, prepared, &profile).await?;
        let current_profile = self.profile(&prepared.profile_id)?;
        if current_profile.revision != revision
            || current_profile.configuration_id != profile.configuration_id
            || current_profile.owner_username != profile.owner_username
        {
            return Err("cloudflare_revision_conflict");
        }
        self.verify_owner(&current_profile).await?;
        self.admit_forwarded_ingress(prepared, revision, origin, &profile)
            .await
    }

    #[cfg(not(windows))]
    async fn lock_configuration_for_admission(
        &self,
        host_mode: &TunnelHostMode,
    ) -> Result<webcodex_environment::EnvironmentLock, &'static str> {
        let store =
            EnvironmentStore::open(self.root.clone()).map_err(|_| "environment_unavailable")?;
        // Embedded startup owns an asynchronous task, so a short status/configuration
        // observation must not discard an already verified public connection.
        // Standalone retains immediate failure: its separate control/lease budget
        // must not inherit this wait. No retry task outlives this future.
        let deadline = tokio::time::Instant::now() + CONFIGURATION_LOCK_TIMEOUT;
        loop {
            match store.lock() {
                Ok(lock) => return Ok(lock),
                Err(error) if error.code == "setup_busy" => {
                    let now = tokio::time::Instant::now();
                    if *host_mode != TunnelHostMode::Embedded || now >= deadline {
                        return Err("cloudflare_configuration_busy");
                    }
                    tokio::time::sleep_until(deadline.min(now + Duration::from_millis(50))).await;
                    if tokio::time::Instant::now() >= deadline {
                        return Err("cloudflare_configuration_busy");
                    }
                }
                Err(_) => return Err("environment_unavailable"),
            }
        }
    }

    // The forwarding and Runner ownership proofs precede this final admission
    // stage. Any configuration changes during its bounded wait still fail closed.
    async fn admit_forwarded_ingress(
        &self,
        prepared: &PreparedIngress,
        revision: u64,
        origin: &str,
        profile: &CloudflareTunnelRuntimeProfile,
    ) -> Result<PublicIngressEntry, &'static str> {
        #[cfg(not(windows))]
        let _configuration_lock = self
            .lock_configuration_for_admission(&profile.host_mode)
            .await?;
        // No asynchronous gap may separate the final catalog check and admission.
        let final_profile = self.profile(&prepared.profile_id)?;
        if final_profile.revision != revision
            || final_profile.configuration_id != profile.configuration_id
            || final_profile.owner_username != profile.owner_username
        {
            return Err("cloudflare_revision_conflict");
        }
        let mut guard = self
            .attempt
            .lock()
            .map_err(|_| "ingress_state_unavailable")?;
        let attempt = guard
            .as_mut()
            .filter(|attempt| {
                attempt.profile_id == prepared.profile_id
                    && attempt.generation == prepared.process_generation
                    && matches!(attempt.lifecycle, "starting" | "running")
                    && attempt.revision == revision
                    && attempt.configuration_id == final_profile.configuration_id
            })
            .ok_or("cloudflare_stale_attempt")?;
        let mut entry = attempt.entry.clone().ok_or("cloudflare_stale_attempt")?;
        if !self
            .db
            .get_user_by_username(&final_profile.owner_username)
            .map_err(|_| "cloudflare_identity_unavailable")?
            .is_some_and(|user| !user.is_disabled() && user.id == entry.owner_user_id)
        {
            return Err("cloudflare_owner_repair_required");
        }
        if entry.origin != origin {
            entry = self
                .db
                .finalize_public_ingress_origin(&entry.fence(), origin)
                .map_err(|_| "ingress_store_unavailable")?
                .ok_or("cloudflare_stale_attempt")?;
        }
        let admission_restored = if attempt.lifecycle == "running" && !entry.admission_open {
            self.db
                .set_public_ingress_admission_paused(&entry.fence(), false)
                .map_err(|_| "ingress_store_unavailable")?
        } else {
            self.db
                .set_public_ingress_admission(&entry.fence(), true)
                .map_err(|_| "ingress_store_unavailable")?
        };
        if !admission_restored {
            return Err("cloudflare_stale_attempt");
        }
        webcodex_environment::write_embedded_tunnel_health(
            &attempt.readiness_path,
            attempt.runtime_revision,
            true,
            true,
        )
        .map_err(|_| "cloudflare_health_unavailable")?;
        entry.active = true;
        entry.admission_open = true;
        attempt.entry = Some(entry.clone());
        attempt.lifecycle = "running";
        attempt.reason = None;
        attempt.network_ready = true;
        attempt.public_failure_count = 0;
        attempt.recovery_requested = false;
        attempt.last_heartbeat = Instant::now();
        Ok(entry)
    }

    fn mark_disconnected(&self, prepared: &PreparedIngress) -> Result<(), &'static str> {
        let mut guard = self
            .attempt
            .lock()
            .map_err(|_| "ingress_state_unavailable")?;
        let attempt = guard
            .as_mut()
            .filter(|attempt| {
                attempt.profile_id == prepared.profile_id
                    && attempt.generation == prepared.process_generation
                    && attempt.lifecycle == "running"
            })
            .ok_or("cloudflare_stale_attempt")?;
        if let Some(entry) = attempt.entry.as_mut() {
            if !self
                .db
                .set_public_ingress_admission_paused(&entry.fence(), true)
                .map_err(|_| "ingress_store_unavailable")?
            {
                return Err("cloudflare_stale_attempt");
            }
            entry.admission_open = false;
        }
        attempt.network_ready = false;
        attempt.public_failure_count = NAMED_RECOVERY_FAILURE_THRESHOLD;
        attempt.recovery_requested = true;
        attempt.reason = Some("network_disconnected");
        webcodex_environment::write_embedded_tunnel_health(
            &attempt.readiness_path,
            attempt.runtime_revision,
            false,
            false,
        )
        .map_err(|_| "cloudflare_health_unavailable")?;
        Ok(())
    }

    async fn verify_owner(
        &self,
        profile: &CloudflareTunnelRuntimeProfile,
    ) -> Result<(), &'static str> {
        self.wait_for_owner(profile, Duration::from_secs(10)).await
    }

    async fn wait_for_owner(
        &self,
        profile: &CloudflareTunnelRuntimeProfile,
        budget: Duration,
    ) -> Result<(), &'static str> {
        let client_id = profile
            .runner_client_id
            .as_deref()
            .ok_or("cloudflare_identity_repair_required")?;
        let deadline = tokio::time::Instant::now() + budget;
        loop {
            if let Some(runner) = self
                .registry
                .get_runner_view_for_auth(client_id, None)
                .await
            {
                if runner.owner.as_deref() != Some(profile.owner_username.as_str()) {
                    return Err("cloudflare_owner_repair_required");
                }
                if runner.connected {
                    break;
                }
            }
            if tokio::time::Instant::now() >= deadline {
                return Err("cloudflare_runner_unavailable");
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Ok(())
    }

    // Upgrade restoration starts Server before Runner. Keep one cancellable
    // attempt pending through that handoff, before launching any transport.
    async fn verify_autostart_owner(
        &self,
        profile: &CloudflareTunnelRuntimeProfile,
        generation: i64,
    ) -> Result<(), &'static str> {
        self.wait_for_owner(profile, START_TIMEOUT).await?;
        let current = self.profile(&profile.profile_id)?;
        if !current.autostart
            || current.host_mode != TunnelHostMode::Embedded
            || current.configuration_id != profile.configuration_id
            || current.revision != profile.revision
            || current.runtime_revision != profile.runtime_revision
            || current.runner_client_id != profile.runner_client_id
            || current.owner_username != profile.owner_username
            || !self.current(&profile.profile_id, &self.instance_id, generation)
        {
            return Err("cloudflare_stale_attempt");
        }
        Ok(())
    }

    fn stop(
        &self,
        id: &str,
        instance: &str,
        generation: i64,
        reason: Option<&'static str>,
    ) -> Result<(), &'static str> {
        if instance != self.instance_id {
            return Err("cloudflare_stale_attempt");
        }
        let mut guard = self
            .attempt
            .lock()
            .map_err(|_| "ingress_state_unavailable")?;
        let attempt = guard
            .as_mut()
            .filter(|attempt| attempt.profile_id == id && attempt.generation == generation)
            .ok_or("cloudflare_stale_attempt")?;
        if let Some(entry) = &attempt.entry {
            self.db
                .set_public_ingress_admission(&entry.fence(), false)
                .map_err(|_| "ingress_store_unavailable")?;
        }
        attempt.lifecycle = if reason.is_some() { "error" } else { "stopped" };
        attempt.reason = reason;
        if let Some(reason) = reason {
            tracing::warn!(profile_id = %id, generation, reason, "Public ingress attempt ended");
        }
        attempt.entry = None;
        attempt.network_ready = false;
        attempt.task.take();
        attempt.discovery_task.take();
        let _ = webcodex_environment::write_embedded_tunnel_health(
            &attempt.readiness_path,
            attempt.runtime_revision,
            false,
            false,
        );
        Ok(())
    }

    fn start(
        self: &Arc<Self>,
        id: &str,
        revision: u64,
        interactive: bool,
        expected_generation: Option<i64>,
        expected_configuration_id: Option<&str>,
    ) -> Result<(), &'static str> {
        let prepared = self.prepare(
            id,
            revision,
            false,
            expected_generation,
            expected_configuration_id,
        )?;
        let profile = match self.profile(id).and_then(|profile| {
            if profile.revision != revision
                || expected_configuration_id.is_some_and(|id| id != profile.configuration_id)
            {
                return Err("cloudflare_revision_conflict");
            }
            Ok(profile)
        }) {
            Ok(profile) => profile,
            Err(reason) => {
                let _ = self.stop(
                    id,
                    &prepared.server_instance_id,
                    prepared.process_generation,
                    Some(reason),
                );
                return Err(reason);
            }
        };
        let weak = Arc::downgrade(self);
        let generation = prepared.process_generation;
        let recovery_notify = self
            .attempt
            .lock()
            .ok()
            .and_then(|guard| {
                guard
                    .as_ref()
                    .filter(|attempt| attempt.profile_id == id && attempt.generation == generation)
                    .map(|attempt| attempt.recovery_notify.clone())
            })
            .ok_or("cloudflare_stale_attempt")?;
        let task = tokio::spawn(async move {
            let result: Result<(), &'static str> = async {
                let control = weak.upgrade().ok_or("cloudflare_stopped")?;
                if interactive {
                    control.verify_owner(&profile).await?;
                } else {
                    control.verify_autostart_owner(&profile, generation).await?;
                }
                drop(control);
                let progress = |stage: &'static str| {
                    if let Some(control) = weak.upgrade() {
                        if let Ok(mut guard) = control.attempt.lock() {
                            if let Some(current) = guard
                                .as_mut()
                                .filter(|a| a.generation == generation && a.lifecycle == "starting")
                            {
                                current.reason = Some(stage);
                            }
                        };
                    }
                };
                let binary = if interactive {
                    prepare_cloudflared_interactive(progress).await
                } else {
                    prepare_cloudflared().await
                }
                .map_err(|error| error.code)?;
                progress("cloudflare_transport_start");
                let deadline = Instant::now() + START_TIMEOUT;
                let (origin, mut transport) = match &profile.provider {
                    TunnelProvider::CloudflareNamed {
                        public_origin,
                        protocol,
                        ..
                    } => (
                        public_origin.clone(),
                        CloudflareTransport::start_named(
                            &binary,
                            public_origin,
                            *protocol,
                            profile
                                .token_file
                                .as_deref()
                                .ok_or("cloudflare_token_unavailable")?,
                            deadline,
                        )
                        .await
                        .map_err(start_failure_code)?,
                    ),
                    TunnelProvider::CloudflareQuick => {
                        CloudflareTransport::start_quick(&binary, &profile.local_target, deadline)
                            .await
                            .map_err(start_failure_code)?
                    }
                    _ => return Err("cloudflare_provider_invalid"),
                };
                let control = weak.upgrade().ok_or("cloudflare_stopped")?;
                control.activate(&prepared, revision, &origin).await?;
                drop(control);
                if matches!(&profile.provider, TunnelProvider::CloudflareNamed { .. }) {
                    supervise_named_transport(
                        weak.clone(),
                        profile,
                        prepared.clone(),
                        revision,
                        origin,
                        binary,
                        transport,
                        recovery_notify,
                    )
                    .await
                } else {
                    let _ = transport.wait_for_exit().await;
                    Err("cloudflare_process_exited")
                }
            }
            .await;
            if let (Some(control), Err(reason)) = (weak.upgrade(), result) {
                let _ = control.stop(
                    &prepared.profile_id,
                    &prepared.server_instance_id,
                    prepared.process_generation,
                    Some(reason),
                );
            }
        });
        if let Ok(mut guard) = self.attempt.lock() {
            if let Some(attempt) = guard
                .as_mut()
                .filter(|attempt| attempt.profile_id == id && attempt.generation == generation)
            {
                attempt.task = Some(OwnedTask(task));
                return Ok(());
            }
        }
        task.abort();
        Err("cloudflare_stale_attempt")
    }
}

const NAMED_RECONNECT_MAX_BACKOFF: u64 = 30;
const NAMED_RECONNECT_MAX_ATTEMPTS_PER_WINDOW: u8 = 8;
const NAMED_RECONNECT_WINDOW: Duration = Duration::from_secs(300);
const NAMED_RECONNECT_STABLE_RESET: Duration = Duration::from_secs(300);

fn named_reconnect_delay(attempt: u32) -> Duration {
    Duration::from_secs((1_u64 << attempt.min(5)).min(NAMED_RECONNECT_MAX_BACKOFF))
}

fn retryable_named_failure(reason: &str) -> bool {
    matches!(
        reason,
        "cloudflare_process_exited"
            | "cloudflare_start_failed"
            | "cloudflare_probe_unavailable"
            | "cloudflare_probe_http_502"
            | "cloudflare_probe_http_503"
            | "cloudflare_probe_http_530"
            | "cloudflare_forwarding_timeout"
    )
}

async fn supervise_named_transport(
    weak: Weak<CloudflareControl>,
    profile: CloudflareTunnelRuntimeProfile,
    prepared: PreparedIngress,
    revision: u64,
    origin: String,
    binary: PathBuf,
    mut transport: CloudflareTransport,
    recovery_notify: Arc<Notify>,
) -> Result<(), &'static str> {
    let (protocol, token_file) = match &profile.provider {
        TunnelProvider::CloudflareNamed { protocol, .. } => (
            *protocol,
            profile
                .token_file
                .as_deref()
                .ok_or("cloudflare_token_unavailable")?,
        ),
        _ => return Err("cloudflare_provider_invalid"),
    };
    let mut retry_attempt = 0_u32;
    let mut attempts_in_window = 0_u8;
    let mut window_started = Instant::now();
    let mut stable_since = Instant::now();

    loop {
        let recovery_requested = transport
            .wait_for_exit_or_recovery(&recovery_notify)
            .await
            .map_err(|_| "cloudflare_process_exited")?;
        if stable_since.elapsed() >= NAMED_RECONNECT_STABLE_RESET {
            retry_attempt = 0;
            attempts_in_window = 0;
            window_started = Instant::now();
        }

        let control = weak.upgrade().ok_or("cloudflare_stopped")?;
        control.mark_disconnected(&prepared)?;
        if recovery_requested {
            match control.activate(&prepared, revision, &origin).await {
                Ok(_) => {
                    stable_since = Instant::now();
                    continue;
                }
                Err(reason) if retryable_named_failure(reason) => {}
                Err(reason) => return Err(reason),
            }
            drop(control);
            transport
                .stop()
                .await
                .map_err(|_| "cloudflare_start_failed")?;
        } else {
            drop(control);
        }

        loop {
            if window_started.elapsed() >= NAMED_RECONNECT_WINDOW {
                attempts_in_window = 0;
                retry_attempt = 0;
                window_started = Instant::now();
            }
            if attempts_in_window >= NAMED_RECONNECT_MAX_ATTEMPTS_PER_WINDOW {
                let cooldown = NAMED_RECONNECT_WINDOW.saturating_sub(window_started.elapsed());
                tokio::time::sleep(cooldown).await;
                attempts_in_window = 0;
                retry_attempt = 0;
                window_started = Instant::now();
            }
            let delay = named_reconnect_delay(retry_attempt);
            retry_attempt = retry_attempt.saturating_add(1);
            attempts_in_window = attempts_in_window.saturating_add(1);
            tokio::time::sleep(delay).await;

            let control = weak.upgrade().ok_or("cloudflare_stopped")?;
            if !control.current(
                &prepared.profile_id,
                &prepared.server_instance_id,
                prepared.process_generation,
            ) {
                return Err("cloudflare_stale_attempt");
            }
            let current_profile = control.profile(&prepared.profile_id)?;
            if current_profile.revision != revision
                || current_profile.configuration_id != profile.configuration_id
                || current_profile.runtime_revision != profile.runtime_revision
                || current_profile.owner_username != profile.owner_username
                || current_profile.local_target != profile.local_target
                || current_profile.token_file != profile.token_file
            {
                return Err("cloudflare_revision_conflict");
            }
            drop(control);

            let mut next = match CloudflareTransport::start_named(
                &binary,
                &origin,
                protocol,
                token_file,
                Instant::now() + START_TIMEOUT,
            )
            .await
            {
                Ok(transport) => transport,
                Err(error) => {
                    let reason = start_failure_code(error);
                    if retryable_named_failure(reason) {
                        tracing::warn!(
                            profile_id = %prepared.profile_id,
                            generation = prepared.process_generation,
                            retry_attempt,
                            reason,
                            "Cloudflare Named Tunnel reconnect attempt failed"
                        );
                        continue;
                    }
                    return Err(reason);
                }
            };

            let control = weak.upgrade().ok_or("cloudflare_stopped")?;
            match control.activate(&prepared, revision, &origin).await {
                Ok(_) => {
                    tracing::info!(
                        profile_id = %prepared.profile_id,
                        generation = prepared.process_generation,
                        retry_attempt,
                        "Cloudflare Named Tunnel recovered"
                    );
                    transport = next;
                    stable_since = Instant::now();
                    break;
                }
                Err(reason) if retryable_named_failure(reason) => {
                    drop(control);
                    next.stop().await.map_err(|_| "cloudflare_start_failed")?;
                    tracing::warn!(
                        profile_id = %prepared.profile_id,
                        generation = prepared.process_generation,
                        retry_attempt,
                        reason,
                        "Cloudflare Named Tunnel recovery probe failed"
                    );
                }
                Err(reason) => {
                    drop(control);
                    next.stop().await.map_err(|_| "cloudflare_start_failed")?;
                    return Err(reason);
                }
            }
        }
    }
}

fn probe_client() -> Result<reqwest::Client, &'static str> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(3))
        .build()
        .map_err(|_| "cloudflare_probe_unavailable")
}

async fn probe_json<T: serde::de::DeserializeOwned>(
    client: &reqwest::Client,
    origin: &str,
    path: &str,
    limit: usize,
) -> Result<T, &'static str> {
    let mut response = client
        .get(format!("{origin}{path}"))
        .send()
        .await
        .map_err(|_| "cloudflare_probe_unavailable")?;
    if !response.status().is_success() {
        // A status is evidence about this request only. Never retain the
        // response body, redirect target or arbitrary upstream text.
        return Err(match response.status().as_u16() {
            300..=399 => "cloudflare_probe_redirect",
            401 | 403 => "cloudflare_probe_denied",
            404 => "cloudflare_probe_http_404",
            502 => "cloudflare_probe_http_502",
            503 => "cloudflare_probe_http_503",
            530 => "cloudflare_probe_http_530",
            _ => "cloudflare_probe_http_error",
        });
    }
    if response
        .content_length()
        .is_some_and(|length| length > limit as u64)
    {
        return Err("cloudflare_forwarding_mismatch");
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "cloudflare_probe_unavailable")?
    {
        if bytes.len().saturating_add(chunk.len()) > limit {
            return Err("cloudflare_forwarding_mismatch");
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| "cloudflare_forwarding_mismatch")
}

fn discovery_matches(
    origin: &str,
    resource: &serde_json::Value,
    server: &serde_json::Value,
) -> bool {
    resource["resource"] == format!("{origin}/mcp")
        && resource["authorization_servers"] == serde_json::json!([origin])
        && server["issuer"] == origin
        && server["registration_endpoint"] == format!("{origin}/oauth/register")
        && server["authorization_endpoint"] == format!("{origin}/oauth/authorize")
        && server["token_endpoint"] == format!("{origin}/oauth/token")
}

async fn verify_discovery(origin: &str) -> bool {
    let Ok(client) = probe_client() else {
        return false;
    };
    let (resource, server) = tokio::join!(
        probe_json(
            &client,
            origin,
            "/.well-known/oauth-protected-resource",
            16 * 1024
        ),
        probe_json(
            &client,
            origin,
            "/.well-known/oauth-authorization-server",
            16 * 1024
        ),
    );
    matches!((resource, server), (Ok(resource), Ok(server)) if discovery_matches(origin, &resource, &server))
}

async fn forwarding_matches(
    client: &reqwest::Client,
    origin: &str,
    prepared: &PreparedIngress,
) -> Result<(), &'static str> {
    let path = crate::route_metadata::spec(FORWARDING_PROBE_ROUTE).path;
    let observed = probe_json::<PreparedIngress>(client, origin, path, 4096).await?;
    if observed.profile_id != prepared.profile_id
        || observed.server_instance_id != prepared.server_instance_id
        || observed.process_generation != prepared.process_generation
        || !crate::config::constant_time_eq(
            observed.probe_nonce.as_bytes(),
            prepared.probe_nonce.as_bytes(),
        )
    {
        return Err("cloudflare_forwarding_mismatch");
    }
    Ok(())
}

fn forwarding_timeout(provider: &TunnelProvider, host_mode: &TunnelHostMode) -> Duration {
    match (provider, host_mode) {
        (TunnelProvider::CloudflareQuick, TunnelHostMode::Embedded) => QUICK_FORWARDING_TIMEOUT,
        // Existing standalone service/control deadlines remain unchanged.
        _ => START_TIMEOUT,
    }
}

async fn verify_forwarding(
    origin: &str,
    prepared: &PreparedIngress,
    profile: &CloudflareTunnelRuntimeProfile,
) -> Result<(), &'static str> {
    let client = probe_client()?;
    wait_for_forwarding(
        forwarding_timeout(&profile.provider, &profile.host_mode),
        || forwarding_matches(&client, origin, prepared),
    )
    .await
}

async fn wait_for_forwarding<F, Fut>(timeout: Duration, mut probe: F) -> Result<(), &'static str>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<(), &'static str>>,
{
    let deadline = tokio::time::Instant::now() + timeout;
    let mut last_reason = "cloudflare_forwarding_timeout";
    loop {
        if tokio::time::Instant::now() >= deadline {
            return Err(last_reason);
        }
        match tokio::time::timeout_at(deadline, probe()).await {
            Ok(Ok(())) => return Ok(()),
            Ok(Err("cloudflare_forwarding_mismatch")) => {
                return Err("cloudflare_forwarding_mismatch")
            }
            Ok(Err(reason)) => last_reason = reason,
            Err(_) => return Err(last_reason),
        }
        tokio::time::sleep_until(
            (tokio::time::Instant::now() + Duration::from_millis(250)).min(deadline),
        )
        .await;
    }
}

impl CloudflareControl {
    fn record_discovery(&self, entry: &PublicIngressEntry, check: Instant, verified: bool) {
        let Ok(profile) = self.profile(&entry.profile_id) else {
            return;
        };
        let Ok(mut guard) = self.attempt.lock() else {
            return;
        };
        let Some(attempt) = guard.as_mut().filter(|attempt| {
            profile.oauth_dynamic_registration_enabled
                && attempt.lifecycle == "running"
                && attempt.network_ready
                && attempt.discovery_task.is_some()
                && attempt.discovery_next_check == check
                && attempt.profile_id == entry.profile_id
                && attempt.configuration_id == profile.configuration_id
                && attempt.runtime_revision == profile.runtime_revision
                && attempt
                    .entry
                    .as_ref()
                    .is_some_and(|running| running.fence() == entry.fence())
        }) else {
            return;
        };
        if !self
            .db
            .get_public_ingress_entry_for_profile(&entry.profile_id)
            .ok()
            .flatten()
            .is_some_and(|live| live.active && live.admission_open && live.fence() == entry.fence())
        {
            return;
        }
        attempt.discovery_verified = Some(verified);
        if !verified {
            attempt.discovery_retry_delay =
                (attempt.discovery_retry_delay * 2).min(DISCOVERY_MAX_INTERVAL);
        }
    }

    async fn observe_network(self: &Arc<Self>) {
        let target = self.attempt.lock().ok().and_then(|guard| {
            guard
                .as_ref()
                .filter(|attempt| attempt.lifecycle == "running")
                .and_then(|attempt| {
                    attempt.entry.as_ref().map(|entry| {
                        (
                            entry.origin.clone(),
                            PreparedIngress {
                                profile_id: attempt.profile_id.clone(),
                                server_instance_id: self.instance_id.clone(),
                                process_generation: attempt.generation,
                                local_target: attempt.local_target.clone(),
                                probe_nonce: attempt.probe_nonce.clone(),
                            },
                            matches!(&entry.mode, PublicIngressMode::Named) && !attempt.standalone,
                        )
                    })
                })
        });
        let Some((origin, prepared, named_embedded)) = target else {
            return;
        };
        let (local_ready, public_ready) = match probe_client() {
            Ok(client) if named_embedded => {
                let local_ready = forwarding_matches(&client, &prepared.local_target, &prepared)
                    .await
                    .is_ok();
                let public_ready = local_ready
                    && forwarding_matches(&client, &origin, &prepared)
                        .await
                        .is_ok();
                (local_ready, public_ready)
            }
            Ok(client) => (
                true,
                forwarding_matches(&client, &origin, &prepared)
                    .await
                    .is_ok(),
            ),
            Err(_) => (false, false),
        };
        let mut recovery = None;
        if let Ok(mut guard) = self.attempt.lock() {
            if let Some(attempt) = guard.as_mut().filter(|attempt| {
                attempt.profile_id == prepared.profile_id
                    && attempt.generation == prepared.process_generation
                    && attempt.lifecycle == "running"
            }) {
                if attempt.observe_forwarding(local_ready, public_ready, named_embedded) {
                    recovery = Some(attempt.recovery_notify.clone());
                }
                if let Some(entry) = attempt.next_discovery_probe(Instant::now()) {
                    let check = attempt.discovery_next_check;
                    let control = Arc::downgrade(self);
                    attempt.discovery_task = Some(OwnedTask(tokio::spawn(async move {
                        let verified = verify_discovery(&entry.origin).await;
                        if let Some(control) = control.upgrade() {
                            control.record_discovery(&entry, check, verified);
                        }
                    })));
                }
                let ready = local_ready
                    && public_ready
                    && attempt
                        .entry
                        .as_ref()
                        .is_some_and(|entry| entry.admission_open);
                let _ = webcodex_environment::write_embedded_tunnel_health(
                    &attempt.readiness_path,
                    attempt.runtime_revision,
                    ready,
                    ready,
                );
            }
        }
        if let Some(recovery) = recovery {
            recovery.notify_one();
        }
    }
}

#[handler]
async fn forwarding_probe(depot: &mut Depot, res: &mut Response) {
    let Ok(control) = depot.obtain::<Arc<CloudflareControl>>() else {
        res.status_code(StatusCode::SERVICE_UNAVAILABLE);
        return;
    };
    if let Ok(guard) = control.attempt.lock() {
        if let Some(attempt) = guard
            .as_ref()
            .filter(|attempt| matches!(attempt.lifecycle, "starting" | "running"))
        {
            res.headers_mut().insert(
                "cache-control",
                salvo::http::HeaderValue::from_static("no-store"),
            );
            res.render(Json(PreparedIngress {
                profile_id: attempt.profile_id.clone(),
                server_instance_id: control.instance_id.clone(),
                process_generation: attempt.generation,
                local_target: String::new(),
                probe_nonce: attempt.probe_nonce.clone(),
            }));
            return;
        }
    }
    res.status_code(StatusCode::SERVICE_UNAVAILABLE);
}

impl ControlRequest {
    fn profile_id(&self) -> &str {
        match self {
            Self::Status { profile_id }
            | Self::Start { profile_id, .. }
            | Self::Prepare { profile_id, .. }
            | Self::Activate { profile_id, .. }
            | Self::Heartbeat { profile_id, .. }
            | Self::Stop { profile_id, .. }
            | Self::ConfigureOauth { profile_id, .. } => profile_id,
        }
    }
}

#[handler]
pub(crate) async fn cloudflare_control_handler(
    req: &mut Request,
    depot: &mut Depot,
    res: &mut Response,
) {
    res.headers_mut().insert(
        "cache-control",
        salvo::http::HeaderValue::from_static("no-store"),
    );
    let Some(control) = depot
        .obtain::<Option<Arc<CloudflareControl>>>()
        .ok()
        .cloned()
        .flatten()
    else {
        res.status_code(StatusCode::SERVICE_UNAVAILABLE);
        res.render(Json(serde_json::json!({"error":"cloudflare_ingress_not_applied","next_action":"restart_server"})));
        return;
    };
    if let Err((status, _, message)) = crate::auth::require_json_same_origin(req) {
        res.status_code(StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST));
        res.render(Json(serde_json::json!({"error":message})));
        return;
    }
    let request = match req.payload().await {
        Ok(bytes) if bytes.len() <= 16 * 1024 => {
            serde_json::from_slice::<ControlRequest>(bytes).ok()
        }
        _ => None,
    };
    let Some(request) = request else {
        res.status_code(StatusCode::BAD_REQUEST);
        res.render(Json(
            serde_json::json!({"error":"invalid_cloudflare_request"}),
        ));
        return;
    };
    let auth = depot.obtain::<crate::auth::AuthContext>().ok();
    let profile = match control.profile(request.profile_id()) {
        Ok(profile) => profile,
        Err(reason) => {
            res.status_code(StatusCode::CONFLICT);
            res.render(Json(serde_json::json!({"error":reason})));
            return;
        }
    };
    let admitted = auth.is_some_and(|auth| {
        auth.is_bootstrap()
            || (auth.kind == crate::auth::AuthKind::ApiToken
                && auth.username.as_deref() == Some(&profile.owner_username)
                && auth.has_scope(webcodex_core::authority::SCOPE_RUNNER_MANAGE))
    });
    if !admitted {
        res.status_code(StatusCode::FORBIDDEN);
        res.render(Json(
            serde_json::json!({"error":"cloudflare_owner_required"}),
        ));
        return;
    }
    let result: Result<serde_json::Value, &'static str> = async {
        let id = request.profile_id().to_owned();
        match request {
            ControlRequest::Status { .. } => {}
            ControlRequest::Start {
                expected_generation,
                expected_configuration_id,
                expected_revision,
                server_instance_id,
                ..
            } => {
                if server_instance_id != control.instance_id {
                    return Err("cloudflare_stale_attempt");
                }
                control.start(
                    &id,
                    expected_revision,
                    true,
                    expected_generation,
                    expected_configuration_id.as_deref(),
                )?;
            }
            ControlRequest::Prepare {
                expected_revision,
                server_instance_id,
                ..
            } => {
                if server_instance_id != control.instance_id || !profile.autostart {
                    return Err("cloudflare_stale_attempt");
                }
                control.verify_owner(&profile).await?;
                return serde_json::to_value(control.prepare(
                    &id,
                    expected_revision,
                    true,
                    None,
                    None,
                )?)
                .map_err(|_| "cloudflare_state_unavailable");
            }
            ControlRequest::Activate {
                expected_revision,
                server_instance_id,
                process_generation,
                origin,
                ..
            } => {
                let prepared = {
                    let guard = control
                        .attempt
                        .lock()
                        .map_err(|_| "ingress_state_unavailable")?;
                    let attempt = guard
                        .as_ref()
                        .filter(|attempt| {
                            attempt.profile_id == id && attempt.generation == process_generation
                        })
                        .ok_or("cloudflare_stale_attempt")?;
                    PreparedIngress {
                        profile_id: id.clone(),
                        server_instance_id,
                        process_generation,
                        local_target: profile.local_target.clone(),
                        probe_nonce: attempt.probe_nonce.clone(),
                    }
                };
                control
                    .activate(&prepared, expected_revision, &origin)
                    .await?;
            }
            ControlRequest::Heartbeat {
                server_instance_id,
                process_generation,
                ..
            } => {
                if server_instance_id != control.instance_id {
                    return Err("cloudflare_stale_attempt");
                }
                let mut guard = control
                    .attempt
                    .lock()
                    .map_err(|_| "ingress_state_unavailable")?;
                let attempt = guard
                    .as_mut()
                    .filter(|attempt| {
                        attempt.profile_id == id
                            && attempt.generation == process_generation
                            && matches!(attempt.lifecycle, "starting" | "running")
                    })
                    .ok_or("cloudflare_stale_attempt")?;
                attempt.last_heartbeat = Instant::now();
            }
            ControlRequest::Stop {
                server_instance_id,
                process_generation,
                ..
            } => control.stop(&id, &server_instance_id, process_generation, None)?,
            ControlRequest::ConfigureOauth {
                server_instance_id,
                process_generation,
                redirect_uri,
                scopes,
                replace,
                ..
            } => {
                if server_instance_id != control.instance_id {
                    return Err("cloudflare_stale_attempt");
                }
                // Provisioning is a protected owner operation. A normal coding PAT
                // is never silently upgraded to account administration.
                if !auth.is_some_and(|auth| {
                    auth.is_bootstrap() || auth.has_scope(crate::auth::SCOPE_ADMIN)
                }) {
                    return Err("cloudflare_owner_administration_required");
                }
                return control.provision_oauth(
                    &id,
                    process_generation,
                    &redirect_uri,
                    scopes,
                    replace,
                );
            }
        }
        serde_json::to_value(control.status(&id)?).map_err(|_| "cloudflare_state_unavailable")
    }
    .await;
    match result {
        Ok(value) => {
            res.render(Json(value));
        }
        Err(reason) => {
            res.status_code(StatusCode::CONFLICT);
            res.render(Json(serde_json::json!({"error":reason})));
        }
    }
}

impl CloudflareControl {
    fn provision_oauth(
        &self,
        id: &str,
        process_generation: i64,
        redirect_uri: &str,
        scopes: Vec<String>,
        replace: bool,
    ) -> Result<serde_json::Value, &'static str> {
        // A delayed configuration request must retain the process target the
        // caller observed, including when a Quick profile has since restarted.
        if !self.current(id, &self.instance_id, process_generation) {
            return Err("cloudflare_stale_attempt");
        }
        crate::oauth_http::validate_redirect_uri(redirect_uri)
            .map_err(|_| "cloudflare_redirect_invalid")?;
        let entry = self
            .db
            .get_public_ingress_entry_for_profile(id)
            .map_err(|_| "ingress_store_unavailable")?
            .ok_or("cloudflare_start_required")?;
        if entry.server_instance_id != self.instance_id
            || entry.process_generation != process_generation
        {
            return Err("cloudflare_stale_attempt");
        }
        let profile = self.profile(id)?;
        // A standalone lease may outlive deletion and same-name recreation.
        // Retained monotonic profile revisions also fence that replacement.
        if !self
            .attempt
            .lock()
            .map_err(|_| "ingress_state_unavailable")?
            .as_ref()
            .is_some_and(|attempt| {
                attempt.profile_id == id
                    && attempt.generation == process_generation
                    && attempt.revision == profile.revision
            })
        {
            return Err("cloudflare_stale_attempt");
        }
        let user = self
            .db
            .get_user_by_username(&profile.owner_username)
            .map_err(|_| "cloudflare_identity_unavailable")?
            .ok_or("cloudflare_identity_repair_required")?;
        if user.id != entry.owner_user_id || user.is_disabled() {
            return Err("cloudflare_owner_repair_required");
        }
        let scopes = if scopes.is_empty() {
            webcodex_core::authority::profiles::ORDINARY_TOOLS
                .iter()
                .map(|scope| (*scope).to_owned())
                .collect()
        } else {
            scopes
        };
        if scopes.len() > 64
            || scopes
                .iter()
                .any(|scope| !crate::oauth_http::public_ingress_scope_allowed(scope))
        {
            return Err("cloudflare_scope_invalid");
        }
        let clients = self
            .db
            .list_manual_oauth_clients_for_public_ingress(&entry.entry_id)
            .map_err(|_| "ingress_store_unavailable")?;
        for client in &clients {
            if !replace {
                if client.redirect_uris != redirect_uri || client.allowed_scopes != scopes.join(" ")
                {
                    return Err("cloudflare_oauth_replace_required");
                }
                if !self
                    .db
                    .oauth_client_matches_public_ingress(&client.client_id, &entry.fence())
                    .map_err(|_| "ingress_store_unavailable")?
                {
                    return Err("cloudflare_stale_attempt");
                }
                return Ok(
                    serde_json::json!({"client_id":client.client_id,"client_secret":null,"already_configured":true}),
                );
            }
        }
        let secret = crate::auth::generate_oauth_client_secret();
        let client = crate::models::OAuthClientRecord {
            id: uuid::Uuid::new_v4().to_string(),
            client_id: crate::auth::generate_oauth_client_id(),
            dynamic_registration: None,
            client_secret_hash: crate::auth::hash_token(&secret),
            name: profile.profile_id,
            owner_user_id: Some(user.id),
            owner_project_grant_id: None,
            owner_shared_key_hash: None,
            redirect_uris: redirect_uri.to_owned(),
            allowed_scopes: scopes.join(" "),
            created_at: chrono::Utc::now().timestamp(),
            revoked_at: None,
        };
        if !self
            .db
            .insert_public_ingress_oauth_client(&client, &entry.fence(), replace)
            .map_err(|_| "ingress_store_unavailable")?
        {
            return Err("cloudflare_stale_attempt");
        }
        Ok(
            serde_json::json!({"client_id":client.client_id,"client_secret":secret,"already_configured":false}),
        )
    }
}

/// Only the public listener supplies both the request entry and its process owner.
pub(crate) fn observe_successful_tool_call(depot: &Depot) {
    let (Some(entry), Ok(control)) = (
        crate::public_ingress_auth::entry(depot),
        depot.obtain::<Arc<CloudflareControl>>(),
    ) else {
        return;
    };
    if let Ok(mut guard) = control.attempt.lock() {
        if let Some(attempt) = guard.as_mut().filter(|attempt| {
            attempt.lifecycle == "running"
                && attempt
                    .entry
                    .as_ref()
                    .is_some_and(|running| running.fence() == entry.fence())
        }) {
            attempt.observed_tool_call = true;
        }
    }
}

struct PublicSnapshot;
#[async_trait]
impl Handler for PublicSnapshot {
    async fn handle(
        &self,
        req: &mut Request,
        depot: &mut Depot,
        res: &mut Response,
        ctrl: &mut FlowCtrl,
    ) {
        let Some(control) = depot.obtain::<Arc<CloudflareControl>>().ok().cloned() else {
            res.status_code(StatusCode::SERVICE_UNAVAILABLE);
            ctrl.skip_rest();
            return;
        };
        let entry = control
            .db
            .get_active_public_ingress_entry()
            .ok()
            .flatten()
            .filter(|entry| {
                entry.server_instance_id == control.instance_id && entry.admission_open
            });
        let Some(entry) = entry else {
            res.status_code(StatusCode::SERVICE_UNAVAILABLE);
            ctrl.skip_rest();
            return;
        };
        let mut config = (*control.config).clone();
        config.oauth2.enabled = true;
        config.oauth2.require_pkce = true;
        config.oauth2.issuer = Some(entry.origin.clone());
        config.oauth2.dcr_owner_user_id = None;
        config.oauth2.shared_key_bridge_enabled = false;
        config.oauth2.project_share_grant_id = None;
        config.oauth2.project_share_session_id = None;
        depot.inject(Arc::new(config));
        depot.inject(PublicIngressRequest(entry));
        if let Err((status, _, message)) =
            crate::public_ingress_auth::require_authority(req, depot, &control.config)
        {
            res.status_code(StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST));
            res.render(Json(serde_json::json!({"error":message})));
            ctrl.skip_rest();
            return;
        }
        ctrl.call_next(req, depot, res).await;
    }
}

pub(crate) struct CloudflareOwner {
    control: Arc<CloudflareControl>,
    listener: OwnedTask,
    handle: salvo::server::ServerHandle,
}

impl CloudflareOwner {
    pub(crate) async fn from_env(
        config: Arc<crate::Config>,
        db: Arc<crate::Database>,
        registry: Arc<crate::RunnerRegistry>,
        runtime: Arc<crate::tool_runtime::ToolRuntime>,
        sessions: Arc<crate::oauth_http::AuthorizeSessionStore>,
        shutdown: Arc<crate::server_shutdown::ShutdownCoordinator>,
    ) -> std::io::Result<Option<Self>> {
        let Some(root) = std::env::var_os("WEBCODEX_TUNNEL_ENVIRONMENT") else {
            return Ok(None);
        };
        Self::from_root(
            PathBuf::from(root),
            config,
            db,
            registry,
            runtime,
            sessions,
            shutdown,
        )
        .await
    }

    async fn from_root(
        root: PathBuf,
        config: Arc<crate::Config>,
        db: Arc<crate::Database>,
        registry: Arc<crate::RunnerRegistry>,
        runtime: Arc<crate::tool_runtime::ToolRuntime>,
        sessions: Arc<crate::oauth_http::AuthorizeSessionStore>,
        shutdown: Arc<crate::server_shutdown::ShutdownCoordinator>,
    ) -> std::io::Result<Option<Self>> {
        #[cfg(not(windows))]
        let port = {
            let store =
                EnvironmentStore::open(PathBuf::from(&root)).map_err(std::io::Error::other)?;
            webcodex_environment::cloudflare_ingress_port(&store).map_err(std::io::Error::other)?
        };
        #[cfg(windows)]
        let port = webcodex_environment::load_cloudflare_server_ingress_port(
            &PathBuf::from(&root).join("server"),
        )
        .map_err(std::io::Error::other)?;
        let Some(port) = port else {
            return Ok(None);
        };
        if !config.is_auth_enabled() {
            return Err(std::io::Error::other(
                "Cloudflare requires private Server authentication",
            ));
        }
        let control = Arc::new(CloudflareControl {
            root: PathBuf::from(root),
            ingress_port: port,
            db: db.clone(),
            registry,
            config: config.clone(),
            instance_id: uuid::Uuid::new_v4().to_string(),
            generation: std::sync::atomic::AtomicI64::new(0),
            attempt: Mutex::new(None),
        });
        // Acquire the listener before retiring persisted admission. A failed
        // bind must leave the current owner's readiness and grants untouched.
        let acceptor = TcpListener::new(format!("127.0.0.1:{port}"))
            .try_bind()
            .await
            .map_err(std::io::Error::other)?;
        // Persisted readiness never survives takeover. Named grant epochs do.
        if let Some(entry) = db
            .get_active_public_ingress_entry()
            .map_err(std::io::Error::other)?
        {
            db.set_public_ingress_admission(&entry.fence(), false)
                .map_err(std::io::Error::other)?;
        }
        let router = Self::router(control.clone(), runtime, sessions, shutdown);
        let server = Server::new(acceptor);
        let handle = server.handle();
        let listener_control = Arc::downgrade(&control);
        let listener = OwnedTask(tokio::spawn(async move {
            if server.try_serve(router).await.is_err() {
                if let Some(control) = listener_control.upgrade() {
                    let target = control.attempt.lock().ok().and_then(|guard| {
                        guard
                            .as_ref()
                            .map(|attempt| (attempt.profile_id.clone(), attempt.generation))
                    });
                    if let Some((id, generation)) = target {
                        let _ = control.stop(
                            &id,
                            &control.instance_id,
                            generation,
                            Some("cloudflare_listener_failed"),
                        );
                    }
                }
            }
        }));
        Ok(Some(Self {
            control,
            listener,
            handle,
        }))
    }

    fn router(
        control: Arc<CloudflareControl>,
        runtime: Arc<crate::tool_runtime::ToolRuntime>,
        sessions: Arc<crate::oauth_http::AuthorizeSessionStore>,
        shutdown: Arc<crate::server_shutdown::ShutdownCoordinator>,
    ) -> Router {
        Router::new()
            .hoop(crate::server_shutdown::DrainAdmission::new(shutdown))
            .hoop(affix_state::inject(control.clone()))
            .hoop(affix_state::inject(control.db.clone()))
            .hoop(affix_state::inject(runtime))
            .hoop(affix_state::inject(sessions))
            .hoop(salvo::timeout::Timeout::new(Duration::from_secs(180)))
            .push(
                Router::with_path(crate::route_metadata::root_path(FORWARDING_PROBE_ROUTE))
                    .get(forwarding_probe),
            )
            .push(
                Router::new()
                    .hoop(PublicSnapshot)
                    .push(
                        Router::with_path(crate::route_metadata::root_path(
                            crate::route_metadata::RouteId::McpPost,
                        ))
                        .hoop(crate::AuthMiddleware)
                        .post(crate::mcp::mcp_post),
                    )
                    .push(
                        Router::with_path(crate::route_metadata::root_path(
                            crate::route_metadata::RouteId::McpGet,
                        ))
                        .hoop(crate::AuthMiddleware)
                        .get(crate::mcp::mcp_info),
                    )
                    .push(
                        Router::with_path(crate::route_metadata::root_path(
                            crate::route_metadata::RouteId::WellKnownProtectedResource,
                        ))
                        .get(crate::oauth_http::oauth_metadata),
                    )
                    .push(
                        Router::with_path(crate::route_metadata::root_path(
                            crate::route_metadata::RouteId::WellKnownAuthorizationServer,
                        ))
                        .get(crate::oauth_http::oauth_authorization_server_metadata),
                    )
                    .push(
                        Router::with_path(crate::route_metadata::root_path(
                            crate::route_metadata::RouteId::OAuthRegister,
                        ))
                        .post(crate::oauth_http::oauth_register),
                    )
                    .push(
                        Router::with_path(crate::route_metadata::root_path(
                            crate::route_metadata::RouteId::OAuthAuthorize,
                        ))
                        .hoop(ClientIngressGate::ClientId)
                        .get(crate::oauth_http::oauth_authorize),
                    )
                    .push(
                        Router::with_path(crate::route_metadata::root_path(
                            crate::route_metadata::RouteId::OAuthAuthorizeLogin,
                        ))
                        .hoop(ClientIngressGate::LoginReturnTo)
                        .post(crate::oauth_http::oauth_authorize_login),
                    )
                    .push(
                        Router::with_path(crate::route_metadata::root_path(
                            crate::route_metadata::RouteId::OAuthAuthorizeConsent,
                        ))
                        .hoop(ClientIngressGate::ClientId)
                        .post(crate::oauth_http::oauth_authorize_consent),
                    )
                    .push(
                        Router::with_path(crate::route_metadata::root_path(
                            crate::route_metadata::RouteId::OAuthToken,
                        ))
                        .post(crate::oauth_http::oauth_token),
                    )
                    .push(
                        Router::with_path(crate::route_metadata::root_path(
                            crate::route_metadata::RouteId::OAuthRevoke,
                        ))
                        .post(crate::oauth_http::oauth_revoke),
                    ),
            )
    }

    pub(crate) fn control(&self) -> Arc<CloudflareControl> {
        self.control.clone()
    }

    pub(crate) async fn run(self, mut stop: watch::Receiver<bool>) {
        #[cfg(not(windows))]
        let profiles = webcodex_environment::cloudflare_tunnel_profiles(&self.control.root);
        #[cfg(windows)]
        let profiles = webcodex_environment::load_cloudflare_server_materializations(
            &self.control.root.join("server"),
        );
        if let Ok(profiles) = profiles {
            for profile in profiles.into_iter().filter(|profile| {
                profile.autostart && profile.host_mode == TunnelHostMode::Embedded
            }) {
                let _ = self.control.start(
                    &profile.profile_id,
                    profile.revision,
                    false,
                    Some(0),
                    Some(&profile.configuration_id),
                );
            }
        }
        loop {
            if *stop.borrow() {
                break;
            }
            tokio::select! { changed = stop.changed() => { if changed.is_err() || *stop.borrow() { break; } }, _ = tokio::time::sleep(Duration::from_secs(2)) => {
                let stale = self.control.attempt.lock().ok().and_then(|guard| guard.as_ref().filter(|attempt| attempt.standalone && matches!(attempt.lifecycle, "starting" | "running") && attempt.last_heartbeat.elapsed() > LEASE_TIMEOUT).map(|attempt| (attempt.profile_id.clone(), attempt.generation)));
                if let Some((id, generation)) = stale { let _ = self.control.stop(&id, &self.control.instance_id, generation, Some("cloudflare_owner_lost")); }
                if self.listener.0.is_finished() {
                    let target = self.control.attempt.lock().ok().and_then(|guard| guard.as_ref().map(|attempt| (attempt.profile_id.clone(), attempt.generation)));
                    if let Some((id, generation)) = target { let _ = self.control.stop(&id, &self.control.instance_id, generation, Some("cloudflare_listener_failed")); }
                    break;
                }
                self.control.observe_network().await;
            } }
        }
        let target = self.control.attempt.lock().ok().and_then(|guard| {
            guard
                .as_ref()
                .map(|attempt| (attempt.profile_id.clone(), attempt.generation))
        });
        if let Some((id, generation)) = target {
            let _ = self
                .control
                .stop(&id, &self.control.instance_id, generation, None);
        }
        self.handle.stop_graceful(Some(Duration::from_secs(10)));
        let _ = tokio::time::timeout(Duration::from_secs(12), async {
            while !self.listener.0.is_finished() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
    }
}

impl Drop for CloudflareOwner {
    fn drop(&mut self) {
        self.handle.stop_forcible();
        let target = self.control.attempt.lock().ok().and_then(|guard| {
            guard
                .as_ref()
                .map(|attempt| (attempt.profile_id.clone(), attempt.generation))
        });
        if let Some((id, generation)) = target {
            let _ = self
                .control
                .stop(&id, &self.control.instance_id, generation, None);
        }
    }
}

#[cfg(all(test, unix))]
mod tests;
