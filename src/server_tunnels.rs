//! Server-owned Tunnel tasks. This is lifecycle supervision, not a second wire
//! implementation: all profiles use the same fixed-binding TunnelClient adapter.
use crate::project_entry::{
    probe_local_mcp, OpenAiTunnel, OpenAiTunnelPrerequisites, OpenAiTunnelRecovery,
};
use futures_util::{stream::FuturesUnordered, StreamExt};
use serde::Serialize;
use std::{
    future::Future,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    sync::watch,
    time::{Instant, MissedTickBehavior},
};
use webcodex_environment::{
    embedded_tunnel_profiles, write_embedded_tunnel_observation, EmbeddedTunnelProfile, TunnelState,
};
use webcodex_openai_tunnel::ControlPlaneProxy;

/// Only safe observations; no Tunnel IDs, proxy URLs, tokens, payloads or headers.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct ProfileStatus {
    profile_id: String,
    host_mode: &'static str,
    state: TunnelState,
    tunnel_ready: bool,
    local_mcp_ready: bool,
    shutdown_outcome: Option<&'static str>,
    diagnostic: Option<String>,
}
#[derive(Clone, Debug, Default)]
pub(crate) struct TunnelStatus(Arc<Mutex<Vec<ProfileStatus>>>);
impl TunnelStatus {
    pub(crate) fn snapshot(&self) -> Vec<ProfileStatus> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
    fn update(&self, index: usize, update: impl FnOnce(&mut ProfileStatus)) {
        update(
            &mut self
                .0
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())[index],
        );
    }
}

#[derive(Default)]
pub(crate) struct TunnelSupervisor {
    cloudflare: Option<crate::cloudflare_ingress::CloudflareOwner>,
    profiles: Vec<EmbeddedTunnelProfile>,
    mcp_url: String,
    status: TunnelStatus,
}
impl TunnelSupervisor {
    pub(crate) fn from_env(listener: SocketAddr) -> std::io::Result<Self> {
        let Some(root) = std::env::var_os("WEBCODEX_TUNNEL_ENVIRONMENT") else {
            return Ok(Self::default());
        };
        let profiles = embedded_tunnel_profiles(Path::new(&root)).map_err(std::io::Error::other)?;
        let ip = match listener.ip() {
            IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V6(ip) if ip.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
            ip if ip.is_loopback() => ip,
            _ if profiles.is_empty() => listener.ip(),
            _ => {
                return Err(std::io::Error::other(
                    "Embedded Tunnel requires a reachable loopback Server listener",
                ))
            }
        };
        let mcp_url = format!("http://{}/mcp", SocketAddr::new(ip, listener.port()));
        let status = TunnelStatus(Arc::new(Mutex::new(
            profiles
                .iter()
                .map(|profile| ProfileStatus {
                    profile_id: profile.profile_id.clone(),
                    host_mode: "embedded",
                    state: if profile.autostart {
                        TunnelState::Starting
                    } else {
                        TunnelState::Stopped
                    },
                    tunnel_ready: false,
                    local_mcp_ready: false,
                    shutdown_outcome: None,
                    diagnostic: None,
                })
                .collect(),
        )));
        Ok(Self {
            cloudflare: None,
            profiles,
            mcp_url,
            status,
        })
    }
    pub(crate) fn attach_cloudflare(
        &mut self,
        owner: Option<crate::cloudflare_ingress::CloudflareOwner>,
    ) {
        self.cloudflare = owner;
    }
    pub(crate) fn status(&self) -> TunnelStatus {
        self.status.clone()
    }

    /// This future is polled alongside HTTP. Dropping it drops every profile owner,
    /// aborting its owned client and retaining its marker, never detaching a poller.
    pub(crate) async fn run(self, stop: watch::Receiver<bool>) {
        let cloudflare_stop = stop.clone();
        let cloudflare = self.cloudflare;
        let openai = async move {
            let mut profiles = FuturesUnordered::new();
            for (index, profile) in self.profiles.into_iter().enumerate() {
                if profile.autostart {
                    profiles.push(run_profile(
                        index,
                        profile,
                        self.mcp_url.clone(),
                        self.status.clone(),
                        stop.clone(),
                    ));
                } else if persist_status(&profile, &self.status, index).is_err() {
                    self.status.update(index, |state| {
                        state.state = TunnelState::Failed;
                        state.diagnostic = Some("tunnel_health_unavailable".into());
                    });
                }
            }
            while profiles.next().await.is_some() {}
        };
        tokio::join!(openai, async move {
            if let Some(owner) = cloudflare {
                owner.run(cloudflare_stop).await;
            }
        });
    }
}

async fn stopped(stop: &mut watch::Receiver<bool>) {
    if *stop.borrow() {
        return;
    }
    loop {
        if stop.changed().await.is_err() || *stop.borrow() {
            return;
        }
    }
}

