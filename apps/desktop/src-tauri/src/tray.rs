use crate::desktop_locale::{DesktopLocale, DesktopLocaleState};
use crate::desktop_shell::{self, NavigationTarget};
use crate::models::{
    DesktopOperationPhase, DesktopStateSnapshot, Experience, RunnerReadiness, ServerReadiness,
    ServerTopology,
};
use crate::state::AppState;
use std::sync::Mutex;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
#[cfg(target_os = "windows")]
use tauri::tray::{MouseButton, MouseButtonState, TrayIconEvent};
use tauri::{AppHandle, Manager};

const TRAY_ID: &str = "webcodex-desktop";
const OPEN_ID: &str = "tray.open";
const LIGHTWEIGHT_ID: &str = "tray.lightweight";
const ACTIVITY_ID: &str = "tray.activity";
const SETTINGS_ID: &str = "tray.settings";
const RESUME_RUNTIME_ID: &str = "tray.resume_runtime";
const STOP_RUNTIME_ID: &str = "tray.stop_runtime";
const CONNECT_ID: &str = "tray.connections";
const STOP_QUICK_SHARE_ID: &str = "tray.stop_quick_share";
const CANCEL_OPERATION_PREFIX: &str = "tray.cancel_operation:";
const PAUSE_COMPUTER_PREFIX: &str = "tray.pause_computer:";
const RESUME_COMPUTER_PREFIX: &str = "tray.resume_computer:";
const LAUNCH_AT_LOGIN_ID: &str = "tray.launch_at_login";
const HIDE_DOCK_ICON_ID: &str = "tray.hide_dock_icon";
const QUIT_ID: &str = "tray.quit";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RuntimeStatus {
    Ready,
    Stopped,
    NeedsAttention,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConnectionStatus {
    Ready,
    ObservedUse,
    WaitingForChatGpt,
    NotConnected,
    NeedsAttention,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RuntimeAction {
    Resume,
    Stop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConnectionAction {
    Manage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TrayProjection {
    computer_status: &'static str,
    computer: Option<webcodex_computer_control::ControlSnapshot>,
    locale: DesktopLocale,
    lightweight_available: bool,
    runtime_status: RuntimeStatus,
    connection_status: ConnectionStatus,
    runtime_action: Option<RuntimeAction>,
    connection_action: Option<ConnectionAction>,
    stop_quick_share: bool,
    cancel_operation_id: Option<String>,
    cancel_operation_enabled: bool,
    operation_busy: bool,
    launch_at_login: Option<bool>,
    hide_dock_icon: bool,
}

#[derive(Default)]
pub struct TrayPresentationCache {
    computer_io: tokio::sync::Mutex<()>,
    computer: Mutex<Option<crate::computer_control::Observation>>,
    projection: Mutex<Option<TrayProjection>>,
    launch_at_login: Mutex<Option<bool>>,
}

impl TrayProjection {
    fn with_lightweight_available(mut self, available: bool) -> Self {
        self.lightweight_available = available;
        self
    }

    fn with_hide_dock_icon(mut self, hide: bool) -> Self {
        self.hide_dock_icon = hide;
        self
    }
}

impl TrayProjection {
    fn from_snapshot(
        snapshot: &DesktopStateSnapshot,
        launch_at_login: Option<bool>,
        locale: DesktopLocale,
    ) -> Self {
        let local_full = snapshot.topology.as_ref().is_some_and(|topology| {
            topology.experience == Experience::Full
                && matches!(&topology.server, ServerTopology::Local)
        });
        let runtime_stopped = matches!(snapshot.readiness.server, ServerReadiness::Stopped)
            && matches!(snapshot.readiness.runner, RunnerReadiness::Stopped);
        let runtime_status = if snapshot.readiness.runtime_ready {
            RuntimeStatus::Ready
        } else if snapshot.topology.is_none() || runtime_stopped {
            RuntimeStatus::Stopped
        } else {
            RuntimeStatus::NeedsAttention
        };
        let tunnel_error =
            snapshot.connections.running == 0 && snapshot.connections.needs_attention > 0;
        let observed_use = snapshot.readiness.runtime_ready
            && snapshot
                .chatgpt_activity
                .as_ref()
                .is_some_and(|activity| activity.observed);
        let connection_status = if snapshot.readiness.ready_for_chatgpt {
            ConnectionStatus::Ready
        } else if tunnel_error {
            ConnectionStatus::NeedsAttention
        } else if observed_use {
            ConnectionStatus::ObservedUse
        } else if snapshot.connections.running > 0 {
            ConnectionStatus::WaitingForChatGpt
        } else if snapshot.connections.any_active() {
            ConnectionStatus::NeedsAttention
        } else {
            ConnectionStatus::NotConnected
        };
        let runtime_action = if local_full {
            if runtime_stopped {
                Some(RuntimeAction::Resume)
            } else {
                Some(RuntimeAction::Stop)
            }
        } else {
            None
        };
        let connection_action = local_full.then_some(ConnectionAction::Manage);
        let cancel_operation_id = snapshot
            .current_operation
            .as_ref()
            .filter(|operation| operation.cancellable)
            .map(|operation| operation.id.clone());
        let cancel_operation_enabled =
            snapshot
                .current_operation
                .as_ref()
                .is_some_and(|operation| {
                    operation.cancellable && operation.phase == DesktopOperationPhase::Running
                });
        Self {
            computer_status: "tray.computerUnavailable",
            computer: None,
            locale,
            lightweight_available: true,
            runtime_status,
            connection_status,
            runtime_action,
            connection_action,
            stop_quick_share: snapshot.quick_share.is_some(),
            cancel_operation_id,
            cancel_operation_enabled,
            operation_busy: snapshot.current_operation.is_some(),
            launch_at_login,
            hide_dock_icon: false,
        }
    }
}

pub fn setup(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let snapshot = app.state::<AppState>().get_state();
    let launch_at_login = desktop_shell::launch_at_login_enabled(app).ok();
    app.state::<TrayPresentationCache>()
        .launch_at_login
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone_from(&launch_at_login);
    let projection = TrayProjection::from_snapshot(
        &snapshot,
        launch_at_login,
        app.state::<DesktopLocaleState>().get(),
    )
    .with_lightweight_available(
        app.state::<desktop_shell::DesktopShellState>()
            .can_enter_lightweight(),
    )
    .with_hide_dock_icon(
        app.state::<desktop_shell::DockIconState>()
            .hide_when_closed(),
    );
    let menu = build_menu(app, &projection)?;
    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .tooltip("WebCodex Desktop")
        .icon_as_template(cfg!(target_os = "macos"))
        .show_menu_on_left_click(cfg!(target_os = "macos"))
        .on_menu_event(|app, event| handle_menu_event(app, event.id().as_ref()))
        .on_tray_icon_event(|tray, event| {
            let app = tray.app_handle();
            observe_launch_at_login(app);
            let snapshot = app.state::<AppState>().get_state();
            refresh_from_snapshot(app, &snapshot);
            let _ = &event;
            #[cfg(target_os = "windows")]
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                }
            ) {
                let _ = desktop_shell::show_main_window(app);
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    app.state::<TrayPresentationCache>()
        .projection
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .replace(projection);
    Ok(())
}

/// Exactly one native observer per Desktop. Loaded renderers already observe;
/// while unloaded, refresh only existing persistent service status. This never
/// resumes Runtime or Connections and never overlaps its own previous refresh.
pub fn start_background_observer(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(3));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            let shell = app.state::<desktop_shell::DesktopShellState>();
            if shell.close_disposition() == desktop_shell::CloseDisposition::AllowExit {
                break;
            }
            if !shell.needs_background_observation() {
                continue;
            }
            let state = app.state::<AppState>();
            let mut snapshot = state.runtime_state();
            if should_refresh_persistent_status(&snapshot) {
                if let Ok(fresh) = state.observe_runtime_status().await {
                    snapshot = fresh;
                }
            }
            refresh_from_snapshot(&app, &snapshot);
        }
    });
}

#[cfg(windows)]
pub fn start_computer_observer(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_millis(300));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            if app
                .state::<desktop_shell::DesktopShellState>()
                .close_disposition()
                == desktop_shell::CloseDisposition::AllowExit
            {
                break;
            }
            let snapshot = app.state::<AppState>().runtime_state();
            let cache = app.state::<TrayPresentationCache>();
            let _io = cache.computer_io.lock().await;
            let observed =
                tokio::task::spawn_blocking(move || crate::computer_control::observe(&snapshot))
                    .await
                    .ok()
                    .flatten();
            let snapshot = app.state::<AppState>().runtime_state();
            let observed = observed.filter(|observation| observation.matches(&snapshot));
            let edge_activity = observed.as_ref().is_some_and(|observation| {
                observation.state.controlling
                    || crate::computer_control::status_key(Some(&observation.state))
                        == "tray.computerRecentControl"
            });
            app.state::<crate::computer_control::presentation::Presentation>()
                .controlling
                .store(
                    edge_activity
                        && observed
                            .as_ref()
                            .is_some_and(|observation| !observation.state.paused),
                    std::sync::atomic::Ordering::Release,
                );
            *app.state::<TrayPresentationCache>()
                .computer
                .lock()
                .unwrap_or_else(|p| p.into_inner()) = observed;
            refresh_from_snapshot(&app, &snapshot);
            // WebView construction stays on the asynchronous observer, never
            // inside a synchronous native menu callback.
            crate::computer_control::presentation::update_edge(&app, edge_activity);
        }
    });
}

