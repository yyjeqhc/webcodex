use super::*;
use crate::mcp_providers::{env_source, McpProviderRequest, PRIVATE_ENV_PREFIX};
use std::collections::BTreeMap;
use std::ffi::OsStr;

const STALE: &str = "WebCodex_Desktop_Mcp_retired_fixture";
const VALUE: &str = r"D:\MCP fixture\state.db";

fn provider(enabled: bool) -> McpProviderRequest {
    McpProviderRequest {
        id: None,
        expected_revision: if enabled { 0 } else { 1 },
        name: if enabled { "Active" } else { "Disabled" }.into(),
        command: std::env::current_exe().unwrap().to_str().unwrap().into(),
        args: vec![],
        cwd: None,
        enabled,
        env: BTreeMap::from([("STATE_PATH".into(), Some(VALUE.into()))]),
    }
}

fn runner_record(root: &Path) -> EnvironmentRecord {
    serde_json::from_value(serde_json::json!({
        "schema_version": 1, "environment_id": "fixture-env", "configured": true,
        "request": { "mode": {"kind": "user_join"}, "service_scope": "user",
            "server_url": "http://127.0.0.1:1", "runner": true,
            "account":{"name":"fixture","identity":"fixture","home":root},
            "binaries":{"cli":"cli.exe","server":"server.exe","runner":"runner.exe"} },
        "runner_client_id":"fixture-client", "projects":[]
    }))
    .unwrap()
}

fn injected(
    component: Component,
    store: &EnvironmentStore,
    record: &EnvironmentRecord,
) -> Vec<(String, String)> {
    let mut command = Command::new("unused");
    prepare_command(component, store, record, &mut command).unwrap();
    let vars = command.get_envs().collect::<Vec<_>>();
    assert!(vars
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case(OsStr::new(STALE)) && v.is_none()));
    vars.into_iter()
        .filter_map(|(name, value)| {
            let key = name.to_str()?.to_ascii_uppercase();
            (key.starts_with(PRIVATE_ENV_PREFIX)).then_some((key, value?.to_str()?.to_owned()))
        })
        .collect()
}

#[tokio::test]
async fn scheduled_runner_uses_the_desktop_that_selected_its_environment() {
    const CHILD: &str = "WEBCODEX_TEST_TASK_FIXTURE";
    let Some(root) = std::env::var_os(CHILD).map(PathBuf::from) else {
        let temp = tempfile::tempdir().unwrap();
        let legacy_dir = temp.path().join("legacy");
        let old = McpProviderStore::load(&legacy_dir)
            .update(provider(true))
            .unwrap();
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "state::windows_user_task::tests::scheduled_runner_uses_the_desktop_that_selected_its_environment"])
            .env(CHILD, temp.path())
            .env("APPDATA", temp.path().join("roaming"))
            .env(unified_update::DESKTOP_DATA_DIR_ENV, &legacy_dir)
            .env(env_source(&old, 0), "outdated")
            .env(STALE, "obsolete")
            .stdin(std::process::Stdio::null())
            .status().unwrap();
        assert!(status.success());
        assert!(temp.path().join("custom/mcp-providers.json").exists());
        return;
    };
    let store =
        EnvironmentStore::open(webcodex_environment::default_environment_dir().unwrap()).unwrap();
    let config_path = store.root().join("runner.toml");
    let record = runner_record(&root);
    store.save_environment(&record).unwrap();
    std::fs::write(
        &config_path,
        "client_id='fixture-client'\nserver_url='http://127.0.0.1:1'\n",
    )
    .unwrap();

    // An upgraded task can start before the first restart through the new UI.
    let mut legacy = DesktopCore::new(root.join("legacy"), root.join("resources")).unwrap();
    legacy.save_config().await.unwrap();
    let old = &legacy.mcp_providers.profiles().unwrap()[0].id;
    assert!(store.desktop_data_dir().unwrap().is_none());
    assert_eq!(
        injected(Component::Runner, &store, &record),
        [(env_source(old, 0), VALUE.into())]
    );
    {
        use std::os::windows::fs::OpenOptionsExt;
        let _exclusive = std::fs::File::options()
            .read(true)
            .share_mode(0)
            .open(&legacy.config_path)
            .unwrap();
        assert!(injected(Component::Runner, &store, &record).is_empty());
    }
    std::fs::write(root.join("legacy/mcp-providers.json"), b"invalid").unwrap();
    assert!(prepare_command(
        Component::Runner,
        &store,
        &record,
        &mut Command::new("unused")
    )
    .is_err());

    // An override set only on Desktop is absent in the Scheduler host.
    let custom = root.join("custom");
    let mut core = DesktopCore::new(custom.clone(), root.join("resources")).unwrap();
    let active = core.mcp_providers.update(provider(true)).unwrap();
    core.mcp_providers.update(provider(false)).unwrap();
    core.reconcile_saved_providers(&store).await.unwrap();
    assert_eq!(store.desktop_data_dir().unwrap().unwrap(), custom);
    assert!(!std::fs::read_to_string(&config_path)
        .unwrap()
        .contains(VALUE));
    assert_eq!(
        injected(Component::Runner, &store, &record),
        [(env_source(&active, 0), VALUE.into())]
    );
    for component in [Component::Server, Component::Tunnel] {
        assert!(injected(component, &store, &record).is_empty());
    }
    let mut changed = record.clone();
    changed.environment_id.push_str("-replaced");
    assert!(injected(Component::Runner, &store, &changed).is_empty());
    let copy = EnvironmentStore::open(root.join("copy")).unwrap();
    copy.save_desktop_data_dir(&custom).unwrap();
    assert!(injected(Component::Runner, &copy, &record).is_empty());

    std::fs::write(custom.join("mcp-providers.json"), b"invalid").unwrap();
    assert!(prepare_command(
        Component::Runner,
        &store,
        &record,
        &mut Command::new("unused")
    )
    .is_err());
}

#[test]
fn unbound_runner_starts_when_legacy_desktop_directory_is_invalid() {
    const CHILD: &str = "WEBCODEX_TEST_UNBOUND_RUNNER_ROOT";
    let Some(root) = std::env::var_os(CHILD).map(PathBuf::from) else {
        let temp = tempfile::tempdir().unwrap();
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "state::windows_user_task::tests::unbound_runner_starts_when_legacy_desktop_directory_is_invalid"])
            .env(CHILD, temp.path())
            .env(unified_update::DESKTOP_DATA_DIR_ENV, "invalid-relative-directory")
            .env(STALE, "obsolete")
            .stdin(std::process::Stdio::null())
            .status().unwrap();
        assert!(status.success());
        assert!(temp.path().join("environment").exists());
        return;
    };
    let store = EnvironmentStore::open(root.join("environment")).unwrap();
    let record = runner_record(&root);
    let powershell = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let mut child = Command::new(powershell);
    child
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &format!("if (Test-Path Env:{STALE}) {{ exit 1 }}"),
        ])
        .stdin(std::process::Stdio::null());
    assert!(std::env::var_os(STALE).is_some());
    assert!(store.desktop_data_dir().unwrap().is_none());
    prepare_command(Component::Runner, &store, &record, &mut child).unwrap();
    assert!(child.status().unwrap().success());

    let invalid_binding = root.join("file");
    std::fs::write(&invalid_binding, b"not a Desktop directory").unwrap();
    store.save_desktop_data_dir(&invalid_binding).unwrap();
    assert!(prepare_command(Component::Runner, &store, &record, &mut child).is_err());
}
