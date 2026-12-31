use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[test]
fn cloudflare_native_control_origin_rejects_remote_and_credential_routes() {
    for good in [
        "http://127.0.0.1:8787",
        "http://localhost:8787",
        "http://[::1]:8787",
    ] {
        assert!(validate_control_origin(good).is_ok());
    }
    for bad in [
        "https://public.example",
        "http://192.168.1.1",
        "http://user:secret@127.0.0.1:8787",
        "http://127.0.0.1/admin",
        "http://127.0.0.1?token=value",
        "http://127.0.0.1#fragment",
    ] {
        assert!(validate_control_origin(bad).is_err());
    }
}

#[test]
fn cloudflare_native_actions_require_selected_instance_and_secret_free_status() {
    assert!(serde_json::from_value::<CloudflareConnectionRequest>(
        serde_json::json!({"action":"start","profile_id":"profile","expected_revision":3})
    )
    .is_err());
    assert!(serde_json::from_value::<CloudflareConnectionRequest>(serde_json::json!({"action":"configure_oauth","profile_id":"profile","redirect_uri":"https://client.example/callback","scopes":["runtime:read"]})).is_err());
    let oauth = serde_json::json!({"action":"configure_oauth","profile_id":"profile","server_instance_id":"selected-instance","redirect_uri":"https://client.example/callback","scopes":["runtime:read"]});
    assert!(serde_json::from_value::<CloudflareConnectionRequest>(oauth.clone()).is_err());
    let mut oauth = oauth;
    oauth["process_generation"] = serde_json::json!(7);
    let observed: CloudflareConnectionRequest = serde_json::from_value(oauth).unwrap();
    assert_eq!(
        serde_json::to_value(observed).unwrap()["process_generation"],
        7
    );
    let request:CloudflareConnectionRequest=serde_json::from_value(serde_json::json!({"action":"start","profile_id":"profile","server_instance_id":"selected-instance","expected_revision":3,"expected_generation":0,"expected_configuration_id":"configuration"})).unwrap();
    assert_eq!(
        serde_json::to_value(request).unwrap()["server_instance_id"],
        "selected-instance"
    );
    let status:CloudflareConnectionStatus=serde_json::from_value(serde_json::json!({"profile_id":"profile","configuration_id":"configuration","server_instance_id":"instance","process_generation":2,"lifecycle":"running","public_origin":"https://public.example","oauth_configured":true,"observed_authorization":false,"configured_revision":3,"applied_revision":3,"local_target":"http://127.0.0.1:1234","reason_code":null,"default_oauth_scopes":["admin"],"client_secret":"must-not-project"})).unwrap();
    assert_eq!(
        status.default_oauth_scopes,
        webcodex_core::authority::profiles::ORDINARY_TOOLS
    );
    let projected = serde_json::to_string(&status).unwrap();
    assert!(!projected.contains("client_secret"));
    assert!(!projected.contains("must-not-project"));
    assert!(!status.observed_authorization);
    assert!(!status.registration_available && !status.observed_tool_call);
    let mut active = status;
    active.registration_available = true;
    active.check_materialized_revision(3);
    assert!(active.registration_available && active.reason_code.is_none());
    active.check_materialized_revision(4);
    assert_eq!(active.registration_available, !cfg!(windows));
    assert_eq!(
        active.reason_code.as_deref(),
        cfg!(windows).then_some("cloudflare_restart_server_required")
    );
    assert_eq!(active.process_generation, 2);
}

#[test]
fn cloudflare_native_status_requires_server_configuration_identity() {
    let mut wire = serde_json::json!({
        "profile_id": "profile", "server_instance_id": "instance",
        "process_generation": 0, "lifecycle": "stopped", "oauth_configured": false,
        "observed_authorization": false, "configured_revision": 1,
        "local_target": "http://127.0.0.1:1234"
    });
    let parse = |wire: &serde_json::Value| {
        CloudflareConnectionStatus::parse_status(
            &serde_json::to_vec(wire).unwrap(),
            "cloudflare_status",
            "profile",
        )
    };
    let error = parse(&wire).unwrap_err();
    assert_eq!(error.code, "runtime_protocol_incompatible");
    let diagnostic = error.diagnostic_ref().unwrap();
    assert_eq!(diagnostic.stage.as_deref(), Some("cloudflare_status"));
    assert_eq!(diagnostic.resource_id.as_deref(), Some("profile"));
    assert!(!diagnostic.retry_allowed);
    wire["configuration_id"] = serde_json::json!("");
    assert_eq!(
        parse(&wire).unwrap_err().code,
        "runtime_protocol_incompatible"
    );
    wire["configuration_id"] = serde_json::json!("configuration");
    assert_eq!(parse(&wire).unwrap().configuration_id, "configuration");
    wire["profile_id"] = serde_json::json!("another-profile");
    assert_eq!(
        parse(&wire).unwrap_err().code,
        "cloudflare_control_unavailable"
    );
    assert_eq!(
        parse(&serde_json::json!({})).unwrap_err().code,
        "cloudflare_control_unavailable"
    );
}