fn should_refresh_persistent_status(snapshot: &DesktopStateSnapshot) -> bool {
    snapshot.persistent_environment.is_some() && snapshot.current_operation.is_none()
}

pub fn refresh_from_snapshot(app: &AppHandle, snapshot: &DesktopStateSnapshot) {
    let cache = app.state::<TrayPresentationCache>();
    let launch_at_login = *cache
        .launch_at_login
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut projection = TrayProjection::from_snapshot(
        snapshot,
        launch_at_login,
        app.state::<DesktopLocaleState>().get(),
    )
    .with_lightweight_available(
        app.state::<desktop_shell::DesktopShellState>()
            .can_enter_lightweight(),
    )
    .with_hide_dock_icon(
        app.state::<desktop_shell::DockIconState>()
            .hide_when_closed(),
    );
    projection.computer = cache
        .computer
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_ref()
        .filter(|observation| observation.matches(snapshot))
        .map(|observation| observation.state.clone());
    projection.computer_status = crate::computer_control::status_key(projection.computer.as_ref());
    {
        let cached = cache
            .projection
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if cached.as_ref() == Some(&projection) {
            return;
        }
    }
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    if cfg!(windows) {
        let _ = tray.set_tooltip(Some(format!(
            "WebCodex · {}",
            projection.locale.text(projection.computer_status)
        )));
    }
    match build_menu(app, &projection).and_then(|menu| tray.set_menu(Some(menu))) {
        Ok(()) => {
            cache
                .projection
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .replace(projection);
        }
        Err(error) => eprintln!("WebCodex tray refresh failed: {error}"),
    }
}

