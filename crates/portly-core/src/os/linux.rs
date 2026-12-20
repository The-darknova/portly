use crate::error::CoreError;
use crate::os::format_tcp_state;
use crate::process::{
    build_process_tree, normalize_parent_pid, with_refreshed_system, ProcessAncestor, ProcessInfo,
};
use crate::socket::{ListeningSocket, Protocol};
use std::collections::HashMap;
use std::fs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::Path;
use std::process::Command;
use sysinfo::{Pid, ProcessesToUpdate, System};

#[derive(Debug, Default)]
pub(crate) struct ProcNetUdpSnapshot {
    pub unconnected: HashMap<(IpAddr, u16), usize>,
    pub connected: HashMap<(IpAddr, u16), usize>,
}

fn parse_proc_hex_endpoint(token: &str, is_v6: bool) -> Option<(IpAddr, u16)> {
    let (addr_hex, port_hex) = token.split_once(':')?;
    let port = u16::from_str_radix(port_hex, 16).ok()?;

    if !is_v6 {
        if addr_hex.len() != 8 {
            return None;
        }
        let word = u32::from_str_radix(addr_hex, 16).ok()?;
        return Some((IpAddr::V4(Ipv4Addr::from(word.to_ne_bytes())), port));
    }

    if addr_hex.len() != 32 {
        return None;
    }
    let mut octets = [0u8; 16];
    for idx in 0..4 {
        let chunk_str = addr_hex.get(idx * 8..(idx + 1) * 8)?;
        let word = u32::from_str_radix(chunk_str, 16).ok()?;
        octets[idx * 4..(idx + 1) * 4].copy_from_slice(&word.to_ne_bytes());
    }
    Some((IpAddr::V6(Ipv6Addr::from(octets)), port))
}

/// Parses `/proc/net/udp` or `/proc/net/udp6` rows into unconnected (`st == 07`
/// with unspecified remote `0.0.0.0:0` or `[::]:0`) and connected (`st == 01`
/// or non-zero remote) endpoint counts.
pub(crate) fn parse_proc_net_udp_table(
    content: &str,
    is_v6: bool,
    snapshot: &mut ProcNetUdpSnapshot,
) {
    for line in content.lines().skip(1) {
        let mut fields = line.split_whitespace();
        let Some(slot) = fields.next() else {
            continue;
        };
        if !slot.ends_with(':') {
            continue;
        }
        let (Some(local_tok), Some(remote_tok), Some(state_hex)) =
            (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };

        let Some((local_ip, local_port)) = parse_proc_hex_endpoint(local_tok, is_v6) else {
            continue;
        };
        let Some((remote_ip, remote_port)) = parse_proc_hex_endpoint(remote_tok, is_v6) else {
            continue;
        };
        let Ok(state) = u8::from_str_radix(state_hex, 16) else {
            continue;
        };

        if state == 0x07 && remote_ip.is_unspecified() && remote_port == 0 {
            *snapshot
                .unconnected
                .entry((local_ip, local_port))
                .or_insert(0) += 1;
        } else {
            *snapshot
                .connected
                .entry((local_ip, local_port))
                .or_insert(0) += 1;
        }
    }
}

fn load_proc_net_udp_snapshot() -> Option<ProcNetUdpSnapshot> {
    let mut snapshot = ProcNetUdpSnapshot::default();
    let mut read_any = false;

    if let Ok(udp4) = fs::read_to_string("/proc/net/udp") {
        parse_proc_net_udp_table(&udp4, false, &mut snapshot);
        read_any = true;
    }
    if let Ok(udp6) = fs::read_to_string("/proc/net/udp6") {
        parse_proc_net_udp_table(&udp6, true, &mut snapshot);
        read_any = true;
    }

    read_any.then_some(snapshot)
}

fn take_endpoint_count(map: &mut HashMap<(IpAddr, u16), usize>, key: (IpAddr, u16)) -> bool {
    if let Some(count) = map.get_mut(&key) {
        if *count > 0 {
            *count -= 1;
            return true;
        }
    }
    false
}

pub fn scan_listening_sockets_impl() -> Result<Vec<ListeningSocket>, CoreError> {
    scan_sockets_impl(false)
}

pub fn scan_all_sockets_impl() -> Result<Vec<ListeningSocket>, CoreError> {
    scan_sockets_impl(true)
}

