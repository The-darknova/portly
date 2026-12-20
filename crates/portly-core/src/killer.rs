use crate::error::CoreError;
use std::time::{Duration, Instant};

pub const DEFAULT_EXIT_WAIT_TIMEOUT: Duration = Duration::from_secs(2);
const EXIT_POLL_INTERVAL: Duration = Duration::from_millis(50);

fn wait_for_process_exit(pid: u32, force: bool, timeout: Duration) -> Result<(), CoreError> {
    let start = Instant::now();
    loop {
        if !crate::os::is_process_running_impl(pid) {
            return Ok(());
        }

        let elapsed = start.elapsed();
        if elapsed >= timeout {
            return Err(CoreError::StillRunning {
                pid,
                signal: if force { "SIGKILL" } else { "SIGTERM" },
                waited_ms: u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
            });
        }

        let remaining = timeout.saturating_sub(elapsed);
        std::thread::sleep(EXIT_POLL_INTERVAL.min(remaining));
    }
}

/// Validates that a target PID is safe to signal.
///
/// Rejects PID 0 (caller process group on Unix, System Idle Process on Windows),
/// PID 1 (init/system process), the current Portly process PID, and any value
/// greater than `i32::MAX` (which overflows signed `pid_t`, such as `u32::MAX`
/// wrapping to `-1`).
pub fn validate_pid(pid: u32) -> Result<(), CoreError> {
    if pid == 0 {
        return Err(CoreError::InvalidPid {
            pid,
            reason: "PID 0 targets the caller process group and cannot be terminated".to_string(),
        });
    }

    if pid == 1 {
        return Err(CoreError::InvalidPid {
            pid,
            reason: "PID 1 is the system init process and cannot be terminated".to_string(),
        });
    }

    if i32::try_from(pid).is_err() {
        return Err(CoreError::InvalidPid {
            pid,
            reason: format!(
                "PID exceeds maximum valid signed 32-bit process ID ({})",
                i32::MAX
            ),
        });
    }

    if pid == std::process::id() {
        return Err(CoreError::InvalidPid {
            pid,
            reason: "cannot terminate the current Portly process".to_string(),
        });
    }

    Ok(())
}

pub fn terminate_process(pid: u32, force: bool) -> Result<(), CoreError> {
    terminate_process_with_timeout(pid, force, DEFAULT_EXIT_WAIT_TIMEOUT)
}

pub fn terminate_process_with_timeout(
    pid: u32,
    force: bool,
    timeout: Duration,
) -> Result<(), CoreError> {
    validate_pid(pid)?;
    crate::os::terminate_process_impl(pid, force)?;
    wait_for_process_exit(pid, force, timeout)
}

pub fn terminate_with_elevation(pid: u32, force: bool) -> Result<(), CoreError> {
    terminate_with_elevation_with_timeout(pid, force, DEFAULT_EXIT_WAIT_TIMEOUT)
}