pub fn set_launch_at_login_observation(app: &AppHandle, observed: Option<bool>) {
    let cache = app.state::<TrayPresentationCache>();
    cache
        .launch_at_login
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone_from(&observed);
    let snapshot = app.state::<AppState>().get_state();
    refresh_from_snapshot(app, &snapshot);
}

fn observe_launch_at_login(app: &AppHandle) {
    set_launch_at_login_observation(app, desktop_shell::launch_at_login_enabled(app).ok());
}

fn build_menu(app: &AppHandle, projection: &TrayProjection) -> tauri::Result<Menu<tauri::Wry>> {
    let locale = projection.locale;
    let menu = Menu::new(app)?;
    if cfg!(windows) {
        if let Some(state) = &projection.computer {
            let (paused, key, enabled) = crate::computer_control::menu_action(state);
            let prefix = if paused {
                PAUSE_COMPUTER_PREFIX
            } else {
                RESUME_COMPUTER_PREFIX
            };
            let action = MenuItem::with_id(
                app,
                format!("{prefix}{}", state.epoch),
                locale.text(key),
                enabled,
                None::<&str>,
            )?;
            menu.append(&action)?;
        }
    }
    let runtime = MenuItem::new(
        app,
        match projection.runtime_status {
            RuntimeStatus::Ready => locale.text("tray.runtimeReady"),
            RuntimeStatus::Stopped => locale.text("tray.runtimeStopped"),
            RuntimeStatus::NeedsAttention => locale.text("tray.runtimeNeedsAttention"),
        },
        false,
        None::<&str>,
    )?;
    let connection = MenuItem::new(
        app,
        match projection.connection_status {
            ConnectionStatus::Ready => locale.text("tray.connectionVerified"),
            ConnectionStatus::ObservedUse => locale.text("tray.projectUseObserved"),
            ConnectionStatus::WaitingForChatGpt => locale.text("tray.waitingForChatGpt"),
            ConnectionStatus::NotConnected => locale.text("tray.projectUseNotObserved"),
            ConnectionStatus::NeedsAttention => locale.text("tray.connectionNeedsAttention"),
        },
        false,
        None::<&str>,
    )?;
    let status_separator = PredefinedMenuItem::separator(app)?;
    let open = MenuItem::with_id(app, OPEN_ID, locale.text("tray.open"), true, None::<&str>)?;
    let lightweight = MenuItem::with_id(
        app,
        LIGHTWEIGHT_ID,
        locale.text("tray.lightweight"),
        projection.lightweight_available,
        None::<&str>,
    )?;
    let activity = MenuItem::with_id(
        app,
        ACTIVITY_ID,
        locale.text("tray.activity"),
        true,
        None::<&str>,
    )?;
    let settings = MenuItem::with_id(
        app,
        SETTINGS_ID,
        locale.text("tray.settings"),
        true,
        None::<&str>,
    )?;
    menu.append_items(&[
        &runtime,
        &connection,
        &status_separator,
        &open,
        &activity,
        &settings,
        &lightweight,
    ])?;

    let mut has_context_action = false;
    if let Some(action) = projection.runtime_action {
        let (id, text) = match action {
            RuntimeAction::Resume => (RESUME_RUNTIME_ID, locale.text("tray.resumeRuntime")),
            RuntimeAction::Stop => (STOP_RUNTIME_ID, locale.text("tray.stopRuntime")),
        };
        let item = MenuItem::with_id(app, id, text, !projection.operation_busy, None::<&str>)?;
        if !has_context_action {
            menu.append(&PredefinedMenuItem::separator(app)?)?;
            has_context_action = true;
        }
        menu.append(&item)?;
    }
    if let Some(action) = projection.connection_action {
        let (id, text) = match action {
            ConnectionAction::Manage => (CONNECT_ID, locale.text("tray.connections")),
        };
        let item = MenuItem::with_id(app, id, text, !projection.operation_busy, None::<&str>)?;
        if !has_context_action {
            menu.append(&PredefinedMenuItem::separator(app)?)?;
            has_context_action = true;
        }
        menu.append(&item)?;
    }
    if projection.stop_quick_share {
        let item = MenuItem::with_id(
            app,
            STOP_QUICK_SHARE_ID,
            locale.text("tray.stopQuickShare"),
            !projection.operation_busy,
            None::<&str>,
        )?;
        if !has_context_action {
            menu.append(&PredefinedMenuItem::separator(app)?)?;
            has_context_action = true;
        }
        menu.append(&item)?;
    }
    if let Some(operation_id) = &projection.cancel_operation_id {
        let item = MenuItem::with_id(
            app,
            format!("{CANCEL_OPERATION_PREFIX}{operation_id}"),
            locale.text("tray.cancelOperation"),
            projection.cancel_operation_enabled,
            None::<&str>,
        )?;
        if !has_context_action {
            menu.append(&PredefinedMenuItem::separator(app)?)?;
        }
        menu.append(&item)?;
    }

    let preferences_separator = PredefinedMenuItem::separator(app)?;
    let launch_at_login = CheckMenuItem::with_id(
        app,
        LAUNCH_AT_LOGIN_ID,
        locale.text("tray.launchAtLogin"),
        projection.launch_at_login.is_some(),
        projection.launch_at_login.unwrap_or(false),
        None::<&str>,
    )?;
    let quit_separator = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, QUIT_ID, locale.text("tray.quit"), true, None::<&str>)?;
    menu.append_items(&[&preferences_separator, &launch_at_login])?;
    if cfg!(target_os = "macos") {
        menu.append(&CheckMenuItem::with_id(
            app,
            HIDE_DOCK_ICON_ID,
            locale.text("tray.hideDockIcon"),
            true,
            projection.hide_dock_icon,
            None::<&str>,
        )?)?;
    }
    menu.append_items(&[&quit_separator, &quit])?;
    Ok(menu)
}

