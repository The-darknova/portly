use crate::error::CoreError;
use crate::process::{
    build_process_tree, normalize_parent_pid, with_refreshed_system, ProcessAncestor, ProcessInfo,
};
use crate::socket::{ListeningSocket, Protocol};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::process::Command;
use sysinfo::{Pid, ProcessesToUpdate, System};

pub fn scan_listening_sockets_impl() -> Result<Vec<ListeningSocket>, CoreError> {
    use netstat2::{get_sockets_info, AddressFamilyFlags, ProtocolFlags, ProtocolSocketInfo};

    let af_flags = AddressFamilyFlags::IPV4 | AddressFamilyFlags::IPV6;
    let proto_flags = ProtocolFlags::TCP | ProtocolFlags::UDP;

    let sockets = get_sockets_info(af_flags, proto_flags)
        .map_err(|e| CoreError::SocketScan(e.to_string()))?;

    let uid_map = build_uid_to_username_map();

    with_refreshed_system(|sys| {
        let mut proc_cache: HashMap<u32, Option<ProcessInfo>> = HashMap::new();
        let mut result = Vec::with_capacity(sockets.len());

        for s in sockets {
            let (protocol, local_addr, local_port, state_str) = match s.protocol_socket_info {
                ProtocolSocketInfo::Tcp(tcp) => {
                    let state_str = format!("{:?}", tcp.state);
                    if state_str != "Listen" {
                        continue;
                    }
                    (
                        Protocol::Tcp,
                        tcp.local_addr.to_string(),
                        tcp.local_port,
                        "LISTEN".to_string(),
                    )
                }
                ProtocolSocketInfo::Udp(udp) => (
                    Protocol::Udp,
                    udp.local_addr.to_string(),
                    udp.local_port,
                    "LISTEN".to_string(),
                ),
            };

            let pid = s.associated_pids.first().copied();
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
                let info_opt = proc_cache
                    .entry(p)
                    .or_insert_with(|| resolve_process_with_system(p, sys, &uid_map).ok());

                if let Some(info) = info_opt {
                    proc_name = Some(info.name.clone());
                    proc_path = info.exe_path.clone();
                    cwd = info.cwd.clone();
                    user = info.user.clone();
                    if user.as_deref() == Some("root") {
                        is_elevated = true;
                    }
                    parent_pid = info.parent_pid;
                    process_tree = info.process_tree.clone();
                    memory_bytes = Some(info.memory_bytes);
                    cpu_usage = Some(info.cpu_usage);
                }
            } else {
                // PID could not be inspected due to unprivileged access on root-owned socket
                let (known_name, known_user) = identify_well_known_system_service(local_port);
                proc_name = known_name;
                user = known_user;
                is_elevated = true;
            }

            result.push(ListeningSocket {
                protocol,
                local_address: local_addr,
                local_port,
                pid,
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
            });
        }

        Ok(result)
    })
}

pub fn resolve_process_info_impl(pid: u32) -> Result<ProcessInfo, CoreError> {
    let uid_map = build_uid_to_username_map();
    with_refreshed_system(|sys| resolve_process_with_system(pid, sys, &uid_map))
}

fn resolve_process_with_system(
    pid: u32,
    sys: &mut System,
    uid_map: &HashMap<u32, String>,
) -> Result<ProcessInfo, CoreError> {
    let proc_path = format!("/proc/{pid}");
    if !Path::new(&proc_path).exists() {
        return Err(CoreError::ProcessNotFound(pid));
    }

    let sys_pid = Pid::from_u32(pid);
    if sys.process(sys_pid).is_none() {
        sys.refresh_processes(ProcessesToUpdate::Some(&[sys_pid]), true);
    }

    let name = fs::read_to_string(format!("{proc_path}/comm"))
        .map(|s| s.trim().to_string())
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            sys.process(sys_pid)
                .map(|p| p.name().to_string_lossy().to_string())
        })
        .unwrap_or_else(|| format!("pid-{pid}"));

    let exe_path = fs::read_link(format!("{proc_path}/exe"))
        .ok()
        .map(|p| p.to_string_lossy().to_string());

    let cwd = fs::read_link(format!("{proc_path}/cwd"))
        .ok()
        .map(|p| p.to_string_lossy().to_string());

    let cmdline = fs::read(format!("{proc_path}/cmdline"))
        .ok()
        .map(|bytes| {
            bytes
                .split(|&b| b == 0)
                .filter(|slice| !slice.is_empty())
                .map(|slice| String::from_utf8_lossy(slice).to_string())
                .collect()
        })
        .unwrap_or_default();

    let user = resolve_process_username(pid, uid_map);

    // Resolve memory RSS in bytes from statm, falling back to sysinfo if unavailable
    let statm_memory = fs::read_to_string(format!("{proc_path}/statm"))
        .ok()
        .and_then(|content| {
            let mut parts = content.split_whitespace();
            parts.next(); // total program size
            parts
                .next()
                .and_then(|rss_pages| rss_pages.parse::<u64>().ok())
        })
        .map(|rss| rss * 4096)
        .unwrap_or(0);

    let sys_proc = sys.process(sys_pid);
    let memory_bytes = if statm_memory > 0 {
        statm_memory
    } else {
        sys_proc.map(|p| p.memory()).unwrap_or(0)
    };
    let cpu_usage = sys_proc.map(|p| p.cpu_usage()).unwrap_or(0.0);

    let (parent_pid, process_tree) = resolve_linux_process_tree(pid, sys);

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
}

