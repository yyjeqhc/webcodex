#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]
mod command;
mod control_plane;
pub mod deadline;
mod error;
mod health;
mod mcp_http;
pub mod policy;
mod poller;
mod proxy;
mod response;
pub mod run_fence;
pub mod wire;

pub use error::Error;
pub use health::{Health, HealthSnapshot, PollFailureKind, StartupPollFailure};
use policy::{DeadlinePolicy, Limits};
pub use proxy::ControlPlaneProxy;
use reqwest::{
    header::{HeaderValue, AUTHORIZATION},
    Client, Url,
};
use std::{fmt, future::Future, time::Duration};

pub const OPENAI_CONTROL_PLANE: &str = "https://api.openai.com";
/// Adapter-owned classification on the protected local hop, never an authorization header.
pub const LOCAL_FORWARD_HEADER: &str = "x-webcodex-openai-tunnel";

/// Secret header material is never included in Debug or error output.
pub struct Credential(HeaderValue);
impl Credential {
    pub fn bearer(token: &str) -> Result<Self, Error> {
        if token.trim().is_empty() {
            return Err(Error::Configuration);
        }
        Self::authorization(&format!("Bearer {token}"))
    }
    pub fn authorization(value: &str) -> Result<Self, Error> {
        if value.is_empty() || value.len() > 8192 {
            return Err(Error::Configuration);
        }
        let mut h = HeaderValue::from_str(value).map_err(|_| Error::Configuration)?;
        h.set_sensitive(true);
        Ok(Self(h))
    }
}
impl fmt::Debug for Credential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Credential([REDACTED])")
    }
}

pub struct ControlPlaneIdentity {
    origin: Url,
    tunnel: String,
    credential: Credential,
}
impl ControlPlaneIdentity {
    pub fn new(origin: &str, tunnel: &str, credential: Credential) -> Result<Self, Error> {
        let origin = checked_url(origin)?;
        if origin.path() != "/"
            || origin.query().is_some()
            || tunnel.is_empty()
            || tunnel.len() > 256
            || !tunnel
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(Error::Configuration);
        }
        Ok(Self {
            origin,
            tunnel: tunnel.into(),
            credential,
        })
    }
}
pub struct FixedMcpTarget {
    url: Url,
    credential: Option<Credential>,
}
impl FixedMcpTarget {
    pub fn new(url: &str, credential: Credential) -> Result<Self, Error> {
        Ok(Self {
            url: checked_url(url)?,
            credential: Some(credential),
        })
    }
    /// Explicitly bind a target requiring no local Authorization header. This
    /// never forwards the control-plane credential or admits command overrides.
    pub fn unauthenticated(url: &str) -> Result<Self, Error> {
        Ok(Self {
            url: checked_url(url)?,
            credential: None,
        })
    }
}
fn checked_url(value: &str) -> Result<Url, Error> {
    let url = Url::parse(value).map_err(|_| Error::Configuration)?;
    let loopback = url
        .host_str()
        .is_some_and(|h| matches!(h, "127.0.0.1" | "[::1]"));
    if !(url.scheme() == "https" || (url.scheme() == "http" && loopback))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.host_str().is_none()
    {
        return Err(Error::Configuration);
    }
    Ok(url)
}

/// One immutable binding and one run. Reconstructing a client requires the host to
/// resolve restart ambiguity, or opt into `with_restart_recovery` before running.
pub struct TunnelClient {
    cp: ControlPlaneIdentity,
    target: FixedMcpTarget,
    control: Client,
    mcp: Client,
    policy: DeadlinePolicy,
    limits: Limits,
    health: Health,
    receipts: Option<run_fence::Receipts>,
    enqueue_after: Option<u64>,
}

mod credential_cutoff;
pub use credential_cutoff::OperatorEnqueueCutoff;
impl TunnelClient {
    pub fn new(
        cp: ControlPlaneIdentity,
        target: FixedMcpTarget,
        policy: DeadlinePolicy,
        limits: Limits,
    ) -> Result<Self, Error> {
        Self::new_with_proxy(cp, target, policy, limits, ControlPlaneProxy::System)
    }

