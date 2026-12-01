//! A scheduled task has its own logon environment. Locate the Desktop that
//! selected this Runner before opening its private provider store.
use super::*;
use crate::mcp_providers::{clear_inherited_mcp_env, McpProviderStore};
use std::process::Command;
use webcodex_environment::service::{Component, ServiceScope};
use webcodex_environment::{unified_update, EnvironmentRecord, EnvironmentStore};

pub fn run_desktop_user_task(args: &[String]) -> Result<i32, Box<dyn std::error::Error>> {
    webcodex_environment::service::run_desktop_user_task(args, prepare_command)
}

fn selects_runner(
    config: &StoredDesktopConfig,
    store: &EnvironmentStore,
    record: &EnvironmentRecord,
) -> bool {
    record.request.local_runner()
        && config.persistent_environment.as_deref() == Some(&record.environment_id)
        && config.runtime.as_ref().is_some_and(|runtime| {
            runtime.runner_client_id.is_some()
                && runtime.runner_client_id == record.runner_client_id
                && runtime.server_url == record.request.server_url
                && runtime.runner_config.as_ref().is_some_and(|path| {
                    webcodex_runner_config::paths::paths_equal(
                        path,
                        &store.root().join("runner.toml"),
                    )
                })
        })
}

impl DesktopCore {
    pub(super) async fn bind_user_task_desktop(
        &mut self,
        store: &EnvironmentStore,
    ) -> DesktopResult<()> {
        if self.config.persistent_environment.is_none() {
            return Ok(());
        }
        let changed = || {
            DesktopError::new(
                "environment_changed",
                "The saved Desktop and Environment no longer select the same Runner",
                "Refresh the Environment and retry the Runner start.",
            )
        };
        let _lock = store.lock().map_err(environment::desktop_error)?;
        webcodex_environment::ensure_upgrade_idle_under_lock(store)
            .map_err(environment::desktop_error)?;
        let record = store
            .desktop_user_task_environment()
            .map_err(environment::desktop_error)?
            .ok_or_else(changed)?;
        if record.request.service_scope != ServiceScope::User {
            return Ok(());
        }
        if !selects_runner(&self.config, store, &record) {
            return Err(changed());
        }
        match read_stored_config(&self.config_path)? {
            StoredConfigFile::Valid { config, .. } if selects_runner(&config, store, &record) => {}
            // Desktop can adopt a CLI-created Environment in memory on startup.
            // Persist that selection before the separate task host needs it.
            StoredConfigFile::Missing => self.save_config().await?,
            StoredConfigFile::Valid { config, .. } if config.persistent_environment.is_none() => {
                self.save_config().await?
            }
            _ => return Err(changed()),
        }
        store
            .save_desktop_data_dir(&self.data_dir)
            .map_err(environment::desktop_error)
    }
}

fn prepare_command(
    component: Component,
    store: &EnvironmentStore,
    record: &EnvironmentRecord,
    command: &mut Command,
) -> Result<(), Box<dyn std::error::Error>> {
    if component == Component::Runner {
        let read_desktop = |root: PathBuf| {
            read_stored_config(&root.join(DESKTOP_STATE_FILE)).map(|state| (root, state))
        };
        let desktop = match store.desktop_data_dir()? {
            Some(path) => {
                let dir = unified_update::desktop_data_dir::resolve_with_override(path, None)
                    .map_err(|_| crate::mcp_providers::invalid())?;
                Some(read_desktop(dir.effective)?)
            }
            // An older task can predate the locator. Discovery is optional
            // until the saved Desktop state identifies this Runner.
            None => unified_update::default_desktop_data_dir()
                .ok()
                .and_then(|root| read_desktop(root).ok()),
        };
        if let Some((root, StoredConfigFile::Valid { config, .. })) = desktop {
            if selects_runner(&config, store, record) {
                McpProviderStore::load(&root).apply_to_command(command)?;
                return Ok(());
            }
        }
    }
    clear_inherited_mcp_env(command);
    Ok(())
}

#[cfg(test)]
mod tests;