fn resolve_linux_process_tree(pid: u32, sys: &System) -> (Option<u32>, Vec<ProcessAncestor>) {
    let raw_ppid = read_proc_ppid(pid).or_else(|| {
        sys.process(Pid::from_u32(pid))
            .and_then(|p| p.parent())
            .map(|p| p.as_u32())
    });
    let parent_pid = normalize_parent_pid(pid, raw_ppid);

    let tree = build_process_tree(pid, parent_pid, |curr_pid| {
        if let Some((next_ppid, stat_name)) = read_proc_stat_ppid_and_name(curr_pid) {
            let comm_name = fs::read_to_string(format!("/proc/{curr_pid}/comm"))
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or(stat_name);
            return Some((next_ppid, comm_name));
        }

        let proc_ref = sys.process(Pid::from_u32(curr_pid))?;
        let next_ppid = proc_ref.parent().map(|p| p.as_u32());
        let name = proc_ref.name().to_string_lossy().to_string();
        Some((next_ppid, name))
    });

    (parent_pid, tree)
}

fn read_proc_ppid(pid: u32) -> Option<u32> {
    read_proc_stat_ppid_and_name(pid).and_then(|(ppid, _)| ppid)
}

fn read_proc_stat_ppid_and_name(pid: u32) -> Option<(Option<u32>, String)> {
    let content = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    parse_proc_stat_ppid_and_name(&content)
}

/// Parses `(ppid, comm)` from a Linux `/proc/<pid>/stat` line, safely handling
/// process names that contain spaces or parentheses.
pub(crate) fn parse_proc_stat_ppid_and_name(stat_line: &str) -> Option<(Option<u32>, String)> {
    let lparen = stat_line.find('(')?;
    let rparen = stat_line.rfind(')')?;
    if rparen <= lparen {
        return None;
    }

    let comm = stat_line[lparen + 1..rparen].to_string();
    let mut fields = stat_line[rparen + 1..].split_whitespace();
    let _state = fields.next()?;
    let ppid = fields.next()?.parse::<u32>().ok()?;
    let normalized_ppid = if ppid == 0 { None } else { Some(ppid) };
    Some((normalized_ppid, comm))
}

fn resolve_process_username(pid: u32, uid_map: &HashMap<u32, String>) -> Option<String> {
    let status_path = format!("/proc/{pid}/status");
    let content = fs::read_to_string(status_path).ok()?;
    for line in content.lines() {
        if line.starts_with("Uid:") {
            let mut parts = line.split_whitespace();
            parts.next(); // "Uid:"
            if let Some(uid_str) = parts.next() {
                if let Ok(uid) = uid_str.parse::<u32>() {
                    if uid == 0 {
                        return Some("root".to_string());
                    }
                    return uid_map.get(&uid).cloned();
                }
            }
        }
    }
    None
}

fn build_uid_to_username_map() -> HashMap<u32, String> {
    let mut map = HashMap::new();
    if let Ok(content) = fs::read_to_string("/etc/passwd") {
        for line in content.lines() {
            let fields: Vec<&str> = line.split(':').collect();
            if fields.len() >= 3 {
                let username = fields[0];
                if let Ok(uid) = fields[2].parse::<u32>() {
                    map.insert(uid, username.to_string());
                }
            }
        }
    }
    map
}

fn identify_well_known_system_service(port: u16) -> (Option<String>, Option<String>) {
    match port {
        22 => (Some("sshd".to_string()), Some("root".to_string())),
        53 => (
            Some("systemd-resolved".to_string()),
            Some("systemd-resolve".to_string()),
        ),
        67 | 68 => (
            Some("dhcp-client / networkd".to_string()),
            Some("root".to_string()),
        ),
        80 => (
            Some("httpd / nginx / caddy".to_string()),
            Some("www-data".to_string()),
        ),
        443 => (
            Some("https / web server".to_string()),
            Some("www-data".to_string()),
        ),
        631 => (
            Some("cupsd (Printing)".to_string()),
            Some("root".to_string()),
        ),
        5353 => (
            Some("avahi-daemon (mDNS)".to_string()),
            Some("avahi".to_string()),
        ),
        41641 => (
            Some("tailscaled (Tailscale)".to_string()),
            Some("root".to_string()),
        ),
        _ => (None, Some("root/system".to_string())),
    }
}

