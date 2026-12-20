use crate::error::CoreError;
use crate::os::format_tcp_state;
use crate::process::{build_sysinfo_process_tree, with_refreshed_system, ProcessInfo};
use crate::socket::{dedup_and_sort_sockets, normalize_associated_pids, ListeningSocket, Protocol};
use netstat2::{get_sockets_info, AddressFamilyFlags, ProtocolFlags, ProtocolSocketInfo, TcpState};
use std::path::Path;
use std::process::Command;
use sysinfo::{Pid, ProcessesToUpdate, Users};

pub fn scan_listening_sockets_impl() -> Result<Vec<ListeningSocket>, CoreError> {
    scan_sockets_impl(false)
}

pub fn scan_all_sockets_impl() -> Result<Vec<ListeningSocket>, CoreError> {
    scan_sockets_impl(true)
}

fn scan_sockets_impl(include_all: bool) -> Result<Vec<ListeningSocket>, CoreError> {
    let af_flags = AddressFamilyFlags::IPV4 | AddressFamilyFlags::IPV6;
    let proto_flags = ProtocolFlags::TCP | ProtocolFlags::UDP;

    let sockets = get_sockets_info(af_flags, proto_flags)
        .map_err(|e| CoreError::SocketScan(e.to_string()))?;

    let users = Users::new_with_refreshed_list();
    let container_registry = crate::container::ContainerRegistry::discover();

    with_refreshed_system(|sys| {
        let mut result = Vec::with_capacity(sockets.len());

        for s in sockets {
            let (protocol, local_addr, local_port, state_str) = match s.protocol_socket_info {
                ProtocolSocketInfo::Tcp(tcp) => {
                    if !include_all && tcp.state != TcpState::Listen {
                        continue;
                    }
                    (
                        Protocol::Tcp,
                        tcp.local_addr.to_string(),
                        tcp.local_port,
                        format_tcp_state(tcp.state).to_string(),
                    )
                }
                ProtocolSocketInfo::Udp(udp) => (
                    Protocol::Udp,
                    udp.local_addr.to_string(),
                    udp.local_port,
                    "UNCONN".to_string(),
                ),
            };

            let pids = normalize_associated_pids(&s.associated_pids);
            let pid = pids.first().copied();
            let mut proc_name = None;
            let mut proc_path = None;
            let mut cwd = None;
            let mut user = None;
            let mut is_elevated = false;
            let mut parent_pid = None;
            let mut process_tree = Vec::new();
            let mut memory_bytes = None;
            let mut cpu_usage = None;

            if let Some(p) = pid {
                let sys_pid = Pid::from_u32(p);
                if sys.process(sys_pid).is_none() {
                    sys.refresh_processes(ProcessesToUpdate::Some(&[sys_pid]), true);
                }

                if let Some(process) = sys.process(sys_pid) {
                    proc_name = Some(process.name().to_string_lossy().to_string());
                    proc_path = process.exe().map(|e| e.to_string_lossy().to_string());
                    cwd = process.cwd().map(|c| c.to_string_lossy().to_string());
                    user = process
                        .user_id()
                        .and_then(|u| users.get_user_by_id(u))
                        .map(|u| u.name().to_string());
                    if user.as_deref() == Some("root") {
                        is_elevated = true;
                    }
                    memory_bytes = Some(process.memory());
                    cpu_usage = Some(process.cpu_usage());
                    let (ppid, tree) = build_sysinfo_process_tree(sys, p);
                    parent_pid = ppid;
                    process_tree = tree;
                }

                // Fallback for CWD via lsof if sysinfo couldn't read sandbox path
                if cwd.is_none() {
                    if let Ok(resolved_cwd) = resolve_macos_cwd_via_lsof(p) {
                        cwd = Some(resolved_cwd);
                    }
                }
                if cwd.is_none() && (p as i64 - std::process::id() as i64).abs() <= 5 {
                    cwd = std::env::current_dir()
                        .ok()
                        .map(|c| c.to_string_lossy().to_string());
                }
            }

            let container =
                container_registry.find_for_socket(protocol, &local_addr, local_port, pid);
            if proc_name.is_none() {
                if let Some(ref c) = container {
                    proc_name = Some(c.name.clone());
                    user = Some(c.runtime.to_string());
                }
            }

            result.push(ListeningSocket {
                protocol,
                local_address: local_addr,
                local_port,
                pid,
                pids,
                process_name: proc_name,
                process_path: proc_path,
                cwd,
                user,
                state: state_str,
                is_elevated,
                parent_pid,
                process_tree,
                memory_bytes,
                cpu_usage,
                container,
            });
        }

        dedup_and_sort_sockets(&mut result);
        Ok(result)
    })
}