#[tokio::test]
async fn cloudflare_native_http_rejects_redirect_and_does_not_expose_response_body() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let fixture = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = vec![0; 8192];
        let read = socket.read(&mut request).await.unwrap();
        let request = String::from_utf8_lossy(&request[..read]);
        assert!(request
            .to_ascii_lowercase()
            .contains("authorization: bearer test-private-bootstrap"));
        socket.write_all(b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/leak\r\nContent-Length: 21\r\nConnection: close\r\n\r\nprivate-response-body").await.unwrap();
    });
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(2))
        .build()
        .unwrap();
    let result = control_response(
        &client,
        &format!("http://{address}/api/connections/cloudflare"),
        &Secret::new("test-private-bootstrap".into()),
        &CloudflareConnectionRequest::Status {
            profile_id: "profile".into(),
        },
    )
    .await;
    let error = serde_json::to_string(&result.unwrap_err()).unwrap();
    assert!(!error.contains("private-response-body"));
    assert!(!error.contains("test-private-bootstrap"));
    fixture.await.unwrap();
}

#[tokio::test]
async fn cloudflare_native_http_bounds_unknown_length_response() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let fixture = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = [0; 8192];
        socket.read(&mut request).await.unwrap();
        socket
            .write_all(b"HTTP/1.0 200 OK\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        socket.write_all(&vec![b'x'; 40 * 1024]).await.unwrap();
    });
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(2))
        .build()
        .unwrap();
    assert!(control_response(
        &client,
        &format!("http://{address}/api/connections/cloudflare"),
        &Secret::new("test-private-bootstrap".into()),
        &CloudflareConnectionRequest::Status {
            profile_id: "profile".into()
        }
    )
    .await
    .is_err());
    fixture.await.unwrap();
}
#[tokio::test]
async fn cloudflare_native_http_preserves_only_explicit_ingress_restart_handoff() {
    let canonical = r#"{"error":"cloudflare_ingress_not_applied","next_action":"restart_server"}"#;
    for (http_status, body, expected_code) in [
        (
            "503 Service Unavailable",
            canonical,
            "cloudflare_ingress_not_applied",
        ),
        (
            "409 Conflict",
            r#"{"error":"cloudflare_restart_server_required"}"#,
            "cloudflare_ingress_not_applied",
        ),
        (
            "409 Conflict",
            r#"{"error":"cloudflare_owner_repair_required"}"#,
            "cloudflare_owner_repair_required",
        ),
        (
            "409 Conflict",
            r#"{"error":"private-response-body"}"#,
            "cloudflare_control_unavailable",
        ),
        (
            "500 Internal Server Error",
            canonical,
            "cloudflare_control_unavailable",
        ),
        (
            "503 Service Unavailable",
            r#"{"error":"cloudflare_ingress_not_applied","next_action":"private-response-body"}"#,
            "cloudflare_control_unavailable",
        ),
        (
            "503 Service Unavailable",
            r#"{"error":"cloudflare_ingress_not_applied","next_action":"restart_server","secret":"private-response-body"}"#,
            "cloudflare_control_unavailable",
        ),
    ] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let fixture = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 8192];
            socket.read(&mut request).await.unwrap();
            let response = format!(
                "HTTP/1.1 {http_status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
        });
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap();
        let error = control_response(
            &client,
            &format!("http://{address}/api/connections/cloudflare"),
            &Secret::new("test-private-bootstrap".into()),
            &CloudflareConnectionRequest::Status {
                profile_id: "profile".into(),
            },
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, expected_code);
        let projected = serde_json::to_string(&error).unwrap();
        assert!(!projected.contains("private-response-body"));
        assert!(!projected.contains("test-private-bootstrap"));
        fixture.await.unwrap();
    }
}

#[tokio::test]
async fn cloudflare_native_http_distinguishes_auth_conflict_server_error_and_stage() {
    for (http_status, expected_code, expected_http) in [
        (
            "401 Unauthorized",
            "cloudflare_authentication_failed",
            401u16,
        ),
        ("403 Forbidden", "cloudflare_authentication_failed", 403u16),
        ("409 Conflict", "cloudflare_control_unavailable", 409u16),
        (
            "503 Service Unavailable",
            "cloudflare_control_unavailable",
            503u16,
        ),
    ] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let fixture = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 8192];
            socket.read(&mut request).await.unwrap();
            let body = r#"{"error":"PRIVATE_CF_SECRET"}"#;
            let response = format!(
                "HTTP/1.1 {http_status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
        });
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap();
        let error = control_response(
            &client,
            &format!("http://{address}/api/connections/cloudflare"),
            &Secret::new("test-private-bootstrap".into()),
            &CloudflareConnectionRequest::Status {
                profile_id: "cf-profile-1".into(),
            },
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, expected_code);
        let diag = error.diagnostic_ref().unwrap();
        assert_eq!(diag.http_status, Some(expected_http));
        assert_eq!(diag.stage.as_deref(), Some("cloudflare_status"));
        assert_eq!(diag.resource_id.as_deref(), Some("cf-profile-1"));
        if expected_http == 409 {
            assert!(
                !diag.retry_allowed,
                "an unknown conflict must not replay a write"
            );
            assert_eq!(
                diag.safe_action,
                crate::error::SafeRecoveryAction::ObserveBeforeRetry
            );
        }
        let projected = serde_json::to_string(&error).unwrap();
        assert!(!projected.contains("PRIVATE_CF_SECRET"));
        assert!(!projected.contains("test-private-bootstrap"));
        fixture.await.unwrap();
    }
}