    fn local_forward_headers(
        cp: &ControlPlaneIdentity,
        target: &FixedMcpTarget,
    ) -> reqwest::header::HeaderMap {
        let mut headers = reqwest::header::HeaderMap::new();
        if cp.origin.origin().ascii_serialization() == OPENAI_CONTROL_PLANE
            && target.credential.is_some()
            && target.url.scheme() == "http"
            && matches!(target.url.host_str(), Some("127.0.0.1" | "[::1]"))
            && target.url.path() == "/mcp"
            && target.url.query().is_none()
        {
            headers.insert(LOCAL_FORWARD_HEADER, HeaderValue::from_static("1"));
        }
        headers
    }

    /// Construct an immutable profile without changing process-global proxy configuration.
    pub fn new_with_proxy(
        cp: ControlPlaneIdentity,
        target: FixedMcpTarget,
        policy: DeadlinePolicy,
        limits: Limits,
        proxy: ControlPlaneProxy,
    ) -> Result<Self, Error> {
        limits.validate()?;
        if matches!(policy, DeadlinePolicy::RequireFinite { max_duration } if max_duration.is_zero() || max_duration > Duration::from_secs(86400))
        {
            return Err(Error::Configuration);
        }
        let builder = || {
            Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .retry(reqwest::retry::never())
                .connect_timeout(Duration::from_secs(10))
        };
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(AUTHORIZATION, cp.credential.0.clone());
        headers.insert(
            "X-Tunnel-Client-Name",
            HeaderValue::from_static("rust-secure-mcp-tunnel"),
        );
        headers.insert(
            "X-Tunnel-Client-Version",
            HeaderValue::from_static(env!("CARGO_PKG_VERSION")),
        );
        headers.insert(
            "X-Tunnel-Client-Wire-Protocol-Version",
            HeaderValue::from_static("2026-08-25"),
        );
        headers.insert(
            "X-Tunnel-MCP-Server-Info",
            HeaderValue::from_static("{\"version\":1,\"channels\":[{\"name\":\"main\"}]}"),
        );
        headers.insert(
            "X-Tunnel-Client-Instance-Id",
            HeaderValue::from_str(&uuid::Uuid::new_v4().to_string())
                .map_err(|_| Error::Configuration)?,
        );
        let control = proxy
            .apply(builder())?
            .default_headers(headers)
            .build()
            .map_err(|_| Error::Configuration)?;
        // Local credentials never traverse an ambient proxy. Remote targets are explicit too.
        let mcp = builder()
            .default_headers(Self::local_forward_headers(&cp, &target))
            .no_proxy()
            .build()
            .map_err(|_| Error::Configuration)?;
        Ok(Self {
            cp,
            target,
            control,
            mcp,
            policy,
            limits,
            health: Health::default(),
            receipts: None,
            enqueue_after: None,
        })
    }
    pub fn health(&self) -> Health {
        self.health.clone()
    }
    /// Bind durable no-replay admission to this exact control plane, Tunnel and
    /// local target/credential. Keep the returned ownership guard until run ends.
    /// Stale protected runs are archived only when the host proves the old PID
    /// absent. Legacy, missing, corrupt or differently bound history fails closed.
    pub fn with_restart_recovery(
        mut self,
        root: &std::path::Path,
        owner_started: Option<u64>,
        owner_absent: impl FnOnce(&run_fence::RunIdentity) -> bool,
    ) -> Result<(Self, run_fence::RunFence), &'static str> {
        let binding = self.receipt_binding(self.target.credential.as_ref());
        let (guard, receipts, enqueue_after) = run_fence::RunFence::acquire_restartable(
            root,
            self.cp.origin.as_str(),
            &self.cp.tunnel,
            binding,
            owner_started,
            owner_absent,
        )?;
        self.receipts = Some(receipts);
        self.enqueue_after = enqueue_after;
        Ok((self, guard))
    }

    fn receipt_binding(&self, credential: Option<&Credential>) -> [u8; 32] {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        for value in [
            self.cp.origin.as_str().as_bytes(),
            self.cp.tunnel.as_bytes(),
            self.target.url.as_str().as_bytes(),
            credential.map_or(&[][..], |c| c.0.as_bytes()),
        ] {
            hash.update((value.len() as u64).to_le_bytes());
            hash.update(value);
        }
        hash.finalize().into()
    }

    /// Explicitly authorize a credential-only transition in existing protected
    /// history. This does not start a client, change configuration or make any
    /// network request. The exact old owner must have stopped cleanly.
    ///
    /// The operator must confirm, using a trusted UTC source, that `cutoff` is
    /// later than the start of this operation. The fixed control plane must
    /// truthfully retain each request's original RFC3339 enqueue timestamp.
    /// These are explicit trust inputs, not a claim of a server queue barrier.
    /// New credentials permanently reject commands at/before the cutoff and
    /// commands without valid timestamps; response deadlines are unchanged.
    ///
    /// After authorization, install the supplied credential through the host's
    /// normal protected configuration path. An interrupted configuration update
    /// leaves the old binding unable to start. Repeat only the exact operation
    /// with the original revision to recover; never reset protected history.
    pub fn authorize_local_credential_transition(
        &self,
        root: &std::path::Path,
        credential: Credential,
        cutoff: OperatorEnqueueCutoff,
        expected_revision: u64,
    ) -> Result<run_fence::CredentialTransition, &'static str> {
        if self.receipts.is_some() || self.target.credential.is_none() {
            return Err("tunnel_transition_requires_stopped_authenticated_binding");
        }
        run_fence::RunFence::authorize_credential_transition(
            root,
            self.cp.origin.as_str(),
            &self.cp.tunnel,
            self.receipt_binding(self.target.credential.as_ref()),
            self.receipt_binding(Some(&credential)),
            cutoff.0,
            expected_revision,
        )
    }
    /// Stop ingress, then allow admitted work ten seconds to settle, including response
    /// delivery. Dropping this future is abrupt owner loss, not a clean shutdown.
    pub async fn run(self, stop: impl Future<Output = ()>) -> Result<(), Error> {
        self.run_with_drain(stop, Duration::from_secs(10)).await
    }

    /// The drain bound is independent of wire command deadlines. Original command
    /// deadlines still apply; a deadline, lost delivery, or drain timeout never permits
    /// local replay. The host must retain its restart fence on an uncertain result.
    pub async fn run_with_drain(
        self,
        stop: impl Future<Output = ()>,
        drain_timeout: Duration,
    ) -> Result<(), Error> {
        if drain_timeout.is_zero() || drain_timeout > Duration::from_secs(120) {
            return Err(Error::Configuration);
        }
        self.poller(stop, drain_timeout).await
    }
}

