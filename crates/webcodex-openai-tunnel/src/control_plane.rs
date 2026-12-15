use crate::{
    wire::{Command, Envelope},
    Error, PollFailureKind, TunnelClient,
};
use reqwest::{header::HeaderMap, Response};
use std::time::{Duration, SystemTime};
use tokio::time::Instant;

pub(crate) async fn bounded_body(mut response: Response, max: usize) -> Result<Vec<u8>, Error> {
    if response.content_length().is_some_and(|n| n > max as u64) {
        return Err(Error::Capacity);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Error::Transport)? {
        if chunk.len() > max.saturating_sub(body.len()) {
            return Err(Error::Capacity);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}
pub(crate) fn retry_after(headers: &HeaderMap) -> Duration {
    let parsed = headers
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.parse::<u64>().ok().map(Duration::from_secs).or_else(|| {
                httpdate::parse_http_date(v)
                    .ok()?
                    .duration_since(SystemTime::now())
                    .ok()
            })
        });
    parsed.unwrap_or_default().min(Duration::from_secs(60))
}
pub(crate) fn backoff(attempt: u32) -> Duration {
    let base = 200u64.saturating_mul(1 << attempt.min(6)).min(10_000);
    let jitter = (uuid::Uuid::new_v4().as_u128() % 101) as u64;
    Duration::from_millis(base + jitter)
}
pub(crate) struct PollFailure {
    pub error: Error,
    pub delay: Duration,
    pub cause: PollFailureKind,
}
impl PollFailure {
    fn send(error: reqwest::Error) -> Self {
        let cause = if error.is_timeout() {
            PollFailureKind::Timeout
        } else if error.is_connect() {
            // Only classify a refusal if the underlying socket reports it.
            // A failed connect alone doesn't identify DNS, TLS or a proxy.
            let mut source = std::error::Error::source(&error);
            let mut kind = PollFailureKind::Connect;
            while let Some(err) = source {
                if err
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|io| io.kind() == std::io::ErrorKind::ConnectionRefused)
                {
                    kind = PollFailureKind::ConnectionRefused;
                    break;
                }
                source = err.source();
            }
            kind
        } else {
            PollFailureKind::Transport
        };
        Self {
            error: Error::Transport,
            delay: Duration::ZERO,
            cause,
        }
    }

    fn body(error: Error) -> Self {
        Self {
            error,
            delay: Duration::ZERO,
            cause: match error {
                Error::Capacity => PollFailureKind::Capacity,
                Error::Protocol => PollFailureKind::InvalidEnvelope,
                _ => PollFailureKind::BodyRead,
            },
        }
    }
}
impl TunnelClient {
    pub(crate) fn endpoint(&self, operation: &str) -> String {
        format!(
            "{}v1/tunnels/{}/{operation}",
            self.cp.origin, self.cp.tunnel
        )
    }
    pub(crate) async fn poll(
        &self,
        limit: usize,
        startup: bool,
    ) -> Result<(Instant, Vec<Command>), PollFailure> {
        // OpenAI's empty long poll can hold the first ready signal for 15s.
        // A bounded 1s initial poll still requires a real successful response.
        let timeout_ms = if startup { "1000" } else { "15000" };
        let response = self
            .control
            .get(self.endpoint("poll"))
            .query(&[
                ("limit", limit.min(25).to_string()),
                ("timeout_ms", timeout_ms.into()),
            ])
            .timeout(self.limits.poll_timeout)
            .send()
            .await
            .map_err(PollFailure::send)?;
        // Capture headers receipt before decoding, including all time spent reading the body.
        let received = Instant::now();
        let status = response.status().as_u16();
        match status {
            204 => Ok((received, vec![])),
            200 => {
                let body = bounded_body(response, self.limits.body_bytes)
                    .await
                    .map_err(PollFailure::body)?;
                let envelope: Envelope = serde_json::from_slice(&body)
                    .map_err(|_| PollFailure::body(Error::Protocol))?;
                if envelope.commands.len() > self.limits.ingress_commands {
                    return Err(PollFailure::body(Error::Capacity));
                }
                Ok((received, envelope.commands))
            }
            _ => {
                let (error, delay) = match status {
                    401 | 403 => (Error::Authentication, Duration::ZERO),
                    300..=399 => (Error::Redirect, Duration::ZERO),
                    408 | 429 | 500..=599 => (Error::Transport, retry_after(response.headers())),
                    _ => (Error::Protocol, Duration::ZERO),
                };
                Err(PollFailure {
                    error,
                    delay,
                    cause: PollFailureKind::Http { status },
                })
            }
        }
    }
}
