use super::*;
use delivery::{authorized_event, classify, finish, Outcome};
use hmac::{Hmac, Mac};
use reqwest::Client;
use std::{
    io::{BufRead, BufReader, Read, Write},
    sync::Arc,
};

#[test]
fn mcp_events_destination_and_status_policy() {
    for address in [
        "127.0.0.1",
        "169.254.169.254",
        "10.0.1.2",
        "100.64.0.1",
        "172.18.1.2",
        "192.168.0.2",
        "::1",
        "::ffff:127.0.0.1",
        "fc00::1",
        "fe80::1",
        "2001:db8::1",
        "2002:7f00:1::",
    ] {
        assert!(!webhook::public(address.parse().unwrap()));
    }
    for raw in [
        "http://example.org",
        "https://user@example.org",
        "https://localhost",
        "https://example.org/#fragment",
        "https://0x7f000001",
    ] {
        assert!(webhook::callback(raw).is_err())
    }
    assert!(webhook::check_echo("correct", br#"{"challenge":"invalid"}"#).is_err());
    assert!(matches!(classify(410), Outcome::Gone));
    for code in [301, 400, 403, 413] {
        assert!(matches!(classify(code), Outcome::Stop))
    }
    for code in [408, 429, 503] {
        assert!(matches!(classify(code), Outcome::Retry))
    }
}

fn valid_signature(key: &[u8], id: &str, ts: &str, bytes: &[u8], sig: &str) -> bool {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).unwrap();
    mac.update(id.as_bytes());
    mac.update(b".");
    mac.update(ts.as_bytes());
    mac.update(b".");
    mac.update(bytes);
    mac.verify_slice(&STANDARD.decode(sig.strip_prefix("v1,").unwrap()).unwrap())
        .is_ok()
}

// Only this fixture supplies an isolated TLS transport. No production URL,
// DNS, proxy, redirect or certificate policy has a local testing switch.
fn receiver(status: u16) -> Client {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let cert = rcgen::generate_simple_self_signed(vec!["receiver.example".into()]).unwrap();
    let client = Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .resolve("receiver.example", addr)
        .timeout(Duration::from_secs(3))
        .add_root_certificate(reqwest::Certificate::from_der(cert.cert.der()).unwrap())
        .build()
        .unwrap();
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![cert.cert.der().clone()],
        rustls::pki_types::PrivatePkcs8KeyDer::from(cert.key_pair.serialize_der()).into(),
    )
    .unwrap();
    std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut tls = rustls::StreamOwned::new(
            rustls::ServerConnection::new(Arc::new(config)).unwrap(),
            stream,
        );
        let mut reader = BufReader::new(&mut tls);
        let mut headers = std::collections::HashMap::new();
        for line in reader.by_ref().lines().take(32) {
            let line = line.unwrap();
            if line.is_empty() {
                break;
            }
            if let Some((k, v)) = line.split_once(": ") {
                headers.insert(k.to_lowercase(), v.to_owned());
            }
        }
        let mut body = vec![0u8; headers["content-length"].parse().unwrap()];
        reader.read_exact(&mut body).unwrap();
        let data: Value = serde_json::from_slice(&body).unwrap();
        let id = &headers["webhook-id"];
        let ts = &headers["webhook-timestamp"];
        let sig = &headers["webhook-signature"];
        assert!(headers["x-mcp-subscription-id"].starts_with("sub_"));
        assert!(!headers.contains_key("authorization"));
        let response = if data["type"] == "verification" {
            assert!(valid_signature(&[1; 32], id, ts, &body, sig));
            json!({"challenge":data["challenge"]}).to_string()
        } else {
            assert_eq!(data["eventId"], *id);
            assert_eq!(data["data"]["terminal_status"], "completed");
            assert_eq!(data["data"].as_object().unwrap().len(), 3);
            let (new, old) = sig.split_once(' ').unwrap();
            assert!(valid_signature(&[2; 32], id, ts, &body, new));
            assert!(valid_signature(&[1; 32], id, ts, &body, old));
            assert!(!valid_signature(&[3; 32], id, ts, &body, new));
            String::new()
        };
        write!(tls,"HTTP/1.1 {status} Response\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",response.len()).unwrap();
        tls.flush().unwrap();
    });
    client
}

pub(crate) fn oauth_account(db: &Database) -> AuthContext {
    let user = crate::test_support::seed_user(db, "alice");
    let client = crate::test_support::seed_oauth_client(db, &user);
    let token = crate::mcp::tests::seed_oauth_access_token(
        db,
        &client,
        &user,
        "runtime:read project:read project:write job:run",
    );
    let record = db
        .get_oauth_access_token_by_hash(&auth::hash_token(&token))
        .unwrap()
        .unwrap();
    AuthContext {
        user_id: Some(user.id),
        username: Some(user.username),
        scopes: record.scopes_vec(),
        api_key_id: Some(record.id),
        allowed_client_id: Some(client.client_id),
        token_kind: Some("oauth2".into()),
        ..AuthContext::new(auth::AuthKind::OAuth2Token)
    }
}

