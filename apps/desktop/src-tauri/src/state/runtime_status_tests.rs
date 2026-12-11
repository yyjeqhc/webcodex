use super::*;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

#[tokio::test]
async fn persistent_display_refreshes_after_identical_http_failures_and_recovers() {
    // Exercise the same default store and refresh entry point as the UI/tray,
    // without adopting an installed Environment or changing the test runner.
    const CHILD: &str = "WEBCODEX_TEST_PERSISTENT_DISPLAY_ROOT";
    let Some(root) = std::env::var_os(CHILD).map(PathBuf::from) else {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "state::runtime_status_tests::persistent_display_refreshes_after_identical_http_failures_and_recovers", "--nocapture"])
            .env(CHILD, &root)
            .env("APPDATA", &root)
            .env("LOCALAPPDATA", &root)
            .env("XDG_CONFIG_HOME", &root)
            .stdin(std::process::Stdio::null())
            .output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        return;
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let store_dir = webcodex_environment::default_environment_dir().unwrap();
    assert!(store_dir.starts_with(&root));
    let store = webcodex_environment::EnvironmentStore::open(store_dir).unwrap();
    let environment = serde_json::from_value(serde_json::json!({
        "schema_version": 1, "environment_id": "display-test", "configured": true,
        "request": { "mode": {"kind": "user_join"}, "runner": false,
            "server_url": format!("http://{}", listener.local_addr().unwrap()),
            "account":{"name":"fixture","identity":"fixture","home":root},
            "binaries":{"cli":"fixture","server":"fixture","runner":"fixture"} },
        "projects":[]
    }))
    .unwrap();
    store.save_environment(&environment).unwrap();
    // Reuse a private file created by the store (including Windows ACLs).
    drop(store.lock().unwrap());
    let token = store.root().join("webcodex-user-token");
    std::fs::rename(store.root().join("setup.lock"), &token).unwrap();
    std::fs::write(token, "wc_pat_display_fixture").unwrap();
    let state = AppState::new(root.join("desktop"), root.join("resources")).unwrap();
    let server = tokio::spawn(async move {
        for status in [200, 401, 401, 200] {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            assert_eq!(
                line.trim_end(),
                "POST /api/runtime-console/overview?include_sessions=false HTTP/1.1"
            );
            loop {
                line.clear();
                assert!(stream.read_line(&mut line).await.unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
            }
            let mut body = [0; 2];
            stream.read_exact(&mut body).await.unwrap();
            assert_eq!(&body, b"{}");
            let body = r#"{"service":"webcodex"}"#;
            stream.get_mut().write_all(format!("HTTP/1.1 {status} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
        }
    });
    let mut generation = state.runtime_state().state_generation;
    for expected in [
        ServerReadiness::Ready,
        ServerReadiness::Error,
        ServerReadiness::Error,
        ServerReadiness::Ready,
    ] {
        let updated = tokio::time::timeout(Duration::from_secs(10), state.refresh_runtime_status())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(updated.readiness.server, expected);
        assert!(
            updated.state_generation > generation,
            "each sequential poll must publish its own observation"
        );
        generation = updated.state_generation;
    }
    server.await.unwrap();
}