#[cfg(test)]
mod local_forward_tests {
    use super::*;

    #[test]
    fn marker_requires_the_openai_control_plane_and_credentialed_loopback_mcp_target() {
        for (origin, target, authenticated, marked) in [
            (
                OPENAI_CONTROL_PLANE,
                "http://127.0.0.1:8787/mcp",
                true,
                true,
            ),
            (OPENAI_CONTROL_PLANE, "http://[::1]:8787/mcp", true, true),
            (
                "https://api.openai.com:9000",
                "http://127.0.0.1:8787/mcp",
                true,
                false,
            ),
            (
                "https://other.example",
                "http://127.0.0.1:8787/mcp",
                true,
                false,
            ),
            (
                OPENAI_CONTROL_PLANE,
                "https://other.example/mcp",
                true,
                false,
            ),
            (
                OPENAI_CONTROL_PLANE,
                "http://127.0.0.1:8787/mcp",
                false,
                false,
            ),
        ] {
            let credential = || Credential::bearer("fixture").unwrap();
            let cp = ControlPlaneIdentity::new(origin, "fixture", credential()).unwrap();
            let target = if authenticated {
                FixedMcpTarget::new(target, credential())
            } else {
                FixedMcpTarget::unauthenticated(target)
            }
            .unwrap();
            let headers = TunnelClient::local_forward_headers(&cp, &target);
            assert_eq!(
                headers.get(LOCAL_FORWARD_HEADER).map(HeaderValue::as_bytes),
                marked.then_some(b"1".as_slice())
            );
        }
    }
}
