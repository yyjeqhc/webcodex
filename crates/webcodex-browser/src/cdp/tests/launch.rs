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
