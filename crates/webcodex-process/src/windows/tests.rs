use super::*;
use std::os::windows::io::AsHandle;
use std::process::Stdio;
use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent};

#[test]
fn saturated_startup_rejects_before_create_process_and_releases_on_error() {
    let mut held: Vec<_> = (0..MAX_SUSPENDED_SPAWNS)
        .map(|_| STARTUPS.reserve().unwrap())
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
    let gate = StartupGate::new();
    let event = unsafe { OwnedHandle::from_raw_handle(event) };
    for _ in 0..MAX_SUSPENDED_SPAWNS {
        let mut permit = gate.reserve().unwrap();
        permit.pending_exit = Some(event.try_clone().unwrap());
    }
    for _ in 0..512 {
        assert_eq!(
            gate.reserve().err().unwrap().kind(),
            io::ErrorKind::WouldBlock
        );
    }
    // SAFETY: the original event handle is still open.
    assert_ne!(unsafe { SetEvent(event.as_raw_handle()) }, 0);
    assert!(gate.reserve().is_ok());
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

#[test]
fn admitted_burst_waits_for_startup_capacity_before_creating_more_children() {
    let gate = StartupGate::new();
    let mut held: Vec<_> = (0..MAX_SUSPENDED_SPAWNS)
        .map(|_| gate.reserve().unwrap())
        .collect();
    std::thread::scope(|scope| {
        let waiter = scope.spawn(|| gate.reserve().unwrap());
        let start = Instant::now();
        while gate.state.lock().unwrap().waiting == 0 {
            assert!(start.elapsed() < STARTUP_WAIT);
            std::thread::yield_now();
        }
        held.pop();
        let _permit = waiter.join().unwrap();
        let state = gate.state.lock().unwrap();
        assert_eq!(state.launching, MAX_SUSPENDED_SPAWNS);
        assert_eq!(state.waiting, 0);
    });
}