pub fn resolve_process_info_impl(pid: u32) -> Result<ProcessInfo, CoreError> {
    let users = Users::new_with_refreshed_list();
    let sys_pid = Pid::from_u32(pid);

    with_refreshed_system(|sys| {
        if sys.process(sys_pid).is_none() {
            sys.refresh_processes(ProcessesToUpdate::Some(&[sys_pid]), true);
        }

        let process = sys
            .process(sys_pid)
            .ok_or(CoreError::ProcessNotFound(pid))?;

        let name = process.name().to_string_lossy().to_string();
        let exe_path = process.exe().map(|e| e.to_string_lossy().to_string());
        let mut cwd = process.cwd().map(|c| c.to_string_lossy().to_string());
        if cwd.is_none() {
            if let Ok(resolved_cwd) = resolve_macos_cwd_via_lsof(pid) {
                cwd = Some(resolved_cwd);
            }
        }
        if cwd.is_none() && pid == std::process::id() {
            cwd = std::env::current_dir()
                .ok()
                .map(|c| c.to_string_lossy().to_string());
        }

        let cmdline = process
            .cmd()
            .iter()
            .map(|s| s.to_string_lossy().to_string())
            .collect();

        let user = process
            .user_id()
            .and_then(|u| users.get_user_by_id(u))
            .map(|u| u.name().to_string());

        let memory_bytes = process.memory();
        let cpu_usage = process.cpu_usage();
        let (parent_pid, process_tree) = build_sysinfo_process_tree(sys, pid);

        Ok(ProcessInfo {
            pid,
            name,
            exe_path,
            cmdline,
            cwd,
            user,
            memory_bytes,
            cpu_usage,
            parent_pid,
            process_tree,
        })
    })
}

fn resolve_macos_cwd_via_lsof(pid: u32) -> Result<String, CoreError> {
    let output = Command::new("lsof")
        .args(["-a", "-p", &pid.to_string(), "-d", "cwd", "-Fn"])
        .output()?;

    if output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        for line in stdout.lines() {
            if let Some(path) = line.strip_prefix('n') {
                if !path.is_empty() {
                    return Ok(path.to_string());
                }
            }
        }
    }
    Err(CoreError::Process(format!(
        "Failed to resolve CWD for PID {pid}"
    )))
}

