//! Process identity shared by embedded restart and explicit tunnel recovery.
/// Darwin process birth time in microseconds. Missing or incomplete BSD
/// information is never evidence that an owner has exited.
#[cfg(target_os = "macos")]
pub fn macos_process_start(pid: u32) -> Option<u64> {
    let native = i32::try_from(pid).ok().filter(|v| *v > 0)?;
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let size = std::mem::size_of_val(&info) as libc::c_int;
    // SAFETY: the buffer is sized and aligned for PROC_PIDTBSDINFO.
    let bytes = unsafe {
        libc::proc_pidinfo(
            native,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if bytes != size {
        return None;
    }
    // SAFETY: Darwin returned the entire requested structure.
    let info = unsafe { info.assume_init() };
    if info.pbi_pid != pid || info.pbi_start_tvsec == 0 || info.pbi_start_tvusec >= 1_000_000 {
        return None;
    }
    info.pbi_start_tvsec
        .checked_mul(1_000_000)?
        .checked_add(info.pbi_start_tvusec)
}

#[cfg(unix)]
pub fn unix_owner_absent(pid: u32, started: Option<u64>) -> bool {
    let Ok(native) = i32::try_from(pid) else {
        return false;
    };
    if native <= 0 {
        return false;
    }
    // Signal zero probes existence only. EPERM and other errors are inconclusive.
    if unsafe { libc::kill(native, 0) } == -1 {
        return std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
    }
    #[cfg(target_os = "macos")]
    return started
        .filter(|v| *v != 0)
        .zip(macos_process_start(pid))
        .is_some_and(|(old, now)| old != now);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = started;
        false
    }
}

/// A boot session is shared by every process on this host until reboot.
#[cfg(target_os = "macos")]
pub fn macos_boot_session() -> Option<uuid::Uuid> {
    let mut bytes = [0u8; 37];
    let mut len = bytes.len();
    // SAFETY: read-only query with a bounded output buffer and its exact size.
    let rc = unsafe {
        libc::sysctlbyname(
            c"kern.bootsessionuuid".as_ptr(),
            bytes.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 || len != bytes.len() || bytes[36] != 0 {
        return None;
    }
    uuid::Uuid::try_parse_ascii(&bytes[..36])
        .ok()
        .filter(|id| !id.is_nil())
}