pub(crate) fn account(db: &Database, name: &str) -> AuthContext {
    let user = crate::test_support::seed_user(db, name);
    let key = crate::test_support::seed_user_token_with_scopes(
        db,
        &user,
        "runtime:read project:read project:write job:run",
    );
    let key = db
        .get_api_key_by_hash(&auth::hash_token(&key))
        .unwrap()
        .unwrap();
    AuthContext {
        user_id: Some(user.id),
        username: Some(user.username),
        scopes: key.scopes_vec(),
        api_key_id: Some(key.id),
        token_kind: Some("user".into()),
        ..AuthContext::new(auth::AuthKind::ApiToken)
    }
}

fn params(filter: Value, key: u8) -> Value {
    json!({"name":NAME,"arguments":filter,"delivery":{"mode":"webhook","url":"https://receiver.example/callback","secret":format!("whsec_{}",STANDARD.encode([key;32]))}})
}

pub(crate) async fn subscribe(rt: &ToolRuntime, a: &AuthContext, job: &str, project: &str) {
    let db = rt.job_terminal_db.as_ref().unwrap();
    let other = account(db, "bob");
    let subscribe = async |a: &AuthContext, filter: Value, key: u8| {
        process(
            rt,
            a,
            Some(json!(1)),
            "events/subscribe",
            params(filter, key),
            async |s: &Subscription| {
                webhook::verify_using(s, webhook::callback(&s.url)?, receiver(200)).await
            },
        )
        .await
    };
    let filter = json!({"job_id":job});
    for target in [filter.clone(), json!({"project_id":project})] {
        assert!(subscribe(&other, target, 1).await["error"].is_object());
    }
    let result = subscribe(a, filter.clone(), 1).await;
    assert!(result["result"]["id"].is_string(), "{result}");
    let refreshed = handle(rt, a, None, "events/subscribe", params(filter, 2)).await;
    assert_eq!(refreshed["result"]["id"], result["result"]["id"]);
    let project_filter = json!({"project_id":project});
    let sub = subscribe(a, project_filter.clone(), 1).await;
    assert!(sub["result"]["id"].is_string(), "{sub}");
    for _ in 0..2 {
        assert_eq!(
            handle(
                rt,
                a,
                None,
                "events/unsubscribe",
                params(project_filter.clone(), 1)
            )
            .await["result"],
            json!({})
        );
    }
}

pub(crate) async fn deliver(rt: &ToolRuntime, a: &AuthContext, job: &str) {
    let db = rt.job_terminal_db.as_ref().unwrap();
    let mut event_id = None;
    for (i, code) in [503, 200].into_iter().enumerate() {
        let d = db
            .claim_event(now() + i as i64 * 3_000_000)
            .unwrap()
            .expect("pending delivery");
        assert_eq!(d.job, job);
        let req = authorized_event(
            rt,
            db,
            &d,
            &crate::test_support::test_config_oauth2(Some("test")).oauth2,
        )
        .await
        .ok()
        .expect("authorized");
        let current = req.headers()["webhook-id"].clone();
        if let Some(previous) = event_id.replace(current.clone()) {
            assert_eq!(current, previous)
        }
        let response = receiver(code).execute(req).await.unwrap();
        finish(db, &d, classify(response.status().as_u16())).unwrap();
    }
    assert!(db.claim_event(now() + 60_000_000).unwrap().is_none());
    assert_eq!(rt.runner_registry.list_jobs(None).await.len(), 1);
    db.revoke_oauth_access_token(a.api_key_id.as_ref().unwrap(), Utc::now().timestamp())
        .unwrap();
    assert!(handle(
        rt,
        a,
        None,
        "events/subscribe",
        params(json!({"job_id":job}), 1)
    )
    .await["error"]
        .is_object());
}

pub(crate) async fn subscribe_project(rt: &ToolRuntime, a: &AuthContext, project: &str) {
    let result = process(
        rt,
        a,
        None,
        "events/subscribe",
        params(json!({"project_id":project}), 1),
        async |s: &Subscription| {
            webhook::verify_using(s, webhook::callback(&s.url)?, receiver(200)).await
        },
    )
    .await;
    assert!(result["result"]["id"].is_string(), "{result}");
}

pub(crate) async fn revoke_pending(rt: &ToolRuntime, a: &AuthContext, job: &str) {
    let db = rt.job_terminal_db.as_ref().unwrap();
    let delivery = db.claim_event(now()).unwrap().unwrap();
    let req = authorized_event(rt, db, &delivery, &Default::default())
        .await
        .ok()
        .unwrap();
    assert_eq!(delivery.job, job);
    // An unresponsive TLS peer cannot hold a registry lock or cause a redispatch.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let client = Client::builder()
        .https_only(true)
        .no_proxy()
        .resolve("receiver.example", listener.local_addr().unwrap())
        .timeout(Duration::from_millis(100))
        .build()
        .unwrap();
    let (result, observation) = tokio::join!(client.execute(req), rt.runner_registry.get_job(job));
    assert!(result.is_err_and(|e| e.is_timeout()));
    assert!(observation.is_ok());
    db.revoke_api_key(a.api_key_id.as_ref().unwrap(), Utc::now().timestamp())
        .unwrap();
    assert!(matches!(
        authorized_event(rt, db, &delivery, &Default::default()).await,
        Err(Outcome::Gone)
    ));
    finish(db, &delivery, Outcome::Gone).unwrap();
    assert!(db.claim_event(now() + 40_000_000).unwrap().is_none());
}
