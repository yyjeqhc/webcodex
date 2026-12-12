use super::*;
use std::os::windows::io::AsHandle;
use std::process::Stdio;
use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent};

#[test]
fn saturated_startup_rejects_before_create_process_and_releases_on_error() {
    // Exercise a full Runner inventory independently of the backend limit.
    // A smaller cap rejected valid Jobs during concurrent CreateProcess calls.
    let mut held: Vec<_> = (0..64)
        .map(|_| reserve_spawn(&SPAWN_SLOTS).unwrap())
        .collect();
    let mut command = Command::new("webcodex-nonexistent-startup-test.exe");
    assert_eq!(
        ManagedChild::spawn_background(&mut command)
            .unwrap_err()
            .kind(),
        io::ErrorKind::WouldBlock
    );
    held.pop();
    for _ in 0..2 {
        assert_eq!(
            ManagedChild::spawn(&mut command).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }
}

#[test]
fn unconfirmed_cleanup_holds_capacity_until_exit_is_observed() {
    // A manual-reset event models the waitable process handle without
    // depending on OS scheduling or inducing a real termination failure.
    // SAFETY: default security, unnamed event, initially nonsignaled.
    let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
    assert!(!event.is_null());
    // SAFETY: transfer the freshly created event exactly once.
    let slots = [Mutex::new(Some(unsafe {
        OwnedHandle::from_raw_handle(event)
    }))];
    for _ in 0..512 {
        assert_eq!(
            reserve_spawn(&slots).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
    }
    // SAFETY: the slot still owns the event and no other thread can access it.
    assert_ne!(unsafe { SetEvent(event) }, 0);
    assert!(reserve_spawn(&slots).unwrap().is_none());
}

#[test]
#[ignore = "real suspended Windows processes"]
fn failed_start_kills_both_unassigned_and_assigned_children() {
    for assigned in [false, true] {
        let job = JobObject::create().unwrap();
        job.set_limits(false).unwrap();
        let child = Command::new(std::env::current_exe().unwrap())
            .arg("--list")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_SUSPENDED)
            .spawn()
            .unwrap();
        let observer = child.as_handle().try_clone_to_owned();
        let mut slot = None;
        let error = if assigned {
            job.assign(child.as_raw_handle()).err()
        } else {
            None
        };
        let error = cleanup_failed_spawn(
            child,
            job,
            error.unwrap_or_else(|| io::Error::other("injected failure")),
            &mut slot,
        );
        assert_eq!(error.to_string(), "injected failure");
        assert!(slot.is_none());
        assert!(process_exited(&observer.unwrap(), 0).unwrap());
    }
}
