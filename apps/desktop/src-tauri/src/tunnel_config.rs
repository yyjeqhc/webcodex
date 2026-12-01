//! Persistent desired connection profiles. Secret-bearing types are deliberately
//! neither Debug nor public Serialize; only the dedicated safe projection leaves here.
use crate::connection_id::TunnelProfileId;
use crate::error::{DesktopError, DesktopResult};
use crate::models::{OpenAiTunnelConfigSnapshot, TunnelConfigSource};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;
use std::process::Command;

const MAX_CONFIG_BYTES: u64 = 2 * 1024 * 1024;
const MAX_PROFILES: usize = 128;
const SCHEMA_VERSION: u32 = 2;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Credentials {
    tunnel_id: String,
    api_key: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TunnelProfile {
    id: TunnelProfileId,
    name: String,
    // None is allowed only for the reserved legacy environment profile.
    credentials: Option<Credentials>,
    enabled: bool,
    autostart: bool,
    revision: u64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredProfiles {
    schema_version: u32,
    profiles: Vec<TunnelProfile>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TunnelProfileConfigSnapshot {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub oauth_dynamic_registration_enabled: bool,
    #[serde(default)]
    pub provider: webcodex_environment::TunnelProvider,
    #[serde(default)]
    pub configuration_id: Option<String>,
    pub id: String,
    pub name: String,
    pub tunnel_id: Option<String>,
    pub credential_present: bool,
    pub enabled: bool,
    pub autostart: bool,
    pub revision: u64,
    pub source: TunnelConfigSource,
    pub host_mode: webcodex_environment::TunnelHostMode,
    pub server_restart_required: bool,
}

#[derive(Clone)]
pub struct TunnelConfig {
    stored: StoredProfiles,
    invalid: bool,
    original: Option<Vec<u8>>,
}

impl Default for TunnelConfig {
    fn default() -> Self {
        Self {
            stored: StoredProfiles {
                schema_version: SCHEMA_VERSION,
                profiles: Vec::new(),
            },
            invalid: false,
            original: None,
        }
    }
}

// Write-only IPC input. A blank API key retains that exact profile's credential.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TunnelProfileRequest {
    pub expected_target: Option<webcodex_environment::CloudflareProfileTarget>,
    pub oauth_dynamic_registration_enabled: Option<bool>,
    #[serde(default)]
    pub provider: webcodex_environment::TunnelProvider,
    #[serde(default)]
    pub cloudflare_token: Option<String>,
    pub id: Option<String>,
    pub name: String,
    pub tunnel_id: String,
    pub api_key: Option<String>,
    pub autostart: bool,
    #[serde(default)]
    pub host_mode: webcodex_environment::TunnelHostMode,
    pub expected_revision: Option<u64>,
}

// First-run/Quick Share legacy default controls; never select an arbitrary profile.
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum TunnelConfigRequest {
    Save {
        #[serde(rename = "tunnelId")]
        tunnel_id: String,
        #[serde(rename = "apiKey")]
        api_key: Option<String>,
    },
    UseEnvironment,
}

impl TunnelConfig {
    /// Resolve the exact saved profile for a native service handoff. The
    /// returned secrets are transient and are never included in a snapshot.
    pub(crate) fn credentials_for(
        &self,
        id: TunnelProfileId,
    ) -> DesktopResult<webcodex_environment::TunnelCredentials> {
        if self.invalid {
            return Err(invalid());
        }
        let profile = self
            .stored
            .profiles
            .iter()
            .find(|profile| profile.id == id)
            .ok_or_else(missing)?;
        let credentials = match &profile.credentials {
            Some(pair) => pair.clone(),
            None if id == TunnelProfileId::DEFAULT => Credentials {
                tunnel_id: std::env::var("CONTROL_PLANE_TUNNEL_ID")
                    .unwrap_or_default()
                    .trim()
                    .to_owned(),
                api_key: std::env::var("CONTROL_PLANE_API_KEY")
                    .unwrap_or_default()
                    .trim()
                    .to_owned(),
            },
            None => return Err(invalid()),
        };
        validate_pair(&credentials.tunnel_id, &credentials.api_key)?;
        Ok(webcodex_environment::TunnelCredentials {
            tunnel_id: webcodex_environment::Secret::new(credentials.tunnel_id),
            api_key: webcodex_environment::Secret::new(credentials.api_key),
        })
    }

    pub fn load(path: &Path, legacy_autostart: bool) -> Self {
        Self::load_with_writer(path, legacy_autostart, |path, bytes, original| {
            write_guarded(path, bytes, original)
        })
    }

    fn load_with_writer<F>(path: &Path, legacy_autostart: bool, writer: F) -> Self
    where
        F: FnOnce(&Path, &[u8], Option<&[u8]>) -> DesktopResult<()>,
    {
        let original = match read_bytes(path) {
            Ok(value) => value,
            Err(_) => {
                return Self {
                    invalid: true,
                    ..Self::default()
                }
            }
        };
        let mut config = Self {
            original: original.clone(),
            ..Self::default()
        };
        let decoded = (|| -> DesktopResult<(StoredProfiles, bool)> {
            let Some(bytes) = original.as_deref() else {
                return Ok((
                    StoredProfiles {
                        schema_version: SCHEMA_VERSION,
                        profiles: vec![legacy_profile(None, legacy_autostart)],
                    },
                    false,
                ));
            };
            let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| invalid())?;
            if value.get("schema_version").is_some() {
                let stored: StoredProfiles =
                    serde_json::from_value(value).map_err(|_| invalid())?;
                validate_store(&stored)?;
                return Ok((stored, false));
            }
            let credentials: Option<Credentials> =
                serde_json::from_value(value).map_err(|_| invalid())?;
            if let Some(pair) = &credentials {
                validate_pair(&pair.tunnel_id, &pair.api_key)?;
            }
            Ok((
                StoredProfiles {
                    schema_version: SCHEMA_VERSION,
                    profiles: vec![legacy_profile(credentials, legacy_autostart)],
                },
                true,
            ))
        })();
        match decoded {
            Ok((stored, migrate)) => {
                if migrate {
                    let encoded = match encode(&stored) {
                        Ok(bytes) => bytes,
                        Err(_) => {
                            config.invalid = true;
                            return config;
                        }
                    };
                    if writer(path, &encoded, original.as_deref()).is_err() {
                        // Never fall back to a different environment identity after a failed migration.
                        config.invalid = true;
                        return config;
                    }
                    config.original = Some(encoded);
                }
                config.stored = stored;
            }
            Err(_) => config.invalid = true,
        }
        config
    }

    pub fn profiles(&self) -> Vec<TunnelProfileConfigSnapshot> {
        if self.invalid {
            return Vec::new();
        }
        self.stored
            .profiles
            .iter()
            .filter_map(|profile| {
                let safe = profile_credentials_snapshot(profile);
                if profile.credentials.is_none() && !safe.tunnel_id_present && !safe.api_key_present
                {
                    return None;
                }
                Some(TunnelProfileConfigSnapshot {
                    oauth_dynamic_registration_enabled: false,
                    provider: webcodex_environment::TunnelProvider::Openai,
                    configuration_id: None,
                    id: profile.id.to_string(),
                    name: profile.name.clone(),
                    tunnel_id: safe.effective_tunnel_id,
                    credential_present: safe.api_key_present,
                    enabled: profile.enabled,
                    autostart: profile.autostart,
                    revision: profile.revision,
                    source: safe.source,
                    host_mode: webcodex_environment::TunnelHostMode::Standalone,
                    server_restart_required: false,
                })
            })
            .collect()
    }

    pub fn snapshot(&self) -> OpenAiTunnelConfigSnapshot {
        if self.invalid {
            return unavailable_snapshot(TunnelConfigSource::Invalid);
        }
        match self
            .stored
            .profiles
            .iter()
            .find(|p| p.id == TunnelProfileId::DEFAULT)
        {
            Some(profile) => profile_credentials_snapshot(profile),
            None => unavailable_snapshot(TunnelConfigSource::File),
        }
    }

    pub fn same_launch_as(&self, other: &Self, id: TunnelProfileId) -> bool {
        match (
            self.stored.profiles.iter().find(|p| p.id == id),
            other.stored.profiles.iter().find(|p| p.id == id),
        ) {
            (Some(a), Some(b)) => a.credentials == b.credentials,
            _ => false,
        }
    }

    pub fn is_invalid(&self) -> bool {
        self.invalid
    }

    pub fn update_profile(
        &mut self,
        path: &Path,
        request: TunnelProfileRequest,
    ) -> DesktopResult<TunnelProfileId> {
        if request.provider != webcodex_environment::TunnelProvider::Openai
            || request.cloudflare_token.is_some()
            || request.expected_target.is_some()
            || request.oauth_dynamic_registration_enabled.is_some()
        {
            return Err(DesktopError::new(
                "cloudflare_environment_required",
                "Cloudflare needs a persistent local Environment",
                "Use Runtime setup or repair to adopt the existing local Server first.",
            ));
        }
        if self.invalid {
            return Err(invalid());
        }
        if request.host_mode != webcodex_environment::TunnelHostMode::Standalone {
            return Err(DesktopError::new(
                "tunnel_host_unsupported",
                "Server-owned profiles require a persistent Environment",
                "Configure a persistent local Server or choose a separate Tunnel service.",
            ));
        }
        let requested_id = request.id.as_deref();
        let id = match requested_id {
            Some(value) => TunnelProfileId::try_from(value.to_owned()).map_err(|_| invalid())?,
            None => TunnelProfileId::new(),
        };
        let previous = self.stored.profiles.iter().find(|p| p.id == id);
        if requested_id.is_some() && previous.is_none() && id != TunnelProfileId::DEFAULT {
            return Err(missing());
        }
        if let Some(expected) = request.expected_revision {
            if previous.map(|p| p.revision) != Some(expected) {
                return Err(stale());
            }
        }
        let name = request.name.trim().to_string();
        validate_name(&name)?;
        let tunnel_id = request.tunnel_id.trim().to_string();
        let api_key = request
            .api_key
            .filter(|value| !value.trim().is_empty())
            .map(|value| value.trim().to_string())
            .or_else(|| {
                previous
                    .and_then(|p| p.credentials.as_ref())
                    .map(|p| p.api_key.clone())
            })
            .or_else(|| {
                previous
                    .filter(|p| p.id == TunnelProfileId::DEFAULT && p.credentials.is_none())
                    .and_then(|_| std::env::var("CONTROL_PLANE_API_KEY").ok())
            })
            .ok_or_else(invalid)?;
        validate_pair(&tunnel_id, &api_key)?;
        if self
            .profiles()
            .iter()
            .any(|p| p.id != id.to_string() && p.tunnel_id.as_deref() == Some(tunnel_id.as_str()))
        {
            return Err(DesktopError::new(
                "tunnel_profile_duplicate",
                "This Tunnel ID is already assigned to a connection",
                "Use the independent Tunnel ID issued for this account.",
            ));
        }
        let next = TunnelProfile {
            id,
            name,
            credentials: Some(Credentials { tunnel_id, api_key }),
            enabled: previous.map(|p| p.enabled).unwrap_or(true),
            autostart: request.autostart,
            revision: next_revision(previous.map(|p| p.revision))?,
        };
        let mut stored = self.stored.clone();
        match stored.profiles.iter().position(|p| p.id == id) {
            Some(index) => stored.profiles[index] = next,
            None => stored.profiles.push(next),
        }
        self.persist(path, stored)?;
        Ok(id)
    }

    /// First-run's explicit Connect action also remembers its startup intent.
    pub fn enable_default_onboarding(&mut self, path: &Path) -> DesktopResult<()> {
        if self.invalid {
            return Err(invalid());
        }
        let mut next = self.stored.clone();
        let profile = next
            .profiles
            .iter_mut()
            .find(|p| p.id == TunnelProfileId::DEFAULT)
            .ok_or_else(missing)?;
        if profile.enabled && profile.autostart {
            return Ok(());
        }
        profile.enabled = true;
        profile.autostart = true;
        profile.revision = next_revision(Some(profile.revision))?;
        self.persist(path, next)
    }

    pub fn set_enabled(
        &mut self,
        path: &Path,
        id: TunnelProfileId,
        enabled: bool,
    ) -> DesktopResult<()> {
        if self.invalid {
            return Err(invalid());
        }
        let mut next = self.stored.clone();
        let profile = next
            .profiles
            .iter_mut()
            .find(|p| p.id == id)
            .ok_or_else(missing)?;
        if profile.enabled == enabled {
            return Ok(());
        }
        profile.enabled = enabled;
        profile.revision = next_revision(Some(profile.revision))?;
        self.persist(path, next)
    }

    pub fn remove(&mut self, path: &Path, id: TunnelProfileId) -> DesktopResult<()> {
        if self.invalid {
            return Err(invalid());
        }
        let mut next = self.stored.clone();
        let index = next
            .profiles
            .iter()
            .position(|p| p.id == id)
            .ok_or_else(missing)?;
        next.profiles.remove(index);
        // An explicit empty collection is authoritative: deleting default cannot revive env fallback.
        self.persist(path, next)
    }

    pub fn update(&mut self, path: &Path, request: TunnelConfigRequest) -> DesktopResult<()> {
        match request {
            TunnelConfigRequest::Save { tunnel_id, api_key } => {
                let existing = self
                    .stored
                    .profiles
                    .iter()
                    .find(|p| p.id == TunnelProfileId::DEFAULT);
                let name = existing
                    .map(|p| p.name.clone())
                    .unwrap_or_else(|| "ChatGPT".into());
                let autostart = existing.map(|p| p.autostart).unwrap_or(true);
                self.update_profile(
                    path,
                    TunnelProfileRequest {
                        expected_target: None,
                        oauth_dynamic_registration_enabled: None,
                        provider: webcodex_environment::TunnelProvider::Openai,
                        cloudflare_token: None,
                        id: Some(TunnelProfileId::DEFAULT.to_string()),
                        name,
                        tunnel_id,
                        api_key,
                        autostart,
                        host_mode: webcodex_environment::TunnelHostMode::Standalone,
                        expected_revision: None,
                    },
                )?;
                Ok(())
            }
            TunnelConfigRequest::UseEnvironment => {
                if self.invalid {
                    return Err(invalid());
                }
                let mut next = self.stored.clone();
                let index = next
                    .profiles
                    .iter()
                    .position(|p| p.id == TunnelProfileId::DEFAULT);
                let mut profile = legacy_profile(None, true);
                if let Some(index) = index {
                    profile.name = next.profiles[index].name.clone();
                    profile.enabled = next.profiles[index].enabled;
                    profile.autostart = next.profiles[index].autostart;
                    profile.revision = next_revision(Some(next.profiles[index].revision))?;
                    next.profiles[index] = profile;
                } else {
                    next.profiles.push(profile);
                }
                self.persist(path, next)
            }
        }
    }

    /// A persistent Environment owns its Tunnel catalog. A historical Desktop
    /// file is therefore read only as an identity conflict fence: matching
    /// profile/Tunnel identities are accepted, missing or different identities
    /// fail closed, and extra Environment profiles (including CLI-created readable
    /// IDs) are allowed. API keys are deliberately not compared here: after the
    /// authority transfer they may rotate only in EnvironmentStore, while this
    /// historical file remains untouched and must never become a second authority.
    pub(crate) fn ensure_persistent_catalog_compatible(
        &self,
        store: &webcodex_environment::EnvironmentStore,
    ) -> DesktopResult<()> {
        if self.invalid {
            return Err(persistent_catalog_conflict());
        }
        if self.original.is_none() {
            return Ok(());
        }
        let snapshots = webcodex_environment::tunnel_profile_snapshots(store)
            .map_err(|_| persistent_catalog_conflict())?;
        self.ensure_observed_catalog_compatible(snapshots.iter())
    }

    pub(crate) fn ensure_observed_catalog_compatible<'a>(
        &self,
        snapshots: impl Iterator<Item = &'a webcodex_environment::TunnelProfileSnapshot> + Clone,
    ) -> DesktopResult<()> {
        if self.invalid {
            return Err(persistent_catalog_conflict());
        }
        if self.original.is_none() {
            return Ok(());
        }
        for profile in &self.stored.profiles {
            let tunnel_id = match &profile.credentials {
                Some(pair) => Some(pair.tunnel_id.clone()),
                None if profile.id == TunnelProfileId::DEFAULT => {
                    std::env::var("CONTROL_PLANE_TUNNEL_ID")
                        .ok()
                        .map(|value| value.trim().to_owned())
                        .filter(|value| valid_id(value))
                }
                None => None,
            };
            let Some(tunnel_id) = tunnel_id else {
                continue;
            };
            let id = profile.id.to_string();
            let Some(snapshot) = snapshots
                .clone()
                .find(|candidate| candidate.profile_id == id)
            else {
                return Err(persistent_catalog_conflict());
            };
            if snapshot.tunnel_id != tunnel_id {
                return Err(persistent_catalog_conflict());
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn persisted_file_present(&self) -> bool {
        self.original.is_some()
    }

    pub fn apply_to_command(&self, command: &mut Command) -> DesktopResult<()> {
        self.apply_profile_to_command(TunnelProfileId::DEFAULT, command)
    }

    pub fn apply_profile_to_command(
        &self,
        id: TunnelProfileId,
        command: &mut Command,
    ) -> DesktopResult<()> {
        if self.invalid {
            return Err(invalid());
        }
        let profile = self
            .stored
            .profiles
            .iter()
            .find(|p| p.id == id)
            .ok_or_else(missing)?;
        let credentials = match &profile.credentials {
            Some(pair) => pair.clone(),
            None if id == TunnelProfileId::DEFAULT => Credentials {
                tunnel_id: std::env::var("CONTROL_PLANE_TUNNEL_ID")
                    .unwrap_or_default()
                    .trim()
                    .to_string(),
                api_key: std::env::var("CONTROL_PLANE_API_KEY")
                    .unwrap_or_default()
                    .trim()
                    .to_string(),
            },
            None => return Err(invalid()),
        };
        validate_pair(&credentials.tunnel_id, &credentials.api_key)?;
        if self.profiles().iter().any(|p| {
            p.id != id.to_string() && p.tunnel_id.as_deref() == Some(&credentials.tunnel_id)
        }) {
            return Err(invalid());
        }
        command
            .env("CONTROL_PLANE_TUNNEL_ID", credentials.tunnel_id)
            .env("CONTROL_PLANE_API_KEY", credentials.api_key)
            .env("WEBCODEX_TUNNEL_PROFILE_ID", id.to_string());
        Ok(())
    }

    fn persist(&mut self, path: &Path, stored: StoredProfiles) -> DesktopResult<()> {
        validate_store(&stored)?;
        let bytes = encode(&stored)?;
        write_guarded(path, &bytes, self.original.as_deref())?;
        self.stored = stored;
        self.original = Some(bytes);
        self.invalid = false;
        Ok(())
    }
}

fn legacy_profile(credentials: Option<Credentials>, autostart: bool) -> TunnelProfile {
    TunnelProfile {
        id: TunnelProfileId::DEFAULT,
        name: "ChatGPT".into(),
        credentials,
        enabled: autostart,
        autostart,
        revision: 1,
    }
}

fn profile_credentials_snapshot(profile: &TunnelProfile) -> OpenAiTunnelConfigSnapshot {
    match &profile.credentials {
        Some(pair) => OpenAiTunnelConfigSnapshot {
            tunnel_id_present: true,
            api_key_present: true,
            source: TunnelConfigSource::File,
            saved_tunnel_id: Some(pair.tunnel_id.clone()),
            effective_tunnel_id: Some(pair.tunnel_id.clone()),
        },
        None => environment_snapshot(),
    }
}

pub fn environment_snapshot() -> OpenAiTunnelConfigSnapshot {
    let id = std::env::var("CONTROL_PLANE_TUNNEL_ID")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| valid_id(s));
    let key_present = std::env::var("CONTROL_PLANE_API_KEY")
        .ok()
        .is_some_and(|s| valid_key(s.trim()));
    OpenAiTunnelConfigSnapshot {
        tunnel_id_present: id.is_some(),
        api_key_present: key_present,
        source: TunnelConfigSource::Environment,
        saved_tunnel_id: None,
        effective_tunnel_id: id,
    }
}

fn unavailable_snapshot(source: TunnelConfigSource) -> OpenAiTunnelConfigSnapshot {
    OpenAiTunnelConfigSnapshot {
        tunnel_id_present: false,
        api_key_present: false,
        source,
        saved_tunnel_id: None,
        effective_tunnel_id: None,
    }
}

fn validate_store(stored: &StoredProfiles) -> DesktopResult<()> {
    if stored.schema_version != SCHEMA_VERSION || stored.profiles.len() > MAX_PROFILES {
        return Err(invalid());
    }
    let mut ids = HashSet::new();
    let mut tunnels = HashSet::new();
    for profile in &stored.profiles {
        if !ids.insert(profile.id) || profile.revision == 0 {
            return Err(invalid());
        }
        validate_name(&profile.name)?;
        if let Some(pair) = &profile.credentials {
            validate_pair(&pair.tunnel_id, &pair.api_key)?;
            if !tunnels.insert(&pair.tunnel_id) {
                return Err(invalid());
            }
        } else if profile.id != TunnelProfileId::DEFAULT {
            return Err(invalid());
        }
    }
    Ok(())
}
fn validate_name(name: &str) -> DesktopResult<()> {
    if name.is_empty() || name.len() > 160 || name.chars().any(char::is_control) {
        Err(invalid())
    } else {
        Ok(())
    }
}
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}
fn valid_key(key: &str) -> bool {
    !key.is_empty() && key.len() <= 8192 && key.bytes().all(|b| b.is_ascii_graphic())
}
fn validate_pair(id: &str, key: &str) -> DesktopResult<()> {
    if valid_id(id) && valid_key(key) {
        Ok(())
    } else {
        Err(invalid())
    }
}
fn next_revision(previous: Option<u64>) -> DesktopResult<u64> {
    previous.unwrap_or(0).checked_add(1).ok_or_else(invalid)
}
fn encode(stored: &StoredProfiles) -> DesktopResult<Vec<u8>> {
    let bytes = serde_json::to_vec(stored).map_err(|_| invalid())?;
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err(invalid());
    }
    Ok(bytes)
}
fn read_bytes(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(value) => value,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if !metadata.file_type().is_file() || metadata.len() > MAX_CONFIG_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_CONFIG_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Some(bytes))
}
fn write_guarded(path: &Path, bytes: &[u8], expected: Option<&[u8]>) -> DesktopResult<()> {
    crate::state::write_atomic_file_with_hook(path, bytes, |_| {
        if read_bytes(path)?.as_deref() != expected {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        Ok(())
    })
    .map_err(|_| {
        DesktopError::new(
            "tunnel_config_unavailable",
            "Connection settings could not be saved",
            "Refresh Desktop and retry after checking private configuration access.",
        )
    })
}
fn invalid() -> DesktopError {
    DesktopError::new("tunnel_config_invalid", "Connection settings are invalid or unavailable", "Check the connection name, Tunnel ID and credential. Invalid saved files are never replaced implicitly.")
}
fn persistent_catalog_conflict() -> DesktopError {
    DesktopError::new(
        "tunnel_catalog_conflict",
        "Desktop and the persistent Environment contain conflicting Tunnel profiles",
        "Inspect both catalogs and reconcile the exact owner and credential manually. No profile was overwritten or deleted.",
    )
}
fn missing() -> DesktopError {
    DesktopError::new(
        "tunnel_profile_missing",
        "This connection no longer exists",
        "Refresh the connection list.",
    )
}
fn stale() -> DesktopError {
    DesktopError::new(
        "tunnel_profile_changed",
        "This connection changed while being edited",
        "Refresh the connection before saving again.",
    )
}

#[cfg(test)]
mod tests;
