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
            let is_elevated = false;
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
                    if cwd.is_none() && p == std::process::id() {
                        cwd = std::env::current_dir()
                            .ok()
                            .map(|c| c.to_string_lossy().to_string());
                    }
                    user = process
                        .user_id()
                        .and_then(|u| users.get_user_by_id(u))
                        .map(|u| u.name().to_string());
                    memory_bytes = Some(process.memory());
                    cpu_usage = Some(process.cpu_usage());
                    let (ppid, tree) = build_sysinfo_process_tree(sys, p);
                    parent_pid = ppid;
                    process_tree = tree;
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

pub fn is_process_running_impl(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }

    let mut sys = sysinfo::System::new();
    let sys_pid = Pid::from_u32(pid);
    sys.refresh_processes(ProcessesToUpdate::Some(&[sys_pid]), true);
    matches!(
        sys.process(sys_pid),
        Some(process)
            if !matches!(
                process.status(),
                sysinfo::ProcessStatus::Zombie | sysinfo::ProcessStatus::Dead
            )
    )
}

pub fn terminate_process_impl(pid: u32, force: bool) -> Result<(), CoreError> {
    crate::killer::validate_pid(pid)?;
    let mut cmd = Command::new("taskkill");
    cmd.args(["/PID", &pid.to_string()]);
    if force {
        cmd.arg("/F");
    }

    let output = cmd.output()?;
    if output.status.success() {
        return Ok(());
    }

    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let lower = combined.to_lowercase();
    if output.status.code() == Some(128) || lower.contains("not found") {
        Err(CoreError::ProcessNotFound(pid))
    } else if lower.contains("access is denied") || lower.contains("denied") {
        Err(CoreError::PermissionDenied(pid))
    } else {
        Err(CoreError::TerminationFailed {
            pid,
            reason: combined.trim().to_string(),
        })
    }
}

pub fn terminate_with_elevation_impl(pid: u32, force: bool) -> Result<(), CoreError> {
    crate::killer::validate_pid(pid)?;
    let flag = if force { "/F " } else { "" };
    let args = format!("{flag}/PID {pid}");
    let ps_cmd = format!("Start-Process taskkill -ArgumentList '{args}' -Verb RunAs -Wait");

    let status = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &ps_cmd])
        .status()?;

    if status.success() {
        Ok(())
    } else {
        Err(CoreError::TerminationFailed {
            pid,
            reason: "Windows UAC elevation cancelled or failed".to_string(),
        })
    }
}

fn spawn_windows_terminal(term: &str, path: &Path, path_str: &str) -> bool {
    let escaped_ps = path_str.replace('\'', "''");
    match term.to_ascii_lowercase().as_str() {
        "wt" | "wt.exe" => Command::new("wt.exe")
            .args(["-d", path_str])
            .spawn()
            .is_ok(),
        "powershell" | "powershell.exe" => Command::new("powershell.exe")
            .args([
                "-NoExit",
                "-Command",
                &format!("Set-Location -LiteralPath '{escaped_ps}'"),
            ])
            .spawn()
            .is_ok(),
        "pwsh" | "pwsh.exe" => Command::new("pwsh.exe")
            .args([
                "-NoExit",
                "-Command",
                &format!("Set-Location -LiteralPath '{escaped_ps}'"),
            ])
            .spawn()
            .is_ok(),
        "cmd" | "cmd.exe" => Command::new("cmd.exe")
            .args(["/K", &format!("cd /d \"{path_str}\"")])
            .spawn()
            .is_ok(),
        _ => which::which(term).is_ok() && Command::new(term).current_dir(path).spawn().is_ok(),
    }
}

pub fn open_terminal_in_path_impl(
    path: &Path,
    preferred_terminal: Option<&str>,
) -> Result<(), CoreError> {
    let path_str = path
        .to_str()
        .ok_or_else(|| CoreError::ActionFailed("Invalid path string".to_string()))?;

    if let Some(pref) = preferred_terminal
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"))
    {
        if spawn_windows_terminal(pref, path, path_str) {
            return Ok(());
        }
    }

    for fallback in ["wt.exe", "powershell.exe", "cmd.exe"] {
        if spawn_windows_terminal(fallback, path, path_str) {
            return Ok(());
        }
    }

    Err(CoreError::ActionFailed(
        "No supported terminal emulator found".to_string(),
    ))
}
