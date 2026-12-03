use crate::{EnvironmentRecord, SetupDiagnostic, SetupJournal, SetupResultValue};
use fs2::FileExt;
use serde::{de::DeserializeOwned, Serialize};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

const MAX_STATE_BYTES: u64 = 1024 * 1024;

pub fn default_environment_dir() -> SetupResultValue<PathBuf> {
    webcodex_runner_config::paths::default_client_config_base_dir()
        .map(|base| base.join("environment"))
        .map_err(|_| {
            SetupDiagnostic::new(
                "home_unavailable",
                "Could not determine this user's configuration directory",
                "Set an explicit environment directory",
            )
        })
}

#[derive(Clone)]
pub struct EnvironmentStore {
    root: PathBuf,
}
pub struct EnvironmentLock {
    _file: File,
}

impl Drop for EnvironmentLock {
    fn drop(&mut self) {
        // Do not rely only on close-on-drop for the setup fence. Explicitly
        // release the advisory lock so reacquisition has the same semantics on
        // every supported filesystem/OS before the descriptor is closed.
        let _ = fs2::FileExt::unlock(&self._file);
    }
}

impl EnvironmentStore {
    pub fn open(root: PathBuf) -> SetupResultValue<Self> {
        if !root.is_absolute() {
            return Err(SetupDiagnostic::new(
                "state_path",
                "Environment directory must be absolute",
                "Select an absolute path owned by the project user",
            ));
        }
        ensure_private_directory(&root)?;
        Ok(Self { root })
    }
    /// Existing metadata-only access; validates without creating or repairing state.
    pub(crate) fn existing(root: PathBuf) -> SetupResultValue<Self> {
        validate_existing_private_directory(&root)?;
        Ok(Self { root })
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    /// Open a saved environment for observation without creating directories.
    pub fn open_existing(root: PathBuf) -> SetupResultValue<Option<Self>> {
        if !root.is_absolute() {
            return Err(SetupDiagnostic::new(
                "state_path",
                "Environment directory must be absolute",
                "Select an absolute path owned by the project user",
            ));
        }
        let missing = match std::fs::symlink_metadata(&root) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
            Err(_) => return Err(SetupDiagnostic::io()),
            Ok(_) => false,
        };
        for ancestor in root.ancestors() {
            let metadata = match std::fs::symlink_metadata(ancestor) {
                Err(error) if missing && error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => return Err(SetupDiagnostic::io()),
                Ok(metadata) => metadata,
            };
            if is_link(&metadata) || !metadata.is_dir() {
                return Err(SetupDiagnostic::io());
            }
        }
        if missing {
            return Ok(None);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let metadata = std::fs::symlink_metadata(&root).map_err(|_| SetupDiagnostic::io())?;
            if metadata.uid() != unsafe { libc::geteuid() } || metadata.mode() & 0o077 != 0 {
                return Err(SetupDiagnostic::io());
            }
        }
        #[cfg(windows)]
        validate_windows_private(&root)?;
        Ok(Some(Self { root }))
    }
    /// Observe using the setup fence already installed by a mutation. Missing
    /// or unreadable fences fail closed rather than changing the environment.
    pub fn lock_existing(&self) -> SetupResultValue<EnvironmentLock> {
        let file = open_existing_private(&self.root.join("setup.lock"), true)?;
        file.try_lock_exclusive().map_err(|_| {
            SetupDiagnostic::new(
                "setup_busy",
                "Another process owns environment setup",
                "Wait for the existing setup operation to finish",
            )
        })?;
        Ok(EnvironmentLock { _file: file })
    }
    pub fn lock(&self) -> SetupResultValue<EnvironmentLock> {
        let path = self.root.join("setup.lock");
        let file = match open_private(&path, true) {
            Ok(file) => file,
            Err(_) if path.exists() => open_existing_private(&path, true)?,
            Err(error) => return Err(error),
        };
        file.try_lock_exclusive().map_err(|_| {
            SetupDiagnostic::new(
                "setup_busy",
                "Another process owns environment setup",
                "Wait for the existing setup operation to finish",
            )
        })?;
        Ok(EnvironmentLock { _file: file })
    }
    /// A user task may first start before setup commits environment.json.
    #[cfg(windows)]
    pub fn desktop_user_task_environment(&self) -> SetupResultValue<Option<EnvironmentRecord>> {
        match self.load_environment()? {
            Some(record) => Ok(Some(record)),
            None => Ok(self.load_journal()?.map(|journal| journal.environment)),
        }
    }
    /// Non-secret locator for a packaged Windows user task. The Desktop host
    /// must verify that the located Desktop state selects this exact Runner.
    #[cfg(windows)]
    pub fn desktop_data_dir(&self) -> SetupResultValue<Option<PathBuf>> {
        self.read_json("desktop-data-dir.json")
    }
    #[cfg(windows)]
    pub fn save_desktop_data_dir(&self, path: &Path) -> SetupResultValue<()> {
        if self.desktop_data_dir()?.as_deref() != Some(path) {
            self.write_json("desktop-data-dir.json", &path)?;
        }
        Ok(())
    }
    pub fn load_journal(&self) -> SetupResultValue<Option<SetupJournal>> {
        self.read_json("setup.json")
    }
    pub fn save_journal(&self, journal: &SetupJournal) -> SetupResultValue<()> {
        self.write_json("setup.json", journal)
    }
    pub fn load_environment(&self) -> SetupResultValue<Option<EnvironmentRecord>> {
        self.read_json("environment.json")
    }
    pub fn save_environment(&self, record: &EnvironmentRecord) -> SetupResultValue<()> {
        self.write_json("environment.json", record)
    }
    pub(crate) fn read_json<T: DeserializeOwned>(&self, name: &str) -> SetupResultValue<Option<T>> {
        let path = self.root.join(name);
        match std::fs::symlink_metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(SetupDiagnostic::io()),
            Ok(_) => {
                let bytes = read_private(&path)?;
                serde_json::from_slice(&bytes).map(Some).map_err(|_| {
                    SetupDiagnostic::new(
                        "state_invalid",
                        "Saved environment state is invalid",
                        "Restore a valid state backup; do not delete credentials or rerun pairing",
                    )
                })
            }
        }
    }
    pub(crate) fn write_json<T: Serialize>(&self, name: &str, value: &T) -> SetupResultValue<()> {
        let bytes = serde_json::to_vec_pretty(value).map_err(|_| SetupDiagnostic::io())?;
        atomic_private_write(&self.root.join(name), &bytes)
    }
}

