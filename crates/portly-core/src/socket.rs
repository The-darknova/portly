use crate::container::ContainerInfo;
use crate::process::ProcessAncestor;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// Well-known HTTP/HTTPS and web development server ports.
pub const WEB_PORTS: &[u16] = &[
    80, 443, 3000, 3001, 3002, 3003, 4000, 4173, 4200, 4321, 5000, 5001, 5173, 5174, 6006, 8000,
    8008, 8080, 8081, 8443, 8888, 9000,
];

/// Returns true if `port` is a standard HTTP/HTTPS or web development server port.
pub fn is_web_port(port: u16) -> bool {
    WEB_PORTS.contains(&port)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    Tcp,
    Udp,
}

/// Normalizes a slice of associated PIDs by removing zero entries, sorting
/// ascending (deterministic lowest/master PID first), and deduplicating.
pub fn normalize_associated_pids(raw_pids: &[u32]) -> Vec<u32> {
    let mut pids: Vec<u32> = raw_pids.iter().copied().filter(|&p| p != 0).collect();
    pids.sort_unstable();
    pids.dedup();
    pids
}

/// Deduplicates identical `(protocol, local_address, local_port, state, pids)` rows
/// and sorts sockets deterministically by `(local_port, protocol, local_address, state, pid, pids)`.
pub fn dedup_and_sort_sockets(sockets: &mut Vec<ListeningSocket>) {
    sockets.sort_by(|a, b| {
        a.local_port
            .cmp(&b.local_port)
            .then_with(|| a.protocol.cmp(&b.protocol))
            .then_with(|| a.local_address.cmp(&b.local_address))
            .then_with(|| a.state.cmp(&b.state))
            .then_with(|| a.pid.cmp(&b.pid))
            .then_with(|| a.pids.cmp(&b.pids))
    });
    sockets.dedup_by(|a, b| {
        a.protocol == b.protocol
            && a.local_address == b.local_address
            && a.local_port == b.local_port
            && a.state == b.state
            && a.pid == b.pid
            && a.pids == b.pids
    });
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListeningSocket {
    pub protocol: Protocol,
    pub local_address: String,
    pub local_port: u16,
    pub pid: Option<u32>,
    #[serde(default)]
    pub pids: Vec<u32>,
    pub process_name: Option<String>,
    pub process_path: Option<String>,
    pub cwd: Option<String>,
    pub user: Option<String>,
    pub state: String,
    pub is_elevated: bool,
    pub parent_pid: Option<u32>,
    pub process_tree: Vec<ProcessAncestor>,
    pub memory_bytes: Option<u64>,
    pub cpu_usage: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<ContainerInfo>,
}

impl ListeningSocket {
    /// Returns all distinct owning PIDs for this socket in deterministic ascending order,
    /// falling back to `self.pid` if `self.pids` is empty.
    pub fn all_pids(&self) -> Vec<u32> {
        let mut combined = self.pids.clone();
        if let Some(primary) = self.pid {
            combined.push(primary);
        }
        normalize_associated_pids(&combined)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PortConflict {
    pub port: u16,
    pub protocol: Protocol,
    pub sockets: Vec<ListeningSocket>,
    pub distinct_pids: Vec<u32>,
    pub has_address_collision: bool,
}

/// Detects port conflicts: multiple distinct PIDs on competing sockets bound to the
/// same port (such as `SO_REUSEPORT` or overlapping wildcard `0.0.0.0` / `::` and
/// specific interface binds). A single shared listening socket FD inherited across
/// forked workers is not flagged as a conflict.
pub fn detect_port_conflicts(sockets: &[ListeningSocket]) -> Vec<PortConflict> {
    let mut groups: HashMap<(Protocol, u16), Vec<ListeningSocket>> = HashMap::new();
    for s in sockets {
        groups
            .entry((s.protocol, s.local_port))
            .or_default()
            .push(s.clone());
    }

    let mut conflicts = Vec::new();
    for ((protocol, port), sock_list) in groups {
        if sock_list.len() > 1 {
            let pids: HashSet<u32> = sock_list.iter().flat_map(|s| s.all_pids()).collect();
            let addrs: HashSet<&str> = sock_list.iter().map(|s| s.local_address.as_str()).collect();
            let has_wildcard = addrs.contains("0.0.0.0") || addrs.contains("::");
            let has_specific = addrs.iter().any(|&a| a != "0.0.0.0" && a != "::");

            if pids.len() > 1 || (has_wildcard && has_specific) {
                let mut distinct_pids: Vec<u32> = pids.into_iter().collect();
                distinct_pids.sort_unstable();

                conflicts.push(PortConflict {
                    port,
                    protocol,
                    sockets: sock_list,
                    distinct_pids,
                    has_address_collision: has_wildcard && has_specific,
                });
            }
        }
    }

    conflicts.sort_by_key(|c| c.port);
    conflicts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_socket(addr: &str, port: u16, raw_pids: &[u32]) -> ListeningSocket {
        let pids = normalize_associated_pids(raw_pids);
        let pid = pids.first().copied();
        ListeningSocket {
            protocol: Protocol::Tcp,
            local_address: addr.to_string(),
            local_port: port,
            pid,
            pids,
            process_name: Some("worker".to_string()),
            process_path: None,
            cwd: None,
            user: None,
            state: "LISTEN".to_string(),
            is_elevated: false,
            parent_pid: None,
            process_tree: Vec::new(),
            memory_bytes: None,
            cpu_usage: None,
            container: None,
        }
    }

    #[test]
    fn test_normalize_associated_pids_sorts_dedups_and_picks_deterministic_primary() {
        let pids = normalize_associated_pids(&[9961, 9958, 9960, 0, 9958, 9959]);
        assert_eq!(pids, vec![9958, 9959, 9960, 9961]);
        assert_eq!(pids.first().copied(), Some(9958));
        assert!(normalize_associated_pids(&[0]).is_empty());
    }

    #[test]
    fn test_shared_listening_socket_reports_all_pids_and_is_not_flagged_as_conflict() {
        let shared = make_socket("127.0.0.1", 18090, &[9961, 9958, 9960, 9959]);
        assert_eq!(shared.pid, Some(9958));
        assert_eq!(shared.pids, vec![9958, 9959, 9960, 9961]);
        assert_eq!(shared.all_pids(), vec![9958, 9959, 9960, 9961]);

        let conflicts = detect_port_conflicts(&[shared]);
        assert!(
            conflicts.is_empty(),
            "single shared socket FD should not be reported as a port conflict"
        );
    }

    #[test]
    fn test_reuseport_sockets_preserve_distinct_owners_and_detect_conflict() {
        let mut sockets = vec![
            make_socket("127.0.0.1", 18090, &[2002]),
            make_socket("127.0.0.1", 18090, &[2001]),
            make_socket("127.0.0.1", 18090, &[2001]), // duplicate row
        ];
        dedup_and_sort_sockets(&mut sockets);
        assert_eq!(sockets.len(), 2);
        assert_eq!(sockets[0].pid, Some(2001));
        assert_eq!(sockets[1].pid, Some(2002));

        let conflicts = detect_port_conflicts(&sockets);
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].distinct_pids, vec![2001, 2002]);
        assert!(!conflicts[0].has_address_collision);
    }

    #[test]
    fn test_dedup_and_sort_sockets_preserves_distinct_states() {
        let listen = make_socket("127.0.0.1", 8080, &[3001]);
        let mut established = make_socket("127.0.0.1", 8080, &[3001]);
        established.state = "ESTABLISHED".to_string();
        let dup_listen = make_socket("127.0.0.1", 8080, &[3001]);

        let mut sockets = vec![listen, established, dup_listen];
        dedup_and_sort_sockets(&mut sockets);

        assert_eq!(
            sockets.len(),
            2,
            "sockets with different states on the same endpoint and PID must both be preserved"
        );
        assert_eq!(sockets[0].state, "ESTABLISHED");
        assert_eq!(sockets[1].state, "LISTEN");
    }
}