pub(crate) fn handle_menu_event(app: &AppHandle, id: &str) {
    for (prefix, paused) in [
        (PAUSE_COMPUTER_PREFIX, true),
        (RESUME_COMPUTER_PREFIX, false),
    ] {
        if let Some(epoch) = id.strip_prefix(prefix) {
            let observed = app
                .state::<TrayPresentationCache>()
                .computer
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone();
            if let Some(observed) = observed.filter(|observation| observation.state.epoch == epoch)
            {
                set_computer_paused(app, observed, paused);
            }
            return;
        }
    }
    match id {
        OPEN_ID => {
            let _ = desktop_shell::show_main_window(app);
        }
        LIGHTWEIGHT_ID => {
            if let Err(error) = desktop_shell::enter_lightweight_mode(app) {
                eprintln!("WebCodex tray action failed: {}", error.code);
            }
        }
        ACTIVITY_ID => {
            let _ = desktop_shell::navigate(app, NavigationTarget::Activity);
        }
        SETTINGS_ID => {
            let _ = desktop_shell::navigate(app, NavigationTarget::Settings);
        }
        RESUME_RUNTIME_ID => spawn_state_action(app, TrayStateAction::ResumeRuntime),
        STOP_RUNTIME_ID => spawn_state_action(app, TrayStateAction::StopRuntime),
        CONNECT_ID => {
            let _ = desktop_shell::navigate(app, NavigationTarget::Connections);
        }
        STOP_QUICK_SHARE_ID => spawn_state_action(app, TrayStateAction::StopQuickShare),
        LAUNCH_AT_LOGIN_ID => match desktop_shell::launch_at_login_enabled(app) {
            Ok(current) => match desktop_shell::set_launch_at_login(app, !current) {
                Ok(enabled) => set_launch_at_login_observation(app, Some(enabled)),
                Err(_) => {
                    observe_launch_at_login(app);
                    let _ = desktop_shell::navigate(app, NavigationTarget::Settings);
                }
            },
            Err(_) => {
                set_launch_at_login_observation(app, None);
                let _ = desktop_shell::navigate(app, NavigationTarget::Settings);
            }
        },
        HIDE_DOCK_ICON_ID => {
            let hide = !app
                .state::<desktop_shell::DockIconState>()
                .hide_when_closed();
            desktop_shell::set_hide_dock_icon(app, hide);
            let snapshot = app.state::<AppState>().get_state();
            refresh_from_snapshot(app, &snapshot);
        }
        QUIT_ID => desktop_shell::request_application_exit(app),
        _ => {
            if let Some(action) = cancel_action_from_menu_id(id) {
                spawn_state_action(app, action);
            }
        }
    }
}