pub fn is_process_running_impl(pid: u32) -> bool {
    let Ok(target_pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    if target_pid <= 0 {
        return false;
    }

    // Query XNU directly with arg=1 (findzomb=1) so unreaped zombie processes
    // are returned with pbi_status == SZOMB and treated as exited instead of
    // falling through to kill(pid, 0) (which returns 0 for zombies).
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let expected_size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: target_pid is verified > 0, and info is a valid writable buffer of expected_size bytes.
    let ret = unsafe {
        libc::proc_pidinfo(
            target_pid,
            libc::PROC_PIDTBSDINFO,
            1,
            info.as_mut_ptr().cast::<libc::c_void>(),
            expected_size,
        )
    };
    if ret == expected_size {
        // SAFETY: proc_pidinfo wrote a full proc_bsdinfo struct into info.
        let info = unsafe { info.assume_init() };
        return info.pbi_status != libc::SZOMB;
    }

    // Fallback to kill(pid, 0) if proc_pidinfo cannot inspect the process (e.g. sandbox/EPERM).
    // SAFETY: target_pid is verified > 0 and <= i32::MAX, and signal 0 sends no signal.
    let kill_ret = unsafe { libc::kill(target_pid, 0) };
    if kill_ret == 0 {
        true
    } else {
        std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
}

pub fn terminate_process_impl(pid: u32, force: bool) -> Result<(), CoreError> {
    crate::killer::validate_pid(pid)?;
    let target_pid = libc::pid_t::try_from(pid).map_err(|_| CoreError::InvalidPid {
        pid,
        reason: format!(
            "PID exceeds maximum valid signed 32-bit process ID ({})",
            i32::MAX
        ),
    })?;
    let sig = if force { libc::SIGKILL } else { libc::SIGTERM };

    // SAFETY: target_pid is validated to be >= 2, <= i32::MAX, and not the current process.
    let ret = unsafe { libc::kill(target_pid, sig) };
    if ret == 0 {
        return Ok(());
    }

    let err = std::io::Error::last_os_error();
    match err.raw_os_error() {
        Some(libc::ESRCH) => Err(CoreError::ProcessNotFound(pid)),
        Some(libc::EPERM) => Err(CoreError::PermissionDenied(pid)),
        Some(libc::EINVAL) => Err(CoreError::InvalidPid {
            pid,
            reason: "OS rejected signal or PID as invalid (EINVAL)".to_string(),
        }),
        _ => Err(CoreError::TerminationFailed {
            pid,
            reason: err.to_string(),
        }),
    }
}

pub fn terminate_with_elevation_impl(pid: u32, force: bool) -> Result<(), CoreError> {
    crate::killer::validate_pid(pid)?;
    let target_pid = libc::pid_t::try_from(pid).map_err(|_| CoreError::InvalidPid {
        pid,
        reason: format!(
            "PID exceeds maximum valid signed 32-bit process ID ({})",
            i32::MAX
        ),
    })?;
    let sig = if force { "-9" } else { "-15" };
    let script =
        format!("do shell script \"kill {sig} {target_pid}\" with administrator privileges");

    let status = Command::new("osascript").args(["-e", &script]).status()?;

    if status.success() {
        Ok(())
    } else {
        Err(CoreError::TerminationFailed {
            pid,
            reason: "macOS administrator authorization cancelled or failed".to_string(),
        })
    }
}

fn map_macos_terminal_app(term: &str) -> &str {
    match term.to_ascii_lowercase().as_str() {
        "iterm" | "iterm2" => "iTerm",
        "ghostty" => "Ghostty",
        "alacritty" => "Alacritty",
        "kitty" => "kitty",
        "wezterm" => "WezTerm",
        "terminal" => "Terminal",
        _ => term,
    }
}

pub fn open_terminal_in_path_impl(
    path: &Path,
    preferred_terminal: Option<&str>,
) -> Result<(), CoreError> {
    let path_str = path
        .to_str()
        .ok_or_else(|| CoreError::ActionFailed("Invalid path string".to_string()))?;

    let mut tried: Vec<String> = Vec::new();
    if let Some(pref) = preferred_terminal
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"))
    {
        let mapped = map_macos_terminal_app(pref);
        if Command::new("open")
            .args(["-a", mapped, path_str])
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
        {
            return Ok(());
        }
        if which::which(pref).is_ok() && Command::new(pref).current_dir(path).spawn().is_ok() {
            return Ok(());
        }
        tried.push(mapped.to_string());
    }

    // Try iTerm2 first if installed, otherwise default macOS Terminal
    for app in ["iTerm", "Ghostty", "Alacritty", "Terminal"] {
        if tried.iter().any(|t| t.eq_ignore_ascii_case(app)) {
            continue;
        }
        if Command::new("open")
            .args(["-a", app, path_str])
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
        {
            return Ok(());
        }
    }

    Err(CoreError::ActionFailed(
        "No supported terminal emulator found".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn test_is_process_running_impl_current_invalid_and_zombie() {
        assert!(is_process_running_impl(std::process::id()));
        assert!(!is_process_running_impl(0));
        assert!(!is_process_running_impl(u32::MAX));

        // Verify an unreaped zombie child is reported as not running.
        let mut child = Command::new("sleep")
            .arg("60")
            .spawn()
            .expect("failed to spawn sleep child");
        let child_pid = child.id();
        assert!(is_process_running_impl(child_pid));

        terminate_process_impl(child_pid, true).expect("SIGKILL should succeed");

        let deadline = Instant::now() + Duration::from_secs(2);
        while is_process_running_impl(child_pid) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(
            !is_process_running_impl(child_pid),
            "unreaped zombie child {child_pid} should be reported as not running"
        );

        let _ = child.wait();
    }
}
