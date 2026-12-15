mod support;
use support::*;
use webcodex_openai_tunnel::policy::{DeadlinePolicy, Limits};
use webcodex_openai_tunnel::{Error, PollFailureKind, StartupPollFailure};

#[tokio::test]
async fn held_request_that_exceeds_the_client_timeout_is_retryable() {
    let mut cp = Server::new().await;
    let mcp = Server::new().await;
    let limits = Limits {
        poll_timeout: std::time::Duration::from_millis(500),
        ..Limits::default()
    };
    let client = client(&cp, &mcp, limits, DeadlinePolicy::default());
    let health = client.health();
    let (stop, task) = start(client);
    let _held = cp.next().await;
    let failure = wait_for_failure(&health).await;
    assert_eq!(finish(stop, task).await, Ok(()));
    assert_eq!(failure.cause, PollFailureKind::Timeout);
    assert!(failure.retry_delay_ms.is_some());
}

#[tokio::test]
async fn cancelling_a_held_first_poll_does_not_invent_a_failure() {
    let mut cp = Server::new().await;
    let mcp = Server::new().await;
    let client = client(&cp, &mcp, Limits::default(), DeadlinePolicy::default());
    let health = client.health();
    let (stop, task) = start(client);
    let _held = cp.next().await;
    assert_eq!(finish(stop, task).await, Ok(()));
    assert_eq!(health.startup_poll_failure(), None);
    assert_eq!(health.initial_poll_ms(), None);
}

#[tokio::test]
async fn shutdown_during_backoff_preserves_only_the_latest_bounded_failure() {
    let mut cp = Server::new().await;
    let mcp = Server::new().await;
    let client = client(&cp, &mcp, Limits::default(), DeadlinePolicy::default());
    let health = client.health();
    let (stop, task) = start(client);
    cp.next().await.raw(
        429,
        "Retry-After: 300\r\nX-Private: hidden\r\n",
        "private payload",
    );
    let failure = wait_for_failure(&health).await;
    assert_eq!(finish(stop, task).await, Ok(()));
    assert_eq!(health.startup_poll_failure(), Some(failure));
    assert_eq!(
        serde_json::to_value(failure).unwrap(),
        serde_json::json!({
            "attempt": 1, "cause": {"kind":"http", "status":429}, "retry_delay_ms":60000
        })
    );
    assert_eq!(health.initial_poll_details(), None);
    assert!(!health.has_uncertain_work());
}

#[tokio::test]
async fn malformed_success_response_is_not_an_http_rejection() {
    let mut cp = Server::new().await;
    let mcp = Server::new().await;
    let client = client(&cp, &mcp, Limits::default(), DeadlinePolicy::default());
    let health = client.health();
    let (stop, task) = start(client);
    cp.next().await.respond(200, "private invalid payload");
    let failure = wait_for_failure(&health).await;
    assert_eq!(finish(stop, task).await, Err(Error::Protocol));
    assert_eq!(failure.cause, PollFailureKind::InvalidEnvelope);
    assert_eq!(failure.retry_delay_ms, None);
    assert_eq!(health.initial_poll_ms(), None);
}

#[tokio::test]
async fn rejected_credentials_are_terminal_even_after_a_transient_failure() {
    let mut cp = Server::new().await;
    let mcp = Server::new().await;
    let client = client(&cp, &mcp, Limits::default(), DeadlinePolicy::default());
    let health = client.health();
    let (_stop, task) = start(client);
    cp.next().await.respond(503, "");
    cp.next().await.respond(401, "sensitive");
    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(5), task)
            .await
            .unwrap()
            .unwrap(),
        Err(Error::Authentication)
    );
    assert_eq!(
        health.startup_poll_failure(),
        Some(StartupPollFailure {
            attempt: 2,
            cause: PollFailureKind::Http { status: 401 },
            retry_delay_ms: None,
        })
    );
}

#[tokio::test]
async fn initial_poll_uses_short_wait_then_returns_to_normal_long_poll() {
    let mut cp = Server::new().await;
    let mcp = Server::new().await;
    let client = client(&cp, &mcp, Limits::default(), DeadlinePolicy::default());
    let health = client.health();
    let (stop, task) = start(client);

    let first = cp.next().await;
    assert_eq!(first.method, "GET");
    assert!(
        first.path.ends_with("/poll?limit=8&timeout_ms=1000"),
        "{}",
        first.path
    );
    assert!(
        !health.is_ready(),
        "a request in flight is not proof of a successful poll"
    );
    // Simulate a service-held successful empty poll without any real network.
    tokio::time::sleep(std::time::Duration::from_millis(65)).await;
    first.respond(204, "");

    let second = cp.next().await;
    assert!(
        health.is_ready(),
        "a successful empty poll establishes readiness"
    );
    let (attempts, request_ms) = health.initial_poll_details().unwrap();
    assert_eq!(attempts, 1);
    assert!(
        request_ms >= 50,
        "HTTP wait was not measured: {request_ms}ms"
    );
    assert!(request_ms <= health.initial_poll_ms().unwrap());
    assert!(
        second.path.ends_with("/poll?limit=8&timeout_ms=15000"),
        "{}",
        second.path
    );
    second.respond(204, "");
    assert_eq!(finish(stop, task).await, Ok(()));
}

#[tokio::test]
async fn transient_initial_failure_keeps_short_poll_until_success() {
    let mut cp = Server::new().await;
    let mcp = Server::new().await;
    let client = client(&cp, &mcp, Limits::default(), DeadlinePolicy::default());
    let health = client.health();
    let (stop, task) = start(client);

    let first = cp.next().await;
    assert!(first.path.contains("timeout_ms=1000"));
    first.respond(503, "");
    let retry = cp.next().await;
    let failure = health.startup_poll_failure().unwrap();
    assert_eq!(failure.cause, PollFailureKind::Http { status: 503 });
    assert!(matches!(failure.retry_delay_ms, Some(200..=300)));
    assert!(retry.path.contains("timeout_ms=1000"));
    assert!(!health.is_ready());
    retry.respond(204, "");
    let steady = cp.next().await;
    assert_eq!(health.startup_poll_failure(), None);
    let (attempts, request_ms) = health.initial_poll_details().unwrap();
    assert_eq!(attempts, 2);
    assert!(request_ms <= health.initial_poll_ms().unwrap());
    assert!(steady.path.contains("timeout_ms=15000"));
    steady.respond(503, "");
    let _next = cp.next().await;
    assert!(!health.is_ready());
    assert_eq!(health.startup_poll_failure(), None);
    assert_eq!(health.initial_poll_details(), Some((attempts, request_ms)));
    assert_eq!(finish(stop, task).await, Ok(()));
}