#[cfg(windows)]
pub(crate) fn pause_computer(app: &AppHandle) {
    let observed = app
        .state::<TrayPresentationCache>()
        .computer
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    if let Some(observed) = observed {
        set_computer_paused(app, observed, true);
    }
}

fn set_computer_paused(
    app: &AppHandle,
    observed: crate::computer_control::Observation,
    paused: bool,
) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let cache = app.state::<TrayPresentationCache>();
        let _io = cache.computer_io.lock().await;
        let snapshot = app.state::<AppState>().get_state();
        let updated = tokio::task::spawn_blocking(move || {
            match crate::computer_control::set_paused(&snapshot, observed, paused) {
                Ok(updated) => Some(updated),
                Err(error) => {
                    eprintln!("WebCodex Computer control action failed: {error}");
                    // Status owns the sticky persistence failure as well as the
                    // new epoch. Re-read after a failed action to offer a fenced
                    // retry rather than restoring an older menu observation.
                    crate::computer_control::observe(&snapshot)
                }
            }
        })
        .await
        .ok()
        .flatten();
        *app.state::<TrayPresentationCache>()
            .computer
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = updated;
        refresh_from_snapshot(&app, &app.state::<AppState>().get_state());
    });
}

fn cancel_action_from_menu_id(id: &str) -> Option<TrayStateAction> {
    id.strip_prefix(CANCEL_OPERATION_PREFIX)
        .filter(|operation_id| !operation_id.is_empty())
        .map(|operation_id| TrayStateAction::CancelOperation(operation_id.to_owned()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TrayStateAction {
    ResumeRuntime,
    StopRuntime,
    StopQuickShare,
    CancelOperation(String),
}

fn spawn_state_action(app: &AppHandle, action: TrayStateAction) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let result = match action {
            TrayStateAction::ResumeRuntime => state.resume_saved_runtime().await,
            TrayStateAction::StopRuntime => state.stop_local_runtime().await,
            TrayStateAction::StopQuickShare => state.stop_quick_share().await,
            // Keep the operation observed by the menu, even if a newer operation
            // starts before this task runs. AppState rejects stale IDs.
            TrayStateAction::CancelOperation(operation_id) => state.cancel_operation(&operation_id),
        };
        match result {
            Ok(snapshot) => refresh_from_snapshot(&app, &snapshot),
            Err(error) => {
                eprintln!("WebCodex tray action failed: {}", error.code);
                let snapshot = state.get_state();
                refresh_from_snapshot(&app, &snapshot);
                let _ = desktop_shell::navigate(&app, NavigationTarget::Activity);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{
        ChatGptActivitySnapshot, DesktopOperationKind, DesktopOperationSnapshot, Exposure,
        RunnerTopology, RuntimeTopology,
    };

    fn local_snapshot() -> DesktopStateSnapshot {
        let mut snapshot = DesktopStateSnapshot::default();
        snapshot.topology = Some(RuntimeTopology {
            experience: Experience::Full,
            server: ServerTopology::Local,
            runner: RunnerTopology::Local,
            exposure: Exposure::None,
            enrollment: crate::models::Enrollment::ManagedPairing,
        });
        snapshot.openai_tunnel_configured = true;
        snapshot.regular_tunnel_available = true;
        snapshot
    }

    #[test]
    fn background_observation_only_refreshes_existing_idle_persistent_state() {
        let mut snapshot = local_snapshot();
        assert!(!should_refresh_persistent_status(&snapshot));
        snapshot.persistent_environment = Some("existing-environment".into());
        assert!(should_refresh_persistent_status(&snapshot));
        snapshot.current_operation = Some(DesktopOperationSnapshot {
            id: "busy".into(),
            kind: DesktopOperationKind::RuntimeResume,
            phase: DesktopOperationPhase::Running,
            started_at_ms: 1,
            cancellable: true,
        });
        assert!(!should_refresh_persistent_status(&snapshot));
        let shell = desktop_shell::DesktopShellState::default();
        assert!(!shell.needs_background_observation());
        shell.mark_exit_requested();
        assert!(!shell.needs_background_observation());
    }

    #[test]
    fn lightweight_projection_changes_only_ui_action_availability() {
        let snapshot = local_snapshot();
        let normal = TrayProjection::from_snapshot(&snapshot, Some(false), DesktopLocale::EnUs);
        let light = normal.clone().with_lightweight_available(false);
        assert_ne!(normal, light);
        assert!(!light.lightweight_available);
        assert_eq!(light.clone().with_lightweight_available(true), normal);
        assert_eq!(light.runtime_status, normal.runtime_status);
        assert_eq!(light.connection_status, normal.connection_status);
        assert_eq!(light.runtime_action, normal.runtime_action);
        assert_eq!(light.connection_action, normal.connection_action);
    }

    #[test]
    fn changing_language_invalidates_the_tray_cache_without_changing_runtime_actions() {
        let snapshot = local_snapshot();
        let chinese = TrayProjection::from_snapshot(&snapshot, Some(false), DesktopLocale::ZhCn);
        let english = TrayProjection::from_snapshot(&snapshot, Some(false), DesktopLocale::EnUs);
        assert_ne!(chinese, english);
        assert_eq!(chinese.runtime_action, english.runtime_action);
        assert_eq!(chinese.connection_status, english.connection_status);
        assert_eq!(chinese.locale.text("tray.open"), "打开 WebCodex");
        assert_eq!(english.locale.text("tray.open"), "Open WebCodex");
    }

    #[test]
    fn dock_preference_change_invalidates_the_tray_cache() {
        let snapshot = local_snapshot();
        let shown = TrayProjection::from_snapshot(&snapshot, Some(false), DesktopLocale::EnUs);
        let hidden = shown.clone().with_hide_dock_icon(true);
        assert_ne!(shown, hidden);
        assert_eq!(hidden.with_hide_dock_icon(false), shown);
    }

    #[test]
    fn stopped_runtime_projects_resume_action() {
        let mut snapshot = local_snapshot();
        snapshot.readiness.server = ServerReadiness::Stopped;
        snapshot.readiness.runner = RunnerReadiness::Stopped;
        let projection =
            TrayProjection::from_snapshot(&snapshot, Some(false), DesktopLocale::default());
        assert_eq!(projection.runtime_status, RuntimeStatus::Stopped);
        assert_eq!(projection.runtime_action, Some(RuntimeAction::Resume));
    }

    #[test]
    fn ready_runtime_projects_stop_and_connect_actions() {
        let mut snapshot = local_snapshot();
        snapshot.readiness.server = ServerReadiness::Ready;
        snapshot.readiness.runner = RunnerReadiness::Ready;
        snapshot.readiness.runtime_ready = true;
        let projection =
            TrayProjection::from_snapshot(&snapshot, Some(false), DesktopLocale::default());
        assert_eq!(projection.runtime_status, RuntimeStatus::Ready);
        assert_eq!(projection.runtime_action, Some(RuntimeAction::Stop));
        assert_eq!(projection.connection_status, ConnectionStatus::NotConnected);
        assert_eq!(projection.connection_action, Some(ConnectionAction::Manage));
    }

    #[test]
    fn observed_chatgpt_project_use_is_distinct_from_desktop_tunnel_state() {
        let mut snapshot = local_snapshot();
        snapshot.readiness.server = ServerReadiness::Ready;
        snapshot.readiness.runner = RunnerReadiness::Ready;
        snapshot.readiness.runtime_ready = true;
        snapshot.chatgpt_activity = Some(ChatGptActivitySnapshot {
            observed: true,
            last_meaningful_activity_at_ms: Some(1234),
        });
        let projection =
            TrayProjection::from_snapshot(&snapshot, Some(false), DesktopLocale::default());
        assert_eq!(projection.connection_status, ConnectionStatus::ObservedUse);
        assert_eq!(
            projection.connection_action,
            Some(ConnectionAction::Manage),
            "observed use must not pretend Desktop owns a tunnel"
        );
    }

    #[test]
    fn observed_chatgpt_use_wins_over_waiting_tunnel_without_claiming_tunnel_ownership() {
        let mut snapshot = local_snapshot();
        snapshot.readiness.server = ServerReadiness::Ready;
        snapshot.readiness.runner = RunnerReadiness::Ready;
        snapshot.readiness.runtime_ready = true;
        snapshot.connections.running = 2;
        snapshot.chatgpt_activity = Some(ChatGptActivitySnapshot {
            observed: true,
            last_meaningful_activity_at_ms: Some(1234),
        });
        let projection =
            TrayProjection::from_snapshot(&snapshot, Some(false), DesktopLocale::default());
        assert_eq!(projection.connection_status, ConnectionStatus::ObservedUse);
        assert_eq!(projection.connection_action, Some(ConnectionAction::Manage));
    }

    #[test]
    fn unconfigured_tunnel_offers_connections_management_not_implicit_start() {
        let mut snapshot = local_snapshot();
        snapshot.readiness.server = ServerReadiness::Ready;
        snapshot.readiness.runner = RunnerReadiness::Ready;
        snapshot.readiness.runtime_ready = true;
        snapshot.openai_tunnel_configured = false;
        let projection =
            TrayProjection::from_snapshot(&snapshot, Some(false), DesktopLocale::default());
        assert_eq!(projection.connection_status, ConnectionStatus::NotConnected);
        assert_eq!(projection.connection_action, Some(ConnectionAction::Manage));
    }

    #[test]
    fn degraded_runtime_projects_needs_attention() {
        let mut snapshot = local_snapshot();
        snapshot.readiness.server = ServerReadiness::Ready;
        snapshot.readiness.runner = RunnerReadiness::Connecting;
        let projection =
            TrayProjection::from_snapshot(&snapshot, Some(false), DesktopLocale::default());
        assert_eq!(projection.runtime_status, RuntimeStatus::NeedsAttention);
    }

    #[test]
    fn locally_ready_connections_wait_for_chatgpt_and_offer_profile_management() {
        let mut snapshot = local_snapshot();
        snapshot.connections.running = 2;
        snapshot.readiness.ready_for_chatgpt = false;
        let projection =
            TrayProjection::from_snapshot(&snapshot, Some(false), DesktopLocale::default());
        assert_eq!(
            projection.connection_status,
            ConnectionStatus::WaitingForChatGpt
        );
        assert_eq!(projection.connection_action, Some(ConnectionAction::Manage));
    }

    #[test]
    fn active_quick_share_and_cancellable_operation_project_actions() {
        let mut snapshot = local_snapshot();
        snapshot.quick_share = Some(crate::models::QuickShareState {
            provider: "cloudflare".into(),
            project: "/tmp/project".into(),
            mcp_url: None,
            clipboard_state: "copied".into(),
            clipboard_contains: "bearer_credential".into(),
            ready_for_chatgpt: true,
        });
        snapshot.current_operation = Some(DesktopOperationSnapshot {
            id: "operation-a".into(),
            kind: DesktopOperationKind::RuntimeResume,
            phase: DesktopOperationPhase::Running,
            started_at_ms: 1,
            cancellable: true,
        });
        let projection =
            TrayProjection::from_snapshot(&snapshot, Some(false), DesktopLocale::default());
        assert!(projection.stop_quick_share);
        assert_eq!(
            projection.cancel_operation_id.as_deref(),
            Some("operation-a")
        );
        assert!(projection.cancel_operation_enabled);
        assert!(projection.operation_busy);
    }

    #[test]
    fn cancel_menu_preserves_observed_operation_identity() {
        let mut snapshot = local_snapshot();
        snapshot.current_operation = Some(DesktopOperationSnapshot {
            id: "operation-a".into(),
            kind: DesktopOperationKind::RuntimeResume,
            phase: DesktopOperationPhase::Running,
            started_at_ms: 1,
            cancellable: true,
        });
        let first = TrayProjection::from_snapshot(&snapshot, Some(false), DesktopLocale::default());
        let menu_id = format!(
            "{CANCEL_OPERATION_PREFIX}{}",
            first.cancel_operation_id.as_ref().unwrap()
        );
        snapshot.current_operation.as_mut().unwrap().id = "operation-b".into();
        let second =
            TrayProjection::from_snapshot(&snapshot, Some(false), DesktopLocale::default());
        assert_ne!(
            first, second,
            "a new operation must invalidate the menu cache"
        );
        assert_eq!(
            cancel_action_from_menu_id(&menu_id),
            Some(TrayStateAction::CancelOperation("operation-a".into()))
        );
        assert_eq!(cancel_action_from_menu_id(CANCEL_OPERATION_PREFIX), None);
        assert_eq!(cancel_action_from_menu_id(QUIT_ID), None);
    }

    #[test]
    fn autostart_projection_tracks_authoritative_os_observation() {
        let snapshot = local_snapshot();
        assert_eq!(
            TrayProjection::from_snapshot(&snapshot, Some(false), DesktopLocale::default())
                .launch_at_login,
            Some(false)
        );
        assert_eq!(
            TrayProjection::from_snapshot(&snapshot, Some(true), DesktopLocale::default())
                .launch_at_login,
            Some(true)
        );
        assert_eq!(
            TrayProjection::from_snapshot(&snapshot, None, DesktopLocale::default())
                .launch_at_login,
            None
        );
    }
}
