use crate::error::CoreError;
use crate::socket::Protocol;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::io::Read;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

const RUNTIME_QUERY_TIMEOUT: Duration = Duration::from_secs(2);
const RUNTIME_STOP_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_PORT_RANGE_SPAN: u16 = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ContainerRuntime {
    Docker,
    Podman,
}

impl ContainerRuntime {
    pub fn binary_name(self) -> &'static str {
        match self {
            Self::Docker => "docker",
            Self::Podman => "podman",
        }
    }
}

impl fmt::Display for ContainerRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.binary_name())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContainerInfo {
    pub runtime: ContainerRuntime,
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container_port: Option<u16>,
}

#[derive(Debug, Clone)]
struct HostPortBinding {
    host_ip: String,
    info: ContainerInfo,
}

#[derive(Debug, Default)]
pub struct ContainerRegistry {
    by_port: HashMap<(Protocol, u16), Vec<HostPortBinding>>,
    by_id: Vec<(String, ContainerInfo)>,
}

impl ContainerRegistry {
    /// Discovers running containers from Docker and Podman if available on `PATH`.
    /// Missing binaries, unreachable daemons, or timeouts degrade gracefully to an empty result.
    pub fn discover() -> Self {
        let mut registry = Self::default();
        for runtime in [ContainerRuntime::Docker, ContainerRuntime::Podman] {
            if which::which(runtime.binary_name()).is_err() {
                continue;
            }
            if let Ok(output) = run_command_with_timeout(
                runtime.binary_name(),
                &[
                    "ps",
                    "--no-trunc",
                    "--format",
                    "{{.ID}}\t{{.Names}}\t{{.Image}}\t{{.Ports}}",
                ],
                RUNTIME_QUERY_TIMEOUT,
            ) {
                if output.status.success() {
                    let stdout = String::from_utf8_lossy(&output.stdout);
                    registry.parse_ps_output(runtime, &stdout);
                }
            }
        }
        registry
    }

    pub fn is_empty(&self) -> bool {
        self.by_port.is_empty() && self.by_id.is_empty()
    }

