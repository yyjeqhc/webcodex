use super::*;

#[test]
fn windows_owned_chromium_launch_reaches_real_cdp() {
    let Some(root) = std::env::var_os("PLAYWRIGHT_BROWSERS_PATH") else {
        return;
    };
    // Production ignores relative cache roots and falls back to other browsers.
    if !Path::new(&root).is_absolute() {
        return;
    }
    let Some(executable) = first_existing(windows_playwright_chromium_candidates(Path::new(&root)))
    else {
        return;
    };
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
