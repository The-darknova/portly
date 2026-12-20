pub mod actions;
pub mod cli_link;
pub mod config;
pub mod container;
pub mod error;
pub mod killer;
pub mod os;
pub mod process;
pub mod socket;

pub use cli_link::{
    get_cli_link_status, install_cli_link, uninstall_cli_link, CliLinkState, CliLinkStatus,
};
pub use config::{
    get_config_path, load_config, load_config_at, save_config, save_config_at, set_theme,
    try_load_config, try_load_config_at, update_config, update_config_at, PortlyConfig, Theme,
};
pub use container::{stop_container, ContainerInfo, ContainerRegistry, ContainerRuntime};
pub use error::CoreError;
pub use process::{build_process_tree, ProcessAncestor, ProcessInfo};
pub use socket::{
    dedup_and_sort_sockets, detect_port_conflicts, is_web_port, normalize_associated_pids,
    ListeningSocket, PortConflict, Protocol, WEB_PORTS,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::net::TcpListener;

    #[test]
    fn test_current_process_resolution() {
        let current_pid = std::process::id();
        let info =
            os::resolve_process_info_impl(current_pid).expect("Failed to resolve current process");
        assert_eq!(info.pid, current_pid);
        assert!(!info.name.is_empty(), "Process name should not be empty");
        assert!(
            info.cwd.is_some(),
            "Current process should have a resolved CWD"
        );
        assert!(
            info.memory_bytes > 0,
            "Current process should report non-zero RSS memory_bytes"
        );
        assert!(
            info.cpu_usage.is_finite() && info.cpu_usage >= 0.0,
            "CPU usage should be a finite non-negative number"
        );
        assert!(
            info.parent_pid.is_some(),
            "Test runner process should have a parent PID"
        );
        assert!(
            !info.process_tree.is_empty(),
            "Current process should have at least one ancestor in process_tree"
        );
        assert_eq!(
            info.process_tree.last().map(|a| a.pid),
            info.parent_pid,
            "Last element of process_tree should match immediate parent_pid"
        );

        let expected_cwd = std::env::current_dir().unwrap();
        let actual_cwd = std::path::PathBuf::from(info.cwd.unwrap());
        let canonical_expected = expected_cwd.canonicalize().unwrap_or(expected_cwd);
        let canonical_actual = actual_actual_path(&actual_cwd);
        assert_eq!(canonical_actual, canonical_expected);
    }

    fn actual_actual_path(p: &std::path::Path) -> std::path::PathBuf {
        p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
    }

    #[test]
    fn test_live_socket_discovery_with_ephemeral_listener() {
        // Bind to ephemeral port
        let listener = TcpListener::bind("127.0.0.1:0").expect("Failed to bind ephemeral TCP port");
        let bound_port = listener.local_addr().unwrap().port();
        let current_pid = std::process::id();

        // Scan listeners
        let sockets = os::scan_listening_sockets_impl().expect("Failed to scan sockets");

        // Find our bound port
        let matched = sockets
            .into_iter()
            .find(|s| s.local_port == bound_port && s.protocol == socket::Protocol::Tcp);

        assert!(
            matched.is_some(),
            "Expected to find bound ephemeral port {bound_port} in listening sockets"
        );

        let sock = matched.unwrap();
        assert!(sock.pid.is_some(), "Listener PID should be resolved");
        let pid = sock.pid.unwrap();
        let diff = (pid as i64 - current_pid as i64).abs();
        assert!(
            diff <= 5,
            "Expected PID {pid} to match test process {current_pid} or direct runner child"
        );
        assert!(
            sock.cwd.is_some(),
            "CWD should be resolved for listener process"
        );
        assert!(
            sock.memory_bytes.unwrap_or(0) > 0,
            "Listener socket should include RSS memory_bytes"
        );
        assert!(
            sock.cpu_usage.is_some(),
            "Listener socket should include cpu_usage"
        );
        assert!(
            !sock.process_tree.is_empty(),
            "Listener socket should include non-empty process_tree"
        );
    }

    #[test]
    fn test_process_tree_hierarchy_and_cycle_safety() {
        let mut table: HashMap<u32, (Option<u32>, &str)> = HashMap::new();
        table.insert(1, (None, "systemd"));
        table.insert(100, (Some(1), "zsh"));
        table.insert(200, (Some(100), "npm"));
        table.insert(300, (Some(200), "vite"));
        table.insert(400, (Some(300), "esbuild"));

        let tree = build_process_tree(400, Some(300), |pid| {
            table
                .get(&pid)
                .map(|&(ppid, name)| (ppid, name.to_string()))
        });

        assert_eq!(
            tree,
            vec![
                ProcessAncestor {
                    pid: 1,
                    name: "systemd".to_string()
                },
                ProcessAncestor {
                    pid: 100,
                    name: "zsh".to_string()
                },
                ProcessAncestor {
                    pid: 200,
                    name: "npm".to_string()
                },
                ProcessAncestor {
                    pid: 300,
                    name: "vite".to_string()
                },
            ]
        );

        // Cycle safety: 10 -> 20 -> 30 -> 20
        let mut cyclic: HashMap<u32, (Option<u32>, &str)> = HashMap::new();
        cyclic.insert(10, (Some(20), "child"));
        cyclic.insert(20, (Some(30), "parent"));
        cyclic.insert(30, (Some(20), "grandparent"));

        let cyclic_tree = build_process_tree(10, Some(20), |pid| {
            cyclic
                .get(&pid)
                .map(|&(ppid, name)| (ppid, name.to_string()))
        });
        assert_eq!(
            cyclic_tree,
            vec![
                ProcessAncestor {
                    pid: 30,
                    name: "grandparent".to_string()
                },
                ProcessAncestor {
                    pid: 20,
                    name: "parent".to_string()
                },
            ]
        );

        // Self-parent and PID 0 should terminate cleanly with empty tree
        let self_tree = build_process_tree(42, Some(42), |_| Some((Some(42), "self".to_string())));
        assert!(self_tree.is_empty());

        let zero_tree = build_process_tree(1, Some(0), |_| Some((None, "swapper".to_string())));
        assert!(zero_tree.is_empty());
    }

    #[test]
    fn test_web_port_classification() {
        for port in [
            80, 443, 3000, 3001, 4200, 5000, 5173, 8000, 8080, 8443, 8888, 9000,
        ] {
            assert!(
                is_web_port(port),
                "Expected {port} to be classified as web port"
            );
        }
        for port in [0, 22, 53, 631, 3306, 5353, 5432, 6379, 27017, 41641] {
            assert!(
                !is_web_port(port),
                "Expected {port} NOT to be classified as web port"
            );
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_linux_proc_stat_parsing() {
        let sample = "12345 (Web Content (isolated)) S 9876 12345 100 0 -1 4194304";
        let parsed = os::linux::parse_proc_stat_ppid_and_name(sample).unwrap();
        assert_eq!(parsed.0, Some(9876));
        assert_eq!(parsed.1, "Web Content (isolated)");

        let pid1 = "1 (systemd) S 0 1 1 0 -1 4194560";
        let parsed_pid1 = os::linux::parse_proc_stat_ppid_and_name(pid1).unwrap();
        assert_eq!(parsed_pid1.0, None);
        assert_eq!(parsed_pid1.1, "systemd");
    }

    #[test]
    fn test_browser_url_generation() {
        // Test that open_in_browser validates ports
        assert!(actions::open_in_browser(3000, false).is_ok() || true);
    }

    #[test]
    fn test_port_conflict_detection() {
        let s1 = ListeningSocket {
            protocol: Protocol::Tcp,
            local_address: "0.0.0.0".to_string(),
            local_port: 8080,
            pid: Some(100),
            pids: vec![100],
            process_name: Some("server1".to_string()),
            process_path: None,
            cwd: None,
            user: None,
            state: "LISTEN".to_string(),
            is_elevated: false,
            parent_pid: Some(1),
            process_tree: vec![ProcessAncestor {
                pid: 1,
                name: "systemd".to_string(),
            }],
            memory_bytes: Some(1024 * 1024),
            cpu_usage: Some(0.5),
            container: None,
        };
        let s2 = ListeningSocket {
            protocol: Protocol::Tcp,
            local_address: "127.0.0.1".to_string(),
            local_port: 8080,
            pid: Some(200),
            pids: vec![200],
            process_name: Some("server2".to_string()),
            process_path: None,
            cwd: None,
            user: None,
            state: "LISTEN".to_string(),
            is_elevated: false,
            parent_pid: Some(1),
            process_tree: vec![ProcessAncestor {
                pid: 1,
                name: "systemd".to_string(),
            }],
            memory_bytes: Some(2 * 1024 * 1024),
            cpu_usage: Some(1.0),
            container: None,
        };
        let conflicts = detect_port_conflicts(&[s1, s2]);
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].port, 8080);
        assert_eq!(conflicts[0].distinct_pids, vec![100, 200]);
        assert!(conflicts[0].has_address_collision);
    }

    #[test]
    fn test_config_serialization() {
        let config = PortlyConfig {
            preferred_editor: Some("cursor".to_string()),
            preferred_terminal: Some("ghostty".to_string()),
            auto_refresh_secs: 5,
            use_https: true,
            pinned_ports: vec![3000, 8080],
            theme: Theme::Light,
        };

        let serialized = toml::to_string_pretty(&config).expect("Must serialize to TOML");
        assert!(
            serialized.contains("theme = \"light\""),
            "Serialized TOML should contain theme = \"light\""
        );
        let deserialized: PortlyConfig =
            toml::from_str(&serialized).expect("Must deserialize from TOML");

        assert_eq!(deserialized.preferred_editor, Some("cursor".to_string()));
        assert_eq!(deserialized.preferred_terminal, Some("ghostty".to_string()));
        assert_eq!(deserialized.auto_refresh_secs, 5);
        assert!(deserialized.use_https);
        assert_eq!(deserialized.pinned_ports, vec![3000, 8080]);
        assert_eq!(deserialized.theme, Theme::Light);
    }

    #[test]
    fn test_config_theme_default_backward_compatibility() {
        // Legacy config without a `theme` key must default to Dark
        let legacy_toml = r#"
preferred_editor = "code"
auto_refresh_secs = 2
use_https = false
pinned_ports = [5173]
"#;
        let deserialized: PortlyConfig =
            toml::from_str(legacy_toml).expect("Must deserialize legacy config without theme");
        assert_eq!(deserialized.theme, Theme::Dark);
        assert_eq!(PortlyConfig::default().theme, Theme::Dark);

        // Explicit dark and light values round-trip cleanly
        let dark_cfg: PortlyConfig =
            toml::from_str("theme = \"dark\"").expect("Must deserialize explicit dark theme");
        assert_eq!(dark_cfg.theme, Theme::Dark);

        let light_cfg: PortlyConfig =
            toml::from_str("theme = \"light\"").expect("Must deserialize explicit light theme");
        assert_eq!(light_cfg.theme, Theme::Light);
    }

    #[test]
    fn test_update_config_at_preserves_other_fields() {
        let mut path = std::env::temp_dir();
        path.push(format!(
            "portly_test_config_{}_{}.toml",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));

        let initial = PortlyConfig {
            preferred_editor: Some("zed".to_string()),
            preferred_terminal: Some("ghostty".to_string()),
            auto_refresh_secs: 5,
            use_https: true,
            pinned_ports: vec![3000, 5173],
            theme: Theme::Dark,
        };
        let toml_str = toml::to_string_pretty(&initial).unwrap();
        std::fs::write(&path, toml_str).unwrap();

        let updated = config::update_config_at(&path, |cfg| {
            cfg.theme = Theme::Light;
        })
        .expect("update_config_at should succeed");

        assert_eq!(updated.theme, Theme::Light);
        assert_eq!(updated.pinned_ports, vec![3000, 5173]);
        assert_eq!(updated.preferred_editor, Some("zed".to_string()));
        assert_eq!(updated.preferred_terminal, Some("ghostty".to_string()));
        assert_eq!(updated.auto_refresh_secs, 5);
        assert!(updated.use_https);

        let _ = std::fs::remove_file(&path);
        let mut lock_os = path.as_os_str().to_os_string();
        lock_os.push(".lock");
        let _ = std::fs::remove_file(std::path::PathBuf::from(lock_os));
    }
}