// Retry only a clean initial timeout before any successful remote poll. The
// owned client is fully settled before the next attempt, and the existing
// durable admission/receipt fence is acquired again by the same profile.
const STARTUP_RETRY_DELAYS: [Duration; 3] = [
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(30),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProfileAttempt {
    Finished,
    RetryableStartupTimeout,
}

#[derive(Debug)]
enum ProfileExit {
    Stopped,
    StartupTimeout,
    Failed(String),
}

fn retryable_initial_timeout(
    outcome: &ProfileExit,
    clean: bool,
    first_poll: Option<u64>,
    uncertain_work: bool,
) -> bool {
    matches!(outcome, ProfileExit::StartupTimeout)
        && clean
        && first_poll.is_none()
        && !uncertain_work
}

/// Returns true only when shutdown was requested between attempts. Never
/// cancel an active attempt here: it owns its own stop-and-drain protocol.
async fn retry_startup_attempts<F, Fut>(
    profile_id: &str,
    mut stop: watch::Receiver<bool>,
    mut attempt: F,
) -> bool
where
    F: FnMut() -> Fut,
    Fut: Future<Output = ProfileAttempt>,
{
    for retry in 0..=STARTUP_RETRY_DELAYS.len() {
        if *stop.borrow() || stop.has_changed().is_err() {
            return true;
        }
        if attempt().await != ProfileAttempt::RetryableStartupTimeout {
            return false;
        }
        let Some(delay) = STARTUP_RETRY_DELAYS.get(retry).copied() else {
            return false;
        };
        tracing::warn!(
            profile = %profile_id,
            retry = retry + 1,
            delay_secs = delay.as_secs(),
            "Retrying clean initial Tunnel timeout before any successful remote poll"
        );
        tokio::select! {
            biased;
            _ = stopped(&mut stop) => return true,
            _ = tokio::time::sleep(delay) => {}
        }
    }
    false
}

async fn run_profile(
    index: usize,
    profile: EmbeddedTunnelProfile,
    mcp_url: String,
    status: TunnelStatus,
    stop: watch::Receiver<bool>,
) {
    let attempt_stop = stop.clone();
    let cancelled = retry_startup_attempts(&profile.profile_id, stop, || {
        run_profile_attempt(index, &profile, &mcp_url, &status, attempt_stop.clone())
    })
    .await;
    if cancelled {
        status.update(index, |state| {
            state.state = TunnelState::Stopped;
            state.tunnel_ready = false;
            state.local_mcp_ready = false;
            state.shutdown_outcome = Some("clean");
            state.diagnostic = None;
        });
        let _ = persist_status(&profile, &status, index);
    }
}

async fn run_profile_attempt(
    index: usize,
    profile: &EmbeddedTunnelProfile,
    mcp_url: &str,
    status: &TunnelStatus,
    mut stop: watch::Receiver<bool>,
) -> ProfileAttempt {
    status.update(index, |state| {
        state.state = TunnelState::Starting;
        state.tunnel_ready = false;
        state.local_mcp_ready = false;
        state.shutdown_outcome = None;
        state.diagnostic = None;
    });
    if persist_status(profile, status, index).is_err() {
        status.update(index, |state| {
            state.state = TunnelState::Failed;
            state.diagnostic = Some("tunnel_health_unavailable".into());
        });
        return ProfileAttempt::Finished;
    }
    let failed = |code: &str| {
        status.update(index, |state| {
            state.state = TunnelState::Failed;
            state.tunnel_ready = false;
            state.diagnostic = Some(code.to_string());
        });
        let _ = persist_status(profile, status, index);
    };
    let proxy = match profile.proxy.as_ref() {
        Some(proxy) => ControlPlaneProxy::Explicit(proxy.expose().to_string()),
        None => ControlPlaneProxy::Direct,
    };
    let binding = match OpenAiTunnelPrerequisites::bound(
        profile.credentials.tunnel_id.expose().to_string(),
        profile.credentials.api_key.expose().to_string(),
        proxy,
    ) {
        Ok(binding) => binding,
        Err(_) => {
            failed("tunnel_profile_configuration");
            return ProfileAttempt::Finished;
        }
    };
    let probe = match reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(2))
        .build()
    {
        Ok(probe) => probe,
        Err(_) => {
            failed("tunnel_probe_configuration");
            return ProfileAttempt::Finished;
        }
    };
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        tokio::select! {
            biased;
            _ = stopped(&mut stop) => {
                status.update(index, |state| { state.state = TunnelState::Stopped; state.shutdown_outcome = Some("clean"); });
                let _ = persist_status(profile, status, index);
                return ProfileAttempt::Finished;
            }
            ready = probe_local_mcp(&probe, mcp_url, profile.local_token.expose()) => if ready { break; },
            _ = tokio::time::sleep_until(deadline) => { failed("local_mcp_unavailable"); return ProfileAttempt::Finished; }
        }
        tokio::select! {
            _ = stopped(&mut stop) => continue,
            _ = tokio::time::sleep(Duration::from_millis(100)) => {},
        }
        if Instant::now() >= deadline {
            failed("local_mcp_unavailable");
            return ProfileAttempt::Finished;
        }
    }
    let mut tunnel = match OpenAiTunnel::launch(
        &binding,
        mcp_url,
        profile.local_token.expose(),
        OpenAiTunnelRecovery::Durable,
    ) {
        Ok(tunnel) => tunnel,
        Err(error) => {
            failed(&error.code);
            return ProfileAttempt::Finished;
        }
    };
    let health = tunnel.health();
    let mut tick = tokio::time::interval(Duration::from_secs(2));
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut reached_ready = false;
    let outcome = loop {
        tokio::select! {
            biased;
            _ = stopped(&mut stop) => break ProfileExit::Stopped,
            result = tunnel.wait_for_exit() => break ProfileExit::Failed(result.err().map(|error| error.code.to_owned()).unwrap_or_else(|| "tunnel_unexpected_exit".into())),
            _ = tokio::time::sleep_until(deadline), if !reached_ready => break ProfileExit::StartupTimeout,
            _ = tick.tick() => {
                let local = tokio::select! {
                    biased;
                    _ = stopped(&mut stop) => break ProfileExit::Stopped,
                    ready = probe_local_mcp(&probe, mcp_url, profile.local_token.expose()) => ready,
                };
                let ready = health.is_ready();
                reached_ready |= ready && local;
                status.update(index, |state| {
                    state.state = if reached_ready { TunnelState::Running } else { TunnelState::Starting };
                    state.tunnel_ready = ready; state.local_mcp_ready = local;
                });
                persist_heartbeat(profile, status, index);
            }
        }
    };
    status.update(index, |state| {
        state.state = TunnelState::Draining;
        state.tunnel_ready = false;
    });
    let _ = persist_status(profile, status, index);
    let clean = tunnel.stop_with_outcome().await.is_ok();
    // Sample after the owned task settles: a successful poll can race the
    // deadline. A clean stop alone is not sufficient to retry that case.
    let retryable = retryable_initial_timeout(
        &outcome,
        clean,
        health.initial_poll_ms(),
        health.has_uncertain_work(),
    );
    let stopped_cleanly = clean && matches!(outcome, ProfileExit::Stopped);
    let diagnostic = match outcome {
        ProfileExit::Stopped => None,
        ProfileExit::StartupTimeout => Some("tunnel_startup_timeout".into()),
        ProfileExit::Failed(code) => Some(code),
    };
    status.update(index, |state| {
        state.state = if stopped_cleanly {
            TunnelState::Stopped
        } else {
            TunnelState::Failed
        };
        state.tunnel_ready = false;
        state.local_mcp_ready = false;
        state.shutdown_outcome = Some(if clean { "clean" } else { "uncertain" });
        state.diagnostic =
            diagnostic.or_else(|| (!clean).then(|| "tunnel_restart_uncertain".into()));
    });
    let _ = persist_status(profile, status, index);
    tracing::info!(profile = %profile.profile_id, clean_shutdown = clean, "Server-owned Tunnel stopped");
    if retryable {
        ProfileAttempt::RetryableStartupTimeout
    } else {
        ProfileAttempt::Finished
    }
}