fn scan_sockets_impl(include_all: bool) -> Result<Vec<ListeningSocket>, CoreError> {
    use netstat2::{
        get_sockets_info, AddressFamilyFlags, ProtocolFlags, ProtocolSocketInfo, TcpState,
    };

    let af_flags = AddressFamilyFlags::IPV4 | AddressFamilyFlags::IPV6;
    let proto_flags = ProtocolFlags::TCP | ProtocolFlags::UDP;

    let sockets = get_sockets_info(af_flags, proto_flags)
        .map_err(|e| CoreError::SocketScan(e.to_string()))?;

    let mut udp_snapshot = load_proc_net_udp_snapshot();
    let uid_map = build_uid_to_username_map();

    with_refreshed_system(|sys| {
        let mut proc_cache: HashMap<u32, Option<ProcessInfo>> = HashMap::new();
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
                ProtocolSocketInfo::Udp(udp) => {
                    let key = (udp.local_addr, udp.local_port);
                    let udp_state = if let Some(ref mut snap) = udp_snapshot {
                        if take_endpoint_count(&mut snap.unconnected, key) {
                            "UNCONN"
                        } else if include_all && take_endpoint_count(&mut snap.connected, key) {
                            "ESTAB"
                        } else {
                            continue;
                        }
                    } else {
                        "UNCONN"
                    };

                    (
                        Protocol::Udp,
                        udp.local_addr.to_string(),
                        udp.local_port,
                        udp_state.to_string(),
                    )
                }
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

pub fn terminate_process_impl(pid: u32, force: bool) -> Result<(), CoreError> {
    let sig = if force { "-9" } else { "-15" };
    let status = Command::new("kill")
        .args([sig, &pid.to_string()])
        .status()?;

    if status.success() {
        Ok(())
    } else {
        Err(CoreError::PermissionDenied(pid))
    }
}

pub fn terminate_with_elevation_impl(pid: u32, force: bool) -> Result<(), CoreError> {
    let sig = if force { "-9" } else { "-15" };
    let status = Command::new("pkexec")
        .args(["kill", sig, &pid.to_string()])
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
    use std::net::UdpSocket;

    #[test]
    fn test_parse_proc_net_udp_table_filters_connected_and_keeps_unconnected() {
        let udp4_sample = "\
  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode ref pointer drops
   1: 0100007F:14E9 00000000:0000 07 00000000:00000000 00:00000000 00000000  1000        0 1001 2 0000000000000000 0
   2: 0100007F:E9AF 0100007F:0009 01 00000000:00000000 00:00000000 00000000  1000        0 1002 2 0000000000000000 0
";
        let udp6_sample = "\
  sl  local_address                         remote_address                        st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode ref pointer drops
   1: 00000000000000000000000001000000:14E9 00000000000000000000000000000000:0000 07 00000000:00000000 00:00000000 00000000  1000        0 2001 2 0000000000000000 0
   2: 00000000000000000000000001000000:EA00 00000000000000000000000001000000:0009 01 00000000:00000000 00:00000000 00000000  1000        0 2002 2 0000000000000000 0
";

        let mut snap = ProcNetUdpSnapshot::default();
        parse_proc_net_udp_table(udp4_sample, false, &mut snap);
        parse_proc_net_udp_table(udp6_sample, true, &mut snap);

        let bound_v4 = (IpAddr::V4(Ipv4Addr::LOCALHOST), 0x14E9);
        let conn_v4 = (IpAddr::V4(Ipv4Addr::LOCALHOST), 0xE9AF);
        let bound_v6 = (IpAddr::V6(Ipv6Addr::LOCALHOST), 0x14E9);
        let conn_v6 = (IpAddr::V6(Ipv6Addr::LOCALHOST), 0xEA00);

        assert_eq!(snap.unconnected.get(&bound_v4), Some(&1));
        assert!(!snap.unconnected.contains_key(&conn_v4));
        assert_eq!(snap.connected.get(&conn_v4), Some(&1));

        assert_eq!(snap.unconnected.get(&bound_v6), Some(&1));
        assert!(!snap.unconnected.contains_key(&conn_v6));
        assert_eq!(snap.connected.get(&conn_v6), Some(&1));
    }

    #[test]
    fn test_live_udp_scanner_excludes_connected_client_and_marks_bound_unconn() {
        let server = UdpSocket::bind("127.0.0.1:0").expect("bind UDP server");
        let server_port = server.local_addr().unwrap().port();

        let client = UdpSocket::bind("127.0.0.1:0").expect("bind UDP client");
        client
            .connect(("127.0.0.1", server_port))
            .expect("connect UDP client to server");
        let client_port = client.local_addr().unwrap().port();

        let listening = scan_listening_sockets_impl().expect("scan listening sockets");
        let found_server = listening
            .iter()
            .find(|s| s.protocol == Protocol::Udp && s.local_port == server_port);
        assert!(
            found_server.is_some(),
            "bound UDP server on port {server_port} should be listed"
        );
        assert_eq!(
            found_server.unwrap().state,
            "UNCONN",
            "bound UDP server must report UNCONN instead of LISTEN"
        );

        let found_client_in_listening = listening
            .iter()
            .find(|s| s.protocol == Protocol::Udp && s.local_port == client_port);
        assert!(
            found_client_in_listening.is_none(),
            "connected UDP client on port {client_port} must NOT appear in listening scan: {found_client_in_listening:?}"
        );

        let all_sockets = scan_all_sockets_impl().expect("scan all sockets");
        let found_client_in_all = all_sockets
            .iter()
            .find(|s| s.protocol == Protocol::Udp && s.local_port == client_port);
        assert!(
            found_client_in_all.is_some(),
            "connected UDP client on port {client_port} should appear in scan_all_sockets_impl"
        );
        assert_eq!(found_client_in_all.unwrap().state, "ESTAB");

        drop(client);
        drop(server);
    }
}
