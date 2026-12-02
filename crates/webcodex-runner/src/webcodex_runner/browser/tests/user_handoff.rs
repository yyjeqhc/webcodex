use super::*;

#[test]
fn browser_surface_extension_is_explicit_and_closed() {
    assert!(
        !parse::<SurfaceRequest>(r#"{"browser_id":"browser_test"}"#)
            .unwrap()
            .include_minimized
    );
    assert!(
        parse::<SurfaceRequest>(r#"{"browser_id":"browser_test","include_minimized":true}"#)
            .unwrap()
            .include_minimized
    );
    assert!(
        !parse::<SurfaceRequest>(r#"{"browser_id":"browser_test","include_minimized":false}"#)
            .unwrap()
            .include_minimized
    );
    for invalid in [
        r#"{"browser_id":"browser_test","include_minimized":null}"#,
        r#"{"browser_id":"browser_test","include_minimized":"true"}"#,
        r#"{"browser_id":"browser_test","pid":42}"#,
    ] {
        assert!(parse::<SurfaceRequest>(invalid).is_err());
    }
    assert!(
        parse::<BrowserRequest>(r#"{"browser_id":"browser_test","include_minimized":true}"#)
            .is_err()
    );
}

#[test]
fn browser_user_handoff_payloads_are_exact_and_closed() {
    assert!(parse::<BeginUserHandoffRequest>(r#"{"browser_id":"browser_exact","session_id":"session_owner","message_id":"message_attention"}"#).is_ok());
    assert!(parse::<FinishUserHandoffRequest>(r#"{"browser_id":"browser_exact","session_id":"session_owner","handoff_fence":"handoff_original"}"#).is_ok());
    for payload in [
        r#"{"browser_id":"browser_exact","session_id":"session_owner","message_id":"message_attention","renew":true}"#,
        r#"{"browser_id":"browser_exact","session_id":"session_owner","message_id":"message_attention","pid":42}"#,
    ] {
        assert!(parse::<BeginUserHandoffRequest>(payload).is_err());
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
#[test]
fn browser_user_handoff_is_unavailable_on_linux_before_browser_or_native_lookup() {
    let operation = RunnerBrowserOperation {
        kind: RunnerBrowserOperationKind::BeginUserHandoff,
        payload: r#"{"browser_id":"browser_stale","session_id":"session_owner","message_id":"message_attention"}"#.into(),
        timeout_secs: 30,
    };
    let result = handle_browser_operation(
        &BrowserSupervisor::new(),
        &RunnerPolicy::default(),
        &operation,
    );
    let output: Value = serde_json::from_str(result.stdout.as_deref().unwrap()).unwrap();
    assert_eq!(output["execution_state"], "not_started");
    assert_eq!(output["error"]["kind"], "browser_user_handoff_unavailable");
}

#[cfg(windows)]
#[test]
#[ignore = "requires an interactive Windows desktop, Chromium, and an empty isolated LOCALAPPDATA; run alone"]
fn managed_browser_minimized_surface_round_trip_live() {
    use std::time::Duration;
    use webcodex_core::runner_operation::{RunnerComputerOperation, RunnerComputerOperationKind};
    use windows_sys::core::BOOL;
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM},
        UI::WindowsAndMessaging::{
            EnumWindows, GetForegroundWindow, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
            ShowWindowAsync, SW_MINIMIZE,
        },
    };

    // This opt-in test must never use a user's existing Browser state.
    let root = PathBuf::from(std::env::var_os("LOCALAPPDATA").expect("isolated LOCALAPPDATA"));
    assert!(root.is_absolute() && root.read_dir().unwrap().next().is_none());
    let supervisor = BrowserSupervisor::new();
    let profile = format!("surface-smoke-{}", uuid::Uuid::new_v4().simple());
    let launched = supervisor
        .launch_managed(&profile)
        .expect("launch private Chromium");
    struct OwnedBrowser<'a> {
        supervisor: &'a BrowserSupervisor,
        id: String,
    }
    impl Drop for OwnedBrowser<'_> {
        fn drop(&mut self) {
            let _ = self.supervisor.close_browser(&self.id);
        }
    }
    let owned = OwnedBrowser {
        supervisor: &supervisor,
        id: launched.browser_id,
    };
    let policy = RunnerPolicy::default();
    let browser = |kind, payload: Value| {
        let result = handle_browser_operation(
            &supervisor,
            &policy,
            &RunnerBrowserOperation {
                kind,
                payload: payload.to_string(),
                timeout_secs: 30,
            },
        );
        serde_json::from_str::<Value>(result.stdout.as_deref().expect("Browser receipt")).unwrap()
    };
    let computer = |kind, payload: Value| {
        super::super::super::computer::handle_computer_operation(&RunnerComputerOperation {
            kind,
            control_epoch: None,
            payload: payload.to_string(),
            timeout_secs: 30,
        })
    };
    let resolve = || {
        browser(
            RunnerBrowserOperationKind::ResolveSurface,
            json!({"browser_id": owned.id, "include_minimized": true}),
        )
    };
    // CDP readiness can precede creation of the native top-level window.
    // Poll observation only, never replay a launch or an activation.
    let started = Instant::now();
    let visible = loop {
        let result = resolve();
        if result["ok"] == true
            || result["error"]["kind"] != "browser_surface_unavailable"
            || result["error"]["message"]
                != "surface_unavailable: no window belongs to the exact Browser process"
            || started.elapsed() >= Duration::from_secs(5)
        {
            break result;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    eprintln!("initial native mapping after {:?}", started.elapsed());
    assert_eq!(visible["ok"], true, "{visible}");
    assert_eq!(visible["result"]["minimized"], false);
    let visible_id = visible["result"]["surface_id"].as_str().unwrap();
    let legacy = browser(
        RunnerBrowserOperationKind::ResolveSurface,
        json!({"browser_id": owned.id}),
    );
    assert_eq!(legacy["ok"], true, "{legacy}");
    assert!(legacy["result"].get("minimized").is_none());

    // The test-only native minimize targets exactly the newly owned Browser.
    // No PID/HWND is supplied through a model-facing tool.
    let pid = supervisor
        .with_native_window(&owned.id, |hint| Ok(hint.process_id))
        .unwrap();
    struct Search {
        pid: u32,
        windows: Vec<HWND>,
    }
    unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> BOOL {
        let search = &mut *(data as *mut Search);
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == search.pid && IsWindowVisible(hwnd) != 0 {
            search.windows.push(hwnd);
        }
        1
    }
    let mut search = Search {
        pid,
        windows: Vec::new(),
    };
    assert_ne!(
        unsafe { EnumWindows(Some(visit), &mut search as *mut Search as LPARAM) },
        0
    );
    assert_eq!(search.windows.len(), 1, "ambiguous owned Browser HWND");
    let hwnd = search.windows[0];
    let mut actual_pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut actual_pid) };
    assert_eq!(actual_pid, pid);
    assert_ne!(unsafe { ShowWindowAsync(hwnd, SW_MINIMIZE) }, 0);
    let deadline = Instant::now() + Duration::from_secs(3);
    while unsafe { IsIconic(hwnd) } == 0 {
        assert!(Instant::now() < deadline, "owned Browser did not minimize");
        std::thread::sleep(Duration::from_millis(20));
    }

    let legacy_minimized = browser(
        RunnerBrowserOperationKind::ResolveSurface,
        json!({"browser_id": owned.id}),
    );
    assert_eq!(legacy_minimized["ok"], false);
    let minimized = resolve();
    assert_eq!(minimized["ok"], true, "{minimized}");
    assert_eq!(minimized["result"]["minimized"], true);
    assert_eq!(minimized["result"]["focused"], false);
    assert_eq!(minimized["result"]["active"], false);
    let minimized_id = minimized["result"]["surface_id"].as_str().unwrap();
    assert_ne!(visible_id, minimized_id);
    for id in [visible_id, minimized_id] {
        assert!(computer(
            RunnerComputerOperationKind::Snapshot,
            json!({"surface_id": id})
        )
        .error
        .is_some());
    }

    // CDP remains independent of the native visibility state.
    let baseline = supervisor.pages(&owned.id, 32).unwrap();
    let count = baseline.len();
    let added = supervisor.new_page(&owned.id).unwrap();
    assert_eq!(supervisor.pages(&owned.id, 32).unwrap().len(), count + 1);
    supervisor.close_page(&owned.id, &added.page_id).unwrap();
    let baseline_ids: std::collections::BTreeSet<_> =
        baseline.iter().map(|page| page.page_id.clone()).collect();
    let current_ids: std::collections::BTreeSet<_> = supervisor
        .pages(&owned.id, 32)
        .unwrap()
        .into_iter()
        .map(|page| page.page_id)
        .collect();
    assert_eq!(current_ids, baseline_ids);

    // Chromium may raise its native window while creating a foreground tab.
    // Test recovery from a genuinely minimized state independently of CDP.
    let mut current = resolve();
    assert_eq!(current["ok"], true, "{current}");
    eprintln!(
        "native window minimized after CDP round trip: {}",
        current["result"]["minimized"]
    );
    if current["result"]["minimized"] == false {
        let mut actual_pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd, &mut actual_pid) };
        assert_eq!(actual_pid, pid);
        assert_ne!(unsafe { ShowWindowAsync(hwnd, SW_MINIMIZE) }, 0);
        let deadline = Instant::now() + Duration::from_secs(3);
        while unsafe { IsIconic(hwnd) } == 0 {
            assert!(
                Instant::now() < deadline,
                "owned Browser did not minimize again"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        current = resolve();
    }
    assert_eq!(current["ok"], true, "{current}");
    assert_eq!(current["result"]["minimized"], true);
    let current_id = current["result"]["surface_id"].as_str().unwrap();
    let activation = computer(
        RunnerComputerOperationKind::ActivateWindow,
        json!({"surface_id": current_id}),
    );
    assert!(activation.error.is_none(), "{:?}", activation.error);
    let receipt: Value = serde_json::from_str(activation.stdout.as_deref().unwrap()).unwrap();
    assert_eq!(receipt["success"], true);
    assert_eq!(unsafe { IsIconic(hwnd) }, 0);
    assert_eq!(unsafe { GetForegroundWindow() }, hwnd);

    let restored = resolve();
    assert_eq!(restored["ok"], true, "{restored}");
    assert_eq!(restored["result"]["minimized"], false);
    assert_eq!(restored["result"]["focused"], true);
    let restored_id = restored["result"]["surface_id"].as_str().unwrap();
    assert_ne!(current_id, restored_id);
    assert!(computer(
        RunnerComputerOperationKind::Snapshot,
        json!({"surface_id": current_id})
    )
    .error
    .is_some());
    let capture = computer(
        RunnerComputerOperationKind::SnapshotRegion,
        json!({"surface_id": restored_id, "region": null, "max_width": 640, "max_height": 480}),
    );
    assert!(capture.error.is_none(), "{:?}", capture.error);
    let image: Value = serde_json::from_str(capture.stdout.as_deref().unwrap()).unwrap();
    assert!(image["file_bytes"].as_u64().unwrap() > 0);
    assert_eq!(image["surface"]["surface_id"], restored_id);
    drop(owned);
    assert!(supervisor.list_browsers().is_empty());
}