fn persist_status(
    profile: &EmbeddedTunnelProfile,
    status: &TunnelStatus,
    index: usize,
) -> webcodex_environment::SetupResultValue<()> {
    let state = &status.snapshot()[index];
    write_status(profile, state)
}

/// A saved heartbeat is an observation, not the owned task's execution state.
/// Retry publication at the next normal tick without restarting or replaying work.
/// Readers still reject stale observations using the existing freshness bound.
fn persist_heartbeat(profile: &EmbeddedTunnelProfile, status: &TunnelStatus, index: usize) {
    let mut state = status.snapshot()[index].clone();
    let was_unavailable = state.diagnostic.as_deref() == Some("tunnel_health_unavailable");
    state.diagnostic = None;
    let unavailable = write_status(profile, &state).is_err();
    status.update(index, |state| {
        state.diagnostic = unavailable.then(|| "tunnel_health_unavailable".into());
    });
    // Log transitions, not every failed tick. Never include filesystem errors or
    // private profile bindings in diagnostics.
    if unavailable && !was_unavailable {
        tracing::warn!(profile = %profile.profile_id, "Tunnel heartbeat unavailable; retrying at the next health tick");
    } else if !unavailable && was_unavailable {
        tracing::info!(profile = %profile.profile_id, "Tunnel heartbeat publication recovered");
    }
}

fn write_status(
    profile: &EmbeddedTunnelProfile,
    state: &ProfileStatus,
) -> webcodex_environment::SetupResultValue<()> {
    write_embedded_tunnel_observation(
        &profile.readiness_path,
        profile.runtime_revision,
        state.state,
        state.tunnel_ready,
        state.local_mcp_ready,
        state.diagnostic.as_deref(),
    )
}

#[cfg(test)]
mod tests;