pub fn terminate_with_elevation_with_timeout(
    pid: u32,
    force: bool,
    timeout: Duration,
) -> Result<(), CoreError> {
    validate_pid(pid)?;
    crate::os::terminate_with_elevation_impl(pid, force)?;
    wait_for_process_exit(pid, force, timeout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_terminate_process_rejects_protected_and_current_pid() {
        let current_pid = std::process::id();
        assert!(crate::os::is_process_running_impl(current_pid));
        assert!(!crate::os::is_process_running_impl(0));

        for protected_pid in [0, 1, current_pid] {
            let err =
                terminate_process_with_timeout(protected_pid, false, Duration::from_millis(50))
                    .expect_err("protected or current PID must be rejected");
            assert!(
                matches!(err, CoreError::InvalidPid { pid, .. } if pid == protected_pid),
                "expected InvalidPid for PID {protected_pid}, got: {err:?}"
            );

            let elev_err = terminate_with_elevation_with_timeout(
                protected_pid,
                true,
                Duration::from_millis(50),
            )
            .expect_err("elevated termination must also reject protected or current PID");
            assert!(
                matches!(elev_err, CoreError::InvalidPid { pid, .. } if pid == protected_pid),
                "expected InvalidPid for elevated PID {protected_pid}, got: {elev_err:?}"
            );
        }
    }

    #[cfg(unix)]
    fn spawn_sigterm_ignoring_child() -> std::process::Child {
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};

        let mut child = Command::new("sh")
            .args(["-c", "trap '' TERM; echo ready; exec sleep 60"])
            .stdout(Stdio::piped())
            .spawn()
            .expect("failed to spawn SIGTERM-ignoring child");

        let mut ready = String::new();
        BufReader::new(
            child
                .stdout
                .take()
                .expect("child stdout should be captured"),
        )
        .read_line(&mut ready)
        .expect("failed to read ready handshake from child");
        assert_eq!(ready.trim(), "ready");
        child
    }

    #[cfg(unix)]
    #[test]
    fn test_terminate_process_normal_sigterm_exits_and_reaped_pid_is_not_found() {
        use std::process::Command;

        let mut child = Command::new("sleep")
            .arg("60")
            .spawn()
            .expect("failed to spawn sleep child");
        let child_pid = child.id();

        terminate_process_with_timeout(child_pid, false, Duration::from_secs(2))
            .expect("normal child should exit cleanly on SIGTERM");

        let status = child.wait().expect("failed to reap terminated child");
        assert!(!status.success());

        // Signaling an exited/reaped PID must return ProcessNotFound, never PermissionDenied.
        let err = terminate_process_with_timeout(child_pid, false, Duration::from_millis(200))
            .expect_err("reaped PID must return Err");
        assert!(
            matches!(err, CoreError::ProcessNotFound(pid) if pid == child_pid),
            "expected ProcessNotFound({child_pid}), got: {err:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_sigterm_ignoring_process_reports_still_running_then_force_sigkill_succeeds() {
        let mut child = spawn_sigterm_ignoring_child();
        let child_pid = child.id();

        let err = terminate_process_with_timeout(child_pid, false, Duration::from_millis(250))
            .expect_err("SIGTERM-ignoring process must return StillRunning");
        assert!(
            matches!(
                err,
                CoreError::StillRunning {
                    pid,
                    signal: "SIGTERM",
                    waited_ms
                } if pid == child_pid && waited_ms >= 200
            ),
            "expected StillRunning after SIGTERM, got: {err:?}"
        );
        assert!(
            child.try_wait().expect("poll child").is_none(),
            "SIGTERM-ignoring child should still be running"
        );

        // Forced termination (SIGKILL) must succeed and verify exit.
        terminate_process_with_timeout(child_pid, true, Duration::from_secs(2))
            .expect("SIGKILL should terminate SIGTERM-ignoring child");

        let status = child.wait().expect("reap SIGKILLed child");
        assert!(!status.success());
    }

    #[cfg(unix)]
    #[test]
    fn test_nonexistent_pid_returns_process_not_found() {
        // Use a high valid PID unlikely to exist (verified via is_process_running_impl).
        let candidate = (i32::MAX as u32) - 1;
        if !crate::os::is_process_running_impl(candidate) {
            let err = terminate_process_with_timeout(candidate, false, Duration::from_millis(200))
                .expect_err("nonexistent PID must return Err");
            assert!(
                matches!(err, CoreError::ProcessNotFound(pid) if pid == candidate),
                "expected ProcessNotFound({candidate}), got: {err:?}"
            );
        }
    }

    #[test]
    fn test_validate_pid_rejects_dangerous_and_out_of_range_values() {
        let current_pid = std::process::id();
        let invalid_pids = [
            0,
            1,
            current_pid,
            (i32::MAX as u32) + 1,
            u32::MAX - 1,
            u32::MAX,
        ];

        for pid in invalid_pids {
            let err = validate_pid(pid).expect_err(&format!("PID {pid} must be rejected"));
            assert!(
                matches!(err, CoreError::InvalidPid { pid: rejected, .. } if rejected == pid),
                "Expected InvalidPid for {pid}, got: {err:?}"
            );
        }
    }

    #[test]
    fn test_validate_pid_accepts_valid_boundary_pids() {
        let current_pid = std::process::id();
        let candidates = [2, 3, i32::MAX as u32];
        for pid in candidates {
            if pid != current_pid {
                assert!(
                    validate_pid(pid).is_ok(),
                    "Expected PID {pid} to pass validation"
                );
            }
        }
    }

    #[test]
    fn test_terminate_process_rejects_invalid_pids_without_signaling() {
        let current_pid = std::process::id();
        let invalid_pids = [0, 1, current_pid, (i32::MAX as u32) + 1, u32::MAX];

        for pid in invalid_pids {
            for force in [false, true] {
                let err = terminate_process(pid, force).expect_err(&format!(
                    "terminate_process({pid}, {force}) must return Err"
                ));
                assert!(
                    matches!(err, CoreError::InvalidPid { pid: rejected, .. } if rejected == pid),
                    "Expected InvalidPid for terminate_process({pid}, {force}), got: {err:?}"
                );

                let elev_err = terminate_with_elevation(pid, force).expect_err(&format!(
                    "terminate_with_elevation({pid}, {force}) must return Err"
                ));
                assert!(
                    matches!(elev_err, CoreError::InvalidPid { pid: rejected, .. } if rejected == pid),
                    "Expected InvalidPid for terminate_with_elevation({pid}, {force}), got: {elev_err:?}"
                );

                let os_err = crate::os::terminate_process_impl(pid, force).expect_err(&format!(
                    "os::terminate_process_impl({pid}, {force}) must return Err"
                ));
                assert!(
                    matches!(os_err, CoreError::InvalidPid { pid: rejected, .. } if rejected == pid),
                    "Expected InvalidPid for os::terminate_process_impl({pid}, {force}), got: {os_err:?}"
                );

                let os_elev_err = crate::os::terminate_with_elevation_impl(pid, force).expect_err(
                    &format!("os::terminate_with_elevation_impl({pid}, {force}) must return Err"),
                );
                assert!(
                    matches!(os_elev_err, CoreError::InvalidPid { pid: rejected, .. } if rejected == pid),
                    "Expected InvalidPid for os::terminate_with_elevation_impl({pid}, {force}), got: {os_elev_err:?}"
                );
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn test_invalid_pids_do_not_signal_live_child_and_valid_pid_terminates_cleanly() {
        use std::process::Command;

        let mut child = Command::new("sleep")
            .arg("60")
            .spawn()
            .expect("Failed to spawn sleep child process");
        let child_pid = child.id();

        // Attempting invalid PIDs must fail without affecting the live child process.
        for bad_pid in [0, 1, std::process::id(), (i32::MAX as u32) + 1, u32::MAX] {
            assert!(matches!(
                terminate_process(bad_pid, false),
                Err(CoreError::InvalidPid { .. })
            ));
        }

        assert!(
            child
                .try_wait()
                .expect("Failed to poll child status")
                .is_none(),
            "Live child process must remain running after rejected invalid PID calls"
        );

        // Now terminate the valid child process via SIGTERM.
        terminate_process(child_pid, false)
            .expect("terminate_process should succeed for valid child PID");
        let status = child.wait().expect("Failed to wait for terminated child");
        assert!(
            !status.success(),
            "Terminated sleep child should exit with non-success status"
        );

        // After reaping, signaling the exited PID must map ESRCH to ProcessNotFound.
        let post_err = terminate_process(child_pid, false)
            .expect_err("Signaling a reaped PID must fail with ProcessNotFound");
        assert!(
            matches!(post_err, CoreError::ProcessNotFound(pid) if pid == child_pid),
            "Expected ProcessNotFound({child_pid}), got: {post_err:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_force_terminate_valid_child_with_sigkill() {
        use std::os::unix::process::ExitStatusExt;
        use std::process::Command;

        let mut child = Command::new("sleep")
            .arg("60")
            .spawn()
            .expect("Failed to spawn sleep child process");
        let child_pid = child.id();

        terminate_process(child_pid, true)
            .expect("terminate_process(force=true) should succeed for valid child PID");
        let status = child.wait().expect("Failed to wait for SIGKILLed child");
        assert_eq!(
            status.signal(),
            Some(libc::SIGKILL),
            "Expected child to be terminated by SIGKILL"
        );
    }
}