    /// Parses tab-separated output from `docker ps` or `podman ps` with format
    /// `{{.ID}}\t{{.Names}}\t{{.Image}}\t{{.Ports}}`.
    pub fn parse_ps_output(&mut self, runtime: ContainerRuntime, stdout: &str) {
        for line in stdout.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let mut parts = trimmed.split('\t');
            let Some(raw_id) = parts.next().map(str::trim).filter(|s| !s.is_empty()) else {
                continue;
            };
            let Some(raw_name) = parts.next().map(str::trim).filter(|s| !s.is_empty()) else {
                continue;
            };
            let image = parts
                .next()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
            let ports_str = parts.next().map(str::trim).unwrap_or("");

            let short_id: String = raw_id.chars().take(12).collect();
            let name = raw_name.trim_start_matches('/').to_string();
            let base_info = ContainerInfo {
                runtime,
                id: short_id,
                name,
                image,
                container_port: None,
            };

            self.by_id.push((raw_id.to_string(), base_info.clone()));

            for mapping in parse_published_ports(ports_str) {
                let mut info = base_info.clone();
                info.container_port = mapping.container_port;
                self.by_port
                    .entry((mapping.protocol, mapping.host_port))
                    .or_default()
                    .push(HostPortBinding {
                        host_ip: mapping.host_ip,
                        info,
                    });
            }
        }
    }

    /// Resolves container ownership for a listening socket via published host port mappings
    /// and (on Linux) `/proc/<pid>/cgroup` container ID inspection for host-network containers.
    pub fn find_for_socket(
        &self,
        protocol: Protocol,
        local_address: &str,
        local_port: u16,
        pid: Option<u32>,
    ) -> Option<ContainerInfo> {
        if let Some(bindings) = self.by_port.get(&(protocol, local_port)) {
            let norm_local = normalize_ip(local_address);
            if let Some(exact) = bindings
                .iter()
                .find(|b| normalize_ip(&b.host_ip) == norm_local)
            {
                return Some(exact.info.clone());
            }
            if let Some(wild) = bindings.iter().find(|b| is_wildcard_ip(&b.host_ip)) {
                return Some(wild.info.clone());
            }
        }

        #[cfg(target_os = "linux")]
        if let Some(p) = pid {
            if let Ok(cgroup) = std::fs::read_to_string(format!("/proc/{p}/cgroup")) {
                if let Some(cid) = extract_container_id_from_cgroup(&cgroup) {
                    if let Some((_, info)) = self.by_id.iter().find(|(full_id, info)| {
                        full_id.starts_with(&cid)
                            || cid.starts_with(full_id.as_str())
                            || cid.starts_with(info.id.as_str())
                    }) {
                        return Some(info.clone());
                    }
                }
            }
        }

        #[cfg(not(target_os = "linux"))]
        let _ = pid;

        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedPortMapping {
    host_ip: String,
    host_port: u16,
    container_port: Option<u16>,
    protocol: Protocol,
}

fn parse_published_ports(ports_field: &str) -> Vec<ParsedPortMapping> {
    let mut results = Vec::new();
    for raw_entry in ports_field.split(',') {
        let entry = raw_entry.trim();
        if entry.is_empty() {
            continue;
        }
        // Entries without "->" are exposed inside the container only, not published to the host.
        let Some((host_part, container_part)) = entry.split_once("->") else {
            continue;
        };

        let (container_port_spec, proto_str) = match container_part.trim().split_once('/') {
            Some((cp, proto)) => (cp.trim(), proto.trim()),
            None => (container_part.trim(), "tcp"),
        };
        let protocol = match proto_str.to_ascii_lowercase().as_str() {
            "tcp" => Protocol::Tcp,
            "udp" => Protocol::Udp,
            _ => continue,
        };

        let container_port_start = parse_port_range(container_port_spec).map(|(s, _)| s);

        let Some((raw_ip, host_port_spec)) = host_part.trim().rsplit_once(':') else {
            continue;
        };
        let host_ip = normalize_host_ip(raw_ip);
        let Some((start_port, end_port)) = parse_port_range(host_port_spec.trim()) else {
            continue;
        };
        if end_port.saturating_sub(start_port) > MAX_PORT_RANGE_SPAN {
            continue;
        }

        for (offset, host_port) in (start_port..=end_port).enumerate() {
            let mapped_container_port =
                container_port_start.and_then(|cp| cp.checked_add(offset as u16));
            results.push(ParsedPortMapping {
                host_ip: host_ip.clone(),
                host_port,
                container_port: mapped_container_port,
                protocol,
            });
        }
    }
    results
}

fn parse_port_range(spec: &str) -> Option<(u16, u16)> {
    if let Some((start_s, end_s)) = spec.split_once('-') {
        let start = start_s.trim().parse::<u16>().ok()?;
        let end = end_s.trim().parse::<u16>().ok()?;
        if end >= start {
            Some((start, end))
        } else {
            None
        }
    } else {
        let port = spec.trim().parse::<u16>().ok()?;
        Some((port, port))
    }
}

fn normalize_host_ip(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed == "::" || trimmed == "[::]" || trimmed.is_empty() {
        "::".to_string()
    } else {
        trimmed
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_string()
    }
}

fn normalize_ip(ip: &str) -> &str {
    ip.trim().trim_start_matches('[').trim_end_matches(']')
}

fn is_wildcard_ip(ip: &str) -> bool {
    matches!(normalize_ip(ip), "0.0.0.0" | "::" | "*")
}

/// Extracts a container hex ID from a Linux `/proc/<pid>/cgroup` file when the
/// process runs inside a Docker, Podman (libpod), or containerd cgroup.
pub fn extract_container_id_from_cgroup(cgroup_content: &str) -> Option<String> {
    for line in cgroup_content.lines() {
        let path = line.rsplit(':').next().unwrap_or(line).trim();
        for segment in path.split('/') {
            let candidate = segment
                .strip_prefix("docker-")
                .or_else(|| segment.strip_prefix("libpod-"))
                .or_else(|| segment.strip_prefix("cri-containerd-"))
                .and_then(|s| s.strip_suffix(".scope"));

            if let Some(hex) = candidate {
                if is_valid_hex_container_id(hex) {
                    return Some(hex.to_string());
                }
            }
        }

        // Handle cgroup v1 paths like `/docker/<64hex>` or `/system.slice/docker/<64hex>`.
        let segments: Vec<&str> = path.split('/').collect();
        for pair in segments.windows(2) {
            if matches!(pair[0], "docker" | "libpod" | "containerd")
                && is_valid_hex_container_id(pair[1])
            {
                return Some(pair[1].to_string());
            }
        }
    }
    None
}

fn is_valid_hex_container_id(s: &str) -> bool {
    s.len() >= 12 && s.len() <= 64 && s.chars().all(|c| c.is_ascii_hexdigit())
}

/// Validates a container ID or name before passing it to `docker` or `podman`.
pub fn validate_container_id(id: &str) -> Result<(), CoreError> {
    let trimmed = id.trim();
    if trimmed.is_empty() || trimmed.len() > 128 || trimmed.starts_with('-') {
        return Err(CoreError::ActionFailed(format!(
            "Invalid container identifier: '{id}'"
        )));
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
    {
        return Err(CoreError::ActionFailed(format!(
            "Invalid characters in container identifier: '{id}'"
        )));
    }
    Ok(())
}

/// Builds safe argv for stopping (`stop`) or force-killing (`kill`) a container.
pub fn build_container_stop_args(
    container_id: &str,
    force: bool,
) -> Result<Vec<String>, CoreError> {
    validate_container_id(container_id)?;
    let subcmd = if force { "kill" } else { "stop" };
    Ok(vec![
        subcmd.to_string(),
        "--".to_string(),
        container_id.trim().to_string(),
    ])
}

/// Stops (or force-kills when `force` is true) a container via its runtime CLI.
pub fn stop_container(
    runtime: ContainerRuntime,
    container_id: &str,
    force: bool,
) -> Result<(), CoreError> {
    let args = build_container_stop_args(container_id, force)?;
    let binary = runtime.binary_name();
    if which::which(binary).is_err() {
        return Err(CoreError::ActionFailed(format!(
            "Container runtime '{binary}' was not found on PATH"
        )));
    }

    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let output = run_command_with_timeout(binary, &arg_refs, RUNTIME_STOP_TIMEOUT)?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let detail = if stderr.is_empty() {
            format!("exited with status {}", output.status)
        } else {
            stderr
        };
        Err(CoreError::ActionFailed(format!(
            "Failed to {} {runtime} container '{container_id}': {detail}",
            if force { "kill" } else { "stop" }
        )))
    }
}

fn run_command_with_timeout(
    program: &str,
    args: &[&str],
    timeout: Duration,
) -> Result<Output, CoreError> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_handle = std::thread::spawn(move || -> Vec<u8> {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stdout_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let stderr_handle = std::thread::spawn(move || -> Vec<u8> {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stderr_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });

    let start = Instant::now();
    let status = loop {
        match child.try_wait()? {
            Some(status) => break status,
            None if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                // Detach reader threads on timeout so a grandchild that inherited
                // stdout/stderr cannot block return past the timeout boundary.
                drop(stdout_handle);
                drop(stderr_handle);
                return Err(CoreError::ActionFailed(format!(
                    "Command '{program}' timed out after {}ms",
                    timeout.as_millis()
                )));
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };

    let stdout = stdout_handle.join().unwrap_or_default();
    let stderr = stderr_handle.join().unwrap_or_default();
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_docker_and_podman_ps_output_with_ipv4_ipv6_ranges_and_udp() {
        let docker_output = "\
18472c5bfd07aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\tagy-sandbox-desktop\tsandbox-sandbox-desktop\t127.0.0.1:5900->5900/tcp, 127.0.0.1:6080->6080/tcp
99d51e5c3894bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\t/portainer\tportainer/portainer-ce:sts\t9000/tcp, 0.0.0.0:9443->9443/tcp, [::]:9443->9443/tcp, :::8001->8000/tcp
41f7c9686035cccccccccccccccccccccccccccccccccccccccccccccccccccc\tnpm-app-1\tjc21/nginx-proxy-manager:2.16.0\t0.0.0.0:80-81->80-81/tcp, 0.0.0.0:5353->5353/udp
";

        let mut registry = ContainerRegistry::default();
        registry.parse_ps_output(ContainerRuntime::Docker, docker_output);

        // Exact IPv4 match
        let vnc = registry
            .find_for_socket(Protocol::Tcp, "127.0.0.1", 5900, None)
            .expect("should match 127.0.0.1:5900");
        assert_eq!(vnc.runtime, ContainerRuntime::Docker);
        assert_eq!(vnc.id, "18472c5bfd07");
        assert_eq!(vnc.name, "agy-sandbox-desktop");
        assert_eq!(vnc.image.as_deref(), Some("sandbox-sandbox-desktop"));
        assert_eq!(vnc.container_port, Some(5900));

        // Different specific IP or wildcard host bind must NOT match a 127.0.0.1-only published binding
        assert!(registry
            .find_for_socket(Protocol::Tcp, "192.168.1.50", 5900, None)
            .is_none());
        assert!(registry
            .find_for_socket(Protocol::Tcp, "0.0.0.0", 5900, None)
            .is_none());
        assert!(registry
            .find_for_socket(Protocol::Tcp, "::", 5900, None)
            .is_none());

        // Exposed-only port (9000/tcp without ->) must NOT match
        assert!(registry
            .find_for_socket(Protocol::Tcp, "0.0.0.0", 9000, None)
            .is_none());

        // Wildcard IPv4 and IPv6 (both [::]: and ::: forms) and leading slash stripped from name
        let portainer_v6 = registry
            .find_for_socket(Protocol::Tcp, "::", 9443, None)
            .expect("should match [::]:9443");
        assert_eq!(portainer_v6.name, "portainer");
        assert_eq!(portainer_v6.container_port, Some(9443));

        let portainer_legacy_v6 = registry
            .find_for_socket(Protocol::Tcp, "::", 8001, None)
            .expect("should match :::8001");
        assert_eq!(portainer_legacy_v6.name, "portainer");
        assert_eq!(portainer_legacy_v6.container_port, Some(8000));

        // Port range expansion (80-81 -> 80-81)
        let npm80 = registry
            .find_for_socket(Protocol::Tcp, "0.0.0.0", 80, None)
            .expect("should match range start 80");
        let npm81 = registry
            .find_for_socket(Protocol::Tcp, "0.0.0.0", 81, None)
            .expect("should match range end 81");
        assert_eq!(npm80.name, "npm-app-1");
        assert_eq!(npm80.container_port, Some(80));
        assert_eq!(npm81.container_port, Some(81));

        // UDP mapping matches UDP and not TCP
        let udp_hit = registry
            .find_for_socket(Protocol::Udp, "0.0.0.0", 5353, None)
            .expect("should match UDP 5353");
        assert_eq!(udp_hit.name, "npm-app-1");
        assert!(registry
            .find_for_socket(Protocol::Tcp, "0.0.0.0", 5353, None)
            .is_none());

        // Podman runtime tagging
        let podman_output = "abcdef1234567890\tweb-pod\tnginx:alpine\t0.0.0.0:8080->80/tcp\n";
        registry.parse_ps_output(ContainerRuntime::Podman, podman_output);
        let pod = registry
            .find_for_socket(Protocol::Tcp, "0.0.0.0", 8080, None)
            .expect("should match Podman 8080");
        assert_eq!(pod.runtime, ContainerRuntime::Podman);
        assert_eq!(pod.name, "web-pod");
        assert_eq!(pod.id, "abcdef123456");
        assert_eq!(pod.container_port, Some(80));
    }

    #[test]
    fn test_extract_container_id_from_cgroup() {
        let cgroup_v2_docker =
            "0::/system.slice/docker-18472c5bfd07111122223333444455556666777788889999aaaabbbbccccdddd.scope\n";
        assert_eq!(
            extract_container_id_from_cgroup(cgroup_v2_docker).as_deref(),
            Some("18472c5bfd07111122223333444455556666777788889999aaaabbbbccccdddd")
        );

        let cgroup_v2_podman =
            "0::/user.slice/user-1000.slice/user@1000.service/user.slice/libpod-abcdef0123456789abcdef0123456789.scope/container\n";
        assert_eq!(
            extract_container_id_from_cgroup(cgroup_v2_podman).as_deref(),
            Some("abcdef0123456789abcdef0123456789")
        );

        let cgroup_v1_docker =
            "12:memory:/docker/99d51e5c38940000111122223333444455556666777788889999aaaabbbbcccc\n";
        assert_eq!(
            extract_container_id_from_cgroup(cgroup_v1_docker).as_deref(),
            Some("99d51e5c38940000111122223333444455556666777788889999aaaabbbbcccc")
        );

        let host_cgroup = "0::/user.slice/user-1000.slice/session-2.scope\n";
        assert_eq!(extract_container_id_from_cgroup(host_cgroup), None);
    }

    #[test]
    fn test_validate_container_id_and_build_stop_args() {
        assert_eq!(
            build_container_stop_args("18472c5bfd07", false).unwrap(),
            vec!["stop", "--", "18472c5bfd07"]
        );
        assert_eq!(
            build_container_stop_args("my_app-1.prod", true).unwrap(),
            vec!["kill", "--", "my_app-1.prod"]
        );

        for invalid in [
            "",
            "   ",
            "-f",
            "--time=0",
            "abc;rm -rf /",
            "bad id",
            "../etc",
        ] {
            assert!(
                validate_container_id(invalid).is_err(),
                "expected '{invalid}' to be rejected"
            );
            assert!(build_container_stop_args(invalid, false).is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn test_run_command_with_timeout_kills_hung_subprocess() {
        let start = Instant::now();
        let err = run_command_with_timeout("sleep", &["30"], Duration::from_millis(120))
            .expect_err("hung command must time out");
        assert!(
            err.to_string().contains("timed out"),
            "expected timeout error, got: {err}"
        );
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "timeout guard should terminate hung subprocess quickly"
        );

        // Even when a grandchild inherits stdout/stderr FDs, timeout must return promptly
        // without blocking on reader thread joins.
        let start_gc = Instant::now();
        let err_gc =
            run_command_with_timeout("sh", &["-c", "sleep 2 & wait"], Duration::from_millis(100))
                .expect_err("hung wrapper with grandchild must time out");
        assert!(
            err_gc.to_string().contains("timed out"),
            "expected timeout error, got: {err_gc}"
        );
        assert!(
            start_gc.elapsed() < Duration::from_millis(1200),
            "timeout must not block waiting on grandchild holding stdout/stderr"
        );
    }
}
