use super::*;

#[test]
#[ignore = "requires explicit WEBCODEX_BROWSER_EXECUTABLE for real Windows CDP"]
fn windows_owned_chromium_launch_reaches_real_cdp() {
    let executable = PathBuf::from(
        std::env::var_os("WEBCODEX_BROWSER_EXECUTABLE")
            .expect("set WEBCODEX_BROWSER_EXECUTABLE to an absolute Chromium executable"),
    );
    assert!(executable.is_absolute() && executable.is_file());
    assert_eq!(discover_chromium_executable(), Some(executable.clone()));

    let mut ephemeral = CdpBackend::launch(&executable).unwrap();
    let ephemeral_page = ephemeral.new_page().unwrap();
    assert!(!ephemeral_page.is_empty());
    assert!(!ephemeral.pages().unwrap().is_empty());
    drop(ephemeral);

    let fixture = tempfile::tempdir().unwrap();
    let profile = ManagedProfile::acquire(&fixture.path().join("browser"), "validation").unwrap();
    let mut managed =
        CdpBackend::launch_profile(&executable, OwnedProfile::Managed(profile), true).unwrap();
    let page_id = managed.new_page().unwrap();
    assert!(!page_id.is_empty());
    assert!(!managed.pages().unwrap().is_empty());
    drop(managed);
}

#[test]
#[ignore = "requires explicit WEBCODEX_BROWSER_EXECUTABLE for real Windows CDP"]
fn windows_owned_chromium_close_target_observation_stress_live() {
    use std::collections::BTreeSet;
    let executable = PathBuf::from(
        std::env::var_os("WEBCODEX_BROWSER_EXECUTABLE")
            .expect("set WEBCODEX_BROWSER_EXECUTABLE to an absolute Chromium executable"),
    );
    assert!(executable.is_absolute() && executable.is_file());
    let mut backend = CdpBackend::launch(&executable).unwrap();
    let ids = |backend: &CdpBackend, deadline| -> BTreeSet<String> {
        backend
            .page_list_until(deadline)
            .unwrap()
            .into_iter()
            .map(|page| page.target_id)
            .collect()
    };
    let initial_deadline = Instant::now() + REQUEST_TIMEOUT;
    let baseline = loop {
        let observed = ids(&backend, initial_deadline);
        if !observed.is_empty() {
            break observed;
        }
        assert!(
            Instant::now() < initial_deadline,
            "initial page was not observed"
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    let mut max_close_ms = 0;
    for round in 1..=100 {
        let target = backend.new_page().unwrap();
        let mut expected = baseline.clone();
        assert!(expected.insert(target.clone()));
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let observed = ids(&backend, deadline);
            assert!(observed.is_subset(&expected), "unexpected page on create");
            if observed == expected {
                break;
            }
            assert!(Instant::now() < deadline, "create target not observed");
            std::thread::sleep(Duration::from_millis(5));
        }
        let started = Instant::now();
        backend.close_page(&target).unwrap();
        max_close_ms = max_close_ms.max(started.elapsed().as_millis());
        assert_eq!(
            ids(&backend, Instant::now() + REQUEST_TIMEOUT),
            baseline,
            "successful close exposed an obsolete target in round {round}"
        );
    }
    eprintln!("CLOSE_STRESS rounds=100 verified=100 max_close_ms={max_close_ms}");
    drop(backend);
}