pub(crate) fn ensure_private_directory(path: &Path) -> SetupResultValue<()> {
    validate_directory_ancestors(path)?;
    let created = !path.exists();
    if created {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(path).map_err(|_| SetupDiagnostic::io())?;
    }
    #[cfg(windows)]
    if created {
        secure_windows_path(path)?;
    }
    validate_existing_private_directory(path)
}

/// Validate without creating directories, changing ACLs, or opening write handles.
pub(crate) fn validate_directory_ancestors(path: &Path) -> SetupResultValue<()> {
    for parent in path.ancestors() {
        match std::fs::symlink_metadata(parent) {
            Ok(metadata) if is_link(&metadata) || !metadata.is_dir() => {
                return Err(SetupDiagnostic::new(
                    "unsafe_path",
                    "Configuration path contains a link or a non-directory",
                    "Choose a real directory owned by the project user",
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(SetupDiagnostic::io()),
        }
    }
    Ok(())
}

pub(crate) fn validate_existing_private_directory(path: &Path) -> SetupResultValue<()> {
    validate_directory_ancestors(path)?;
    let metadata = std::fs::symlink_metadata(path).map_err(|_| SetupDiagnostic::io())?;
    if !metadata.is_dir() || is_link(&metadata) {
        return Err(SetupDiagnostic::io());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let metadata = std::fs::symlink_metadata(path).map_err(|_| SetupDiagnostic::io())?;
        if metadata.uid() != unsafe { libc::geteuid() } || metadata.mode() & 0o077 != 0 {
            return Err(SetupDiagnostic::new(
                "state_permissions",
                "Environment directory must be private and owned by this user",
                "Correct the directory ownership and permissions before resuming",
            ));
        }
    }
    #[cfg(windows)]
    {
        validate_windows_private(path)?;
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn private_store_still_rejects_symlinked_ancestors() {
        let temp = crate::test_tempdir().unwrap();
        let real = temp.path().join("real");
        ensure_private_directory(&real).unwrap();
        let alias = temp.path().join("alias");
        symlink(&real, &alias).unwrap();
        assert_eq!(
            ensure_private_directory(&alias.join("environment"))
                .unwrap_err()
                .code,
            "unsafe_path"
        );
        assert!(!real.join("environment").exists());
    }
}

pub(crate) fn is_link(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.is_symlink() || metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.is_symlink()
    }
}

fn validate_private_file(file: &File) -> SetupResultValue<()> {
    let metadata = file.metadata().map_err(|_| SetupDiagnostic::io())?;
    if !metadata.is_file() {
        return Err(SetupDiagnostic::io());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.uid() != unsafe { libc::geteuid() }
            || metadata.mode() & 0o077 != 0
            || metadata.nlink() != 1
        {
            return Err(SetupDiagnostic::io());
        }
    }
    Ok(())
}

pub(crate) fn open_existing_private(path: &Path, writable: bool) -> SetupResultValue<File> {
    let metadata = std::fs::symlink_metadata(path).map_err(|_| SetupDiagnostic::io())?;
    if is_link(&metadata) || !metadata.is_file() {
        return Err(SetupDiagnostic::io());
    }
    #[cfg(windows)]
    validate_windows_private(path)?;
    let mut options = OpenOptions::new();
    options.read(true).write(writable);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    let file = options.open(path).map_err(|_| SetupDiagnostic::io())?;
    validate_private_file(&file)?;
    Ok(file)
}

pub(crate) fn open_private(path: &Path, create_new: bool) -> SetupResultValue<File> {
    if !create_new {
        return open_existing_private(path, true);
    }
    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    let file = options.open(path).map_err(|_| SetupDiagnostic::io())?;
    // No credential bytes are written until the restrictive ACL is installed.
    #[cfg(windows)]
    {
        secure_windows_path(path)?;
        validate_windows_private(path)?;
    }
    validate_private_file(&file)?;
    Ok(file)
}

pub(crate) fn read_private(path: &Path) -> SetupResultValue<Vec<u8>> {
    let metadata = std::fs::symlink_metadata(path).map_err(|_| SetupDiagnostic::io())?;
    if !metadata.is_file() || is_link(&metadata) || metadata.len() > MAX_STATE_BYTES {
        return Err(SetupDiagnostic::io());
    }
    let mut file = open_existing_private(path, false)?;
    let mut bytes = Vec::new();
    Read::by_ref(&mut file)
        .take(MAX_STATE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| SetupDiagnostic::io())?;
    if bytes.len() as u64 > MAX_STATE_BYTES {
        return Err(SetupDiagnostic::io());
    }
    Ok(bytes)
}

/// Read an existing legacy configuration or registry source during migration.
/// Rejects symlinks, reparse points, non-regular files, oversize files, foreign
/// owners, and world-writable files while accepting legacy 0644 project registry
/// files and inherited Windows user-profile ACLs before tightening on copy.
pub(crate) fn read_legacy_source(path: &Path) -> SetupResultValue<Vec<u8>> {
    let metadata = std::fs::symlink_metadata(path).map_err(|_| SetupDiagnostic::io())?;
    if !metadata.is_file() || is_link(&metadata) || metadata.len() > MAX_STATE_BYTES {
        return Err(SetupDiagnostic::io());
    }
    #[cfg(windows)]
    {
        let expected = crate::service::current_account()
            .map_err(crate::native::service_error)?
            .identity;
        if windows_path_owner(path)? != expected {
            return Err(SetupDiagnostic::io());
        }
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    let mut file = options.open(path).map_err(|_| SetupDiagnostic::io())?;
    let opened = file.metadata().map_err(|_| SetupDiagnostic::io())?;
    if !opened.is_file() {
        return Err(SetupDiagnostic::io());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if opened.uid() != unsafe { libc::geteuid() }
            || opened.mode() & 0o002 != 0
            || opened.nlink() != 1
        {
            return Err(SetupDiagnostic::io());
        }
    }
    let mut bytes = Vec::new();
    Read::by_ref(&mut file)
        .take(MAX_STATE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| SetupDiagnostic::io())?;
    if bytes.len() as u64 > MAX_STATE_BYTES {
        return Err(SetupDiagnostic::io());
    }
    Ok(bytes)
}

/// Append one generated assignment without replacing the operator's file or
/// its installed service ACL. Until the activation byte is durable even a
/// partial append is just a comment to both the new and the old Server.
pub(crate) fn append_private_env_line(
    path: &Path,
    expected: &[u8],
    line: &str,
) -> SetupResultValue<()> {
    use std::io::{Seek, SeekFrom};
    let (first, tail) = line
        .as_bytes()
        .split_first()
        .ok_or_else(SetupDiagnostic::io)?;
    let separator = usize::from(!expected.ends_with(b"\n"));
    let activation = expected.len() + separator;
    if !first.is_ascii_uppercase()
        || line.contains(['\n', '\r'])
        || activation + line.len() + 1 > MAX_STATE_BYTES as usize
    {
        return Err(SetupDiagnostic::io());
    }
    validate_existing_private_directory(path.parent().ok_or_else(SetupDiagnostic::io)?)?;
    let mut file = open_existing_private(path, true)?;
    let mut current = Vec::new();
    Read::by_ref(&mut file)
        .take(MAX_STATE_BYTES + 1)
        .read_to_end(&mut current)
        .map_err(|_| SetupDiagnostic::io())?;
    if current != expected {
        return Err(SetupDiagnostic::new(
            "server_configuration_changed",
            "The Server configuration changed during setup",
            "Inspect the current configuration before resuming",
        ));
    }
    let mut append = || -> std::io::Result<()> {
        if separator != 0 {
            file.write_all(b"\n")?;
        }
        file.write_all(b"#")?;
        file.write_all(tail)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        file.seek(SeekFrom::Start(activation as u64))?;
        file.write_all(std::slice::from_ref(first))?;
        file.sync_all()
    };
    append().map_err(|_| SetupDiagnostic::io())
}

pub(crate) fn atomic_private_write(path: &Path, bytes: &[u8]) -> SetupResultValue<()> {
    let parent = path.parent().ok_or_else(SetupDiagnostic::io)?;
    ensure_private_directory(parent)?;
    if let Ok(metadata) = std::fs::symlink_metadata(path) {
        if is_link(&metadata) || !metadata.is_file() {
            return Err(SetupDiagnostic::io());
        }
    }
    let temporary = parent.join(format!(".setup-{}", uuid::Uuid::new_v4().simple()));
    let mut file = open_private(&temporary, true)?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|_| SetupDiagnostic::io())?;
    drop(file);
    #[cfg(not(windows))]
    std::fs::rename(&temporary, path).map_err(|_| SetupDiagnostic::io())?;
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{
            MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        };
        let source: Vec<u16> = temporary.as_os_str().encode_wide().chain(Some(0)).collect();
        let target: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        if unsafe {
            MoveFileExW(
                source.as_ptr(),
                target.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        } == 0
        {
            return Err(SetupDiagnostic::io());
        }
    }
    #[cfg(unix)]
    File::open(parent)
        .and_then(|file| file.sync_all())
        .map_err(|_| SetupDiagnostic::io())?;
    Ok(())
}

#[cfg(windows)]
pub(crate) fn secure_windows_path(path: &Path) -> SetupResultValue<()> {
    // The native ACL implementation is shared with service identity validation.
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SetNamedSecurityInfoW,
    };
    use windows_sys::Win32::Security::{
        GetSecurityDescriptorDacl, GetSecurityDescriptorOwner, DACL_SECURITY_INFORMATION,
        OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION,
    };
    let sid = crate::service::current_account()
        .map_err(crate::native::service_error)?
        .identity;
    // Current-user installations may live below an administrator-owned folder
    // with an inherited Modify ACL but no WRITE_OWNER grant. Resetting an
    // already-correct owner along with the DACL fails with ACCESS_DENIED (5),
    // whereas setting only the protected DACL succeeds. Never skip the DACL.
    let owner_is_current = windows_path_owner(path)? == sid;
    let sddl: Vec<u16> = format!("O:{sid}D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;{sid})\0")
        .encode_utf16()
        .collect();
    let mut descriptor = std::ptr::null_mut();
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            1,
            &mut descriptor,
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(SetupDiagnostic::io());
    }
    let mut dacl = std::ptr::null_mut();
    let mut owner = std::ptr::null_mut();
    let mut present = 0;
    let mut defaulted = 0;
    let ok = unsafe {
        GetSecurityDescriptorDacl(descriptor, &mut present, &mut dacl, &mut defaulted) != 0
            && GetSecurityDescriptorOwner(descriptor, &mut owner, &mut defaulted) != 0
    };
    let mut name: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let result = if ok {
        unsafe {
            SetNamedSecurityInfoW(
                name.as_mut_ptr(),
                1,
                DACL_SECURITY_INFORMATION
                    | PROTECTED_DACL_SECURITY_INFORMATION
                    | if owner_is_current {
                        0
                    } else {
                        OWNER_SECURITY_INFORMATION
                    },
                if owner_is_current {
                    std::ptr::null_mut()
                } else {
                    owner
                },
                std::ptr::null_mut(),
                dacl,
                std::ptr::null_mut(),
            )
        }
    } else {
        1
    };
    unsafe {
        windows_sys::Win32::Foundation::LocalFree(descriptor);
    }
    if result == 0 {
        Ok(())
    } else {
        Err(SetupDiagnostic::io())
    }
}

#[cfg(windows)]
fn validate_windows_private(path: &Path) -> SetupResultValue<()> {
    crate::runtime_entry::validate_windows_env_acl(path).map_err(|_| SetupDiagnostic::io())?;
    let expected = crate::service::current_account()
        .map_err(crate::native::service_error)?
        .identity;
    if windows_path_owner(path)? != expected {
        return Err(SetupDiagnostic::io());
    }
    Ok(())
}

#[cfg(windows)]
pub(crate) fn windows_path_owner(path: &Path) -> SetupResultValue<String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, GetNamedSecurityInfoW, SE_FILE_OBJECT,
    };
    use windows_sys::Win32::Security::OWNER_SECURITY_INFORMATION;
    let name: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut owner = std::ptr::null_mut();
    let mut descriptor = std::ptr::null_mut();
    let status = unsafe {
        GetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != 0 || owner.is_null() {
        return Err(SetupDiagnostic::io());
    }
    let mut text = std::ptr::null_mut();
    let valid = unsafe { ConvertSidToStringSidW(owner, &mut text) } != 0;
    let value = if valid {
        let mut length = 0;
        unsafe {
            while *text.add(length) != 0 {
                length += 1;
            }
        }
        Some(String::from_utf16_lossy(unsafe {
            std::slice::from_raw_parts(text, length)
        }))
    } else {
        None
    };
    unsafe {
        if !text.is_null() {
            LocalFree(text.cast());
        }
        LocalFree(descriptor);
    }
    value.ok_or_else(SetupDiagnostic::io)
}