/// Extracts the single-character process state from `/proc/<pid>/stat`,
/// safely handling process names containing spaces or parentheses.
pub(crate) fn parse_proc_stat_state(stat_line: &str) -> Option<char> {
    let rparen = stat_line.rfind(')')?;
    stat_line[rparen + 1..]
        .split_whitespace()
        .next()?
        .chars()
        .next()
}

pub fn is_process_running_impl(pid: u32) -> bool {
    let Ok(target_pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    if target_pid <= 0 {
        return false;
    }

    // Check /proc/<pid>/stat first so zombie ('Z') or dead ('X'/'x') processes
    // are treated as exited (their sockets and resources are already released
    // even when their parent has not called waitpid yet).
    if let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) {
        if let Some(state) = parse_proc_stat_state(&stat) {
            return !matches!(state, 'Z' | 'X' | 'x');
        }
    }

    // Fallback to kill(pid, 0) for processes hidden by hidepid or race windows.
    // SAFETY: target_pid is verified > 0 and <= i32::MAX, and signal 0 sends no signal.
    let ret = unsafe { libc::kill(target_pid, 0) };
    if ret == 0 {
        true
    } else {
        std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
}

pub fn terminate_process_impl(pid: u32, force: bool) -> Result<(), CoreError> {
    if pid <= 1 || pid == std::process::id() {
        return Err(CoreError::TerminationFailed {
            pid,
            reason: "refusing to signal protected or current PID".to_string(),
        });
    }
    let target_pid = libc::pid_t::try_from(pid).map_err(|_| CoreError::TerminationFailed {
        pid,
        reason: format!(
            "PID exceeds maximum signed 32-bit process ID ({})",
            i32::MAX
        ),
    })?;
    let sig = if force { libc::SIGKILL } else { libc::SIGTERM };

    // SAFETY: target_pid is validated >= 2, <= i32::MAX, and not the current process.
    let ret = unsafe { libc::kill(target_pid, sig) };
    if ret == 0 {
        return Ok(());
    }

    let err = std::io::Error::last_os_error();
    match err.raw_os_error() {
        Some(libc::ESRCH) => Err(CoreError::ProcessNotFound(pid)),
        Some(libc::EPERM) => Err(CoreError::PermissionDenied(pid)),
        _ => Err(CoreError::TerminationFailed {
            pid,
            reason: err.to_string(),
        }),
    }
}

pub fn terminate_with_elevation_impl(pid: u32, force: bool) -> Result<(), CoreError> {
    if pid <= 1 || pid == std::process::id() {
        return Err(CoreError::TerminationFailed {
            pid,
            reason: "refusing to signal protected or current PID".to_string(),
        });
    }
    let target_pid = libc::pid_t::try_from(pid).map_err(|_| CoreError::TerminationFailed {
        pid,
        reason: format!(
            "PID exceeds maximum signed 32-bit process ID ({})",
            i32::MAX
        ),
    })?;
    let sig = if force { "-9" } else { "-15" };
    let status = Command::new("pkexec")
        .args(["kill", sig, &target_pid.to_string()])
        .status()?;

    if status.success() {
        Ok(())
    } else {
        Err(CoreError::TerminationFailed {
            pid,
            reason: "pkexec failed or cancelled by user".to_string(),
        })
    }
}

pub fn open_terminal_in_path_impl(path: &Path) -> Result<(), CoreError> {
    // Detect installed terminals on Linux: ghostty, alacritty, kitty, foot, gnome-terminal, xterm
    let terminals = [
        "ghostty",
        "alacritty",
        "kitty",
        "foot",
        "gnome-terminal",
        "xterm",
    ];
    for term in terminals {
        if which::which(term).is_ok() {
            let res = match term {
                "ghostty" | "alacritty" | "kitty" | "foot" => {
                    Command::new(term).current_dir(path).spawn()
                }
                "gnome-terminal" => Command::new(term)
                    .arg(format!("--working-directory={}", path.display()))
                    .spawn(),
                _ => Command::new(term).current_dir(path).spawn(),
            };
            if res.is_ok() {
                return Ok(());
            }
        }
    }
    Err(CoreError::ActionFailed(
        "No supported terminal emulator found".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_proc_stat_state_handles_spaces_parens_and_zombie() {
        assert_eq!(parse_proc_stat_state("1234 (node) S 1 1234"), Some('S'));
        assert_eq!(
            parse_proc_stat_state("5678 (Web Content (1)) Z 1 5678"),
            Some('Z')
        );
        assert_eq!(parse_proc_stat_state("9999 (worker) X 1 9999"), Some('X'));
        assert_eq!(parse_proc_stat_state("malformed"), None);
    }

    #[test]
    fn test_is_process_running_impl_current_and_invalid_pids() {
        assert!(is_process_running_impl(std::process::id()));
        assert!(!is_process_running_impl(0));
        assert!(!is_process_running_impl(u32::MAX));
    }
}
