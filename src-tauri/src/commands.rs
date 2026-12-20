use portly_core::socket::{ListeningSocket, PortConflict};
use portly_core::{CliLinkStatus, ContainerRuntime};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct KillRequest {
    pub pid: u32,
    pub force: bool,
    pub escalate: bool,
}

#[derive(Debug, Deserialize)]
pub struct StopContainerRequest {
    pub runtime: ContainerRuntime,
    pub container_id: String,
    pub force: bool,
}

#[derive(Debug, Deserialize)]
pub struct QuickActionRequest {
    pub port: u16,
    pub protocol: Option<String>,
    pub action: String, // "browser" | "terminal" | "file_manager" | "editor"
    pub target_path: Option<String>,
}

#[tauri::command]
pub async fn scan_ports(app: tauri::AppHandle) -> Result<Vec<ListeningSocket>, String> {
    let sockets = tokio::task::spawn_blocking(|| {
        portly_core::os::scan_listening_sockets_impl().map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;

    crate::tray::update_tray_from_sockets(&app, &sockets);
    Ok(sockets)
}

#[tauri::command]
pub async fn detect_conflicts() -> Result<Vec<PortConflict>, String> {
    tokio::task::spawn_blocking(|| {
        let sockets = portly_core::os::scan_listening_sockets_impl().map_err(|e| e.to_string())?;
        Ok(portly_core::detect_port_conflicts(&sockets))
    })
    .await
    .map_err(|e| e.to_string())?
}

fn terminate_authorized_pid(req: KillRequest) -> Result<(), String> {
    match portly_core::killer::terminate_process(req.pid, req.force) {
        Ok(()) => Ok(()),
        Err(portly_core::CoreError::PermissionDenied(_)) if req.escalate => {
            portly_core::killer::terminate_with_elevation(req.pid, req.force)
                .map_err(|e| e.to_string())
        }
        Err(portly_core::CoreError::StillRunning {
            pid,
            signal,
            waited_ms,
        }) if !req.force => Err(format!(
            "Process {pid} is still running after {signal} (waited {waited_ms}ms). Retry with Force (SIGKILL)."
        )),
        Err(e) => Err(e.to_string()),
    }
}

pub(crate) fn kill_process_blocking(req: KillRequest) -> Result<(), String> {
    portly_core::killer::validate_pid(req.pid).map_err(|e| e.to_string())?;

    let sockets = portly_core::os::scan_listening_sockets_impl().map_err(|e| e.to_string())?;
    if !sockets.iter().any(|s| s.pid == Some(req.pid)) {
        return Err(format!(
            "Refusing to terminate PID {}: process does not own an active listening socket",
            req.pid
        ));
    }

    terminate_authorized_pid(req)
}

#[tauri::command]
pub async fn kill_process(req: KillRequest) -> Result<(), String> {
    tokio::task::spawn_blocking(move || kill_process_blocking(req))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn stop_container(req: StopContainerRequest) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        portly_core::stop_container(req.runtime, &req.container_id, req.force)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn execute_action(req: QuickActionRequest) -> Result<(), String> {
    tokio::task::spawn_blocking(move || match req.action.as_str() {
        "browser" => {
            let cfg = portly_core::load_config();
            let use_https =
                portly_core::actions::resolve_use_https(req.protocol.as_deref(), cfg.use_https);
            portly_core::actions::open_in_browser(req.port, use_https).map_err(|e| e.to_string())
        }
        "terminal" => {
            let path = req.target_path.ok_or("Missing target_path")?;
            let cfg = portly_core::load_config();
            portly_core::actions::open_directory_in_terminal(
                std::path::Path::new(&path),
                cfg.preferred_terminal.as_deref(),
            )
            .map_err(|e| e.to_string())
        }
        "file_manager" => {
            let path = req.target_path.ok_or("Missing target_path")?;
            portly_core::actions::open_directory_in_file_manager(std::path::Path::new(&path))
                .map_err(|e| e.to_string())
        }
        "editor" => {
            let path = req.target_path.ok_or("Missing target_path")?;
            let cfg = portly_core::load_config();
            portly_core::actions::open_directory_in_editor(
                std::path::Path::new(&path),
                cfg.preferred_editor.as_deref(),
            )
            .map_err(|e| e.to_string())
        }
        other => Err(format!("Unknown action: {other}")),
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn get_config() -> Result<portly_core::PortlyConfig, String> {
    tokio::task::spawn_blocking(portly_core::load_config)
        .await
        .map_err(|e| e.to_string())
}

pub(crate) fn save_preferences_at(
    path: &std::path::Path,
    config: portly_core::PortlyConfig,
) -> Result<portly_core::PortlyConfig, String> {
    portly_core::update_config_at(path, |cfg| {
        cfg.preferred_editor = config.preferred_editor;
        cfg.preferred_terminal = config.preferred_terminal;
        cfg.auto_refresh_secs = config.auto_refresh_secs;
        cfg.use_https = config.use_https;
        cfg.theme = config.theme;
    })
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn save_config(
    config: portly_core::PortlyConfig,
) -> Result<portly_core::PortlyConfig, String> {
    tokio::task::spawn_blocking(move || {
        let path = portly_core::get_config_path();
        save_preferences_at(&path, config)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn set_theme(theme: portly_core::Theme) -> Result<portly_core::PortlyConfig, String> {
    tokio::task::spawn_blocking(move || portly_core::set_theme(theme).map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn toggle_pin_port(port: u16) -> Result<Vec<u16>, String> {
    tokio::task::spawn_blocking(move || {
        let cfg = portly_core::update_config(|cfg| {
            if let Some(pos) = cfg.pinned_ports.iter().position(|&p| p == port) {
                cfg.pinned_ports.remove(pos);
            } else {
                cfg.pinned_ports.push(port);
            }
        })
        .map_err(|e| e.to_string())?;
        Ok(cfg.pinned_ports)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn get_cli_link_status() -> Result<CliLinkStatus, String> {
    tokio::task::spawn_blocking(portly_core::get_cli_link_status)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn install_cli_link() -> Result<CliLinkStatus, String> {
    tokio::task::spawn_blocking(|| portly_core::install_cli_link().map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn uninstall_cli_link() -> Result<CliLinkStatus, String> {
    tokio::task::spawn_blocking(|| portly_core::uninstall_cli_link().map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn test_save_preferences_preserves_concurrently_added_pins() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock before UNIX_EPOCH")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "portly_tauri_save_prefs_{}_{}",
            std::process::id(),
            unique
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let path = dir.join("config.toml");

        // Simulate CLI or toggle_pin_port having pinned ports on disk.
        portly_core::update_config_at(&path, |cfg| {
            cfg.pinned_ports = vec![3000, 8080];
        })
        .expect("seed pins");

        // Simulate SettingsModal saving preferences with stale empty pinned_ports.
        let merged = save_preferences_at(
            &path,
            portly_core::PortlyConfig {
                preferred_editor: Some("zed".to_string()),
                preferred_terminal: Some("ghostty".to_string()),
                auto_refresh_secs: 5,
                use_https: true,
                pinned_ports: Vec::new(),
                theme: portly_core::Theme::Light,
            },
        )
        .expect("save_preferences_at should succeed");

        assert_eq!(merged.pinned_ports, vec![3000, 8080]);
        assert_eq!(merged.preferred_editor.as_deref(), Some("zed"));
        assert_eq!(merged.preferred_terminal.as_deref(), Some("ghostty"));
        assert_eq!(merged.auto_refresh_secs, 5);
        assert!(merged.use_https);
        assert_eq!(merged.theme, portly_core::Theme::Light);

        let reloaded = portly_core::load_config_at(&path);
        assert_eq!(reloaded.pinned_ports, vec![3000, 8080]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_kill_process_rejects_invalid_pids() {
        // Bind a real listening socket in the current process to prove self-PID
        // validation runs even when the current process owns a listening socket.
        let _listener =
            TcpListener::bind("127.0.0.1:0").expect("Failed to bind ephemeral TCP listener");

        let current_pid = std::process::id();
        let invalid_pids = [0, 1, current_pid, (i32::MAX as u32) + 1, u32::MAX];

        for pid in invalid_pids {
            for escalate in [false, true] {
                let err = kill_process_blocking(KillRequest {
                    pid,
                    force: false,
                    escalate,
                })
                .expect_err(&format!(
                    "kill_process_blocking must reject PID {pid} (escalate={escalate})"
                ));
                assert!(
                    err.contains("Invalid PID"),
                    "Expected Invalid PID error for PID {pid}, got: {err}"
                );
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn test_kill_process_rejects_live_pid_without_listening_socket() {
        use std::process::Command;

        let mut child = Command::new("sleep")
            .arg("60")
            .spawn()
            .expect("Failed to spawn sleep child process");
        let child_pid = child.id();

        for escalate in [false, true] {
            let err = kill_process_blocking(KillRequest {
                pid: child_pid,
                force: false,
                escalate,
            })
            .expect_err("kill_process_blocking must reject PID without listening socket");
            assert!(
                err.contains("does not own an active listening socket"),
                "Unexpected error for non-listening PID {child_pid}: {err}"
            );
        }

        assert!(
            child
                .try_wait()
                .expect("Failed to poll child status")
                .is_none(),
            "Non-listening child process must remain alive after rejected kill request"
        );

        let _ = child.kill();
        let _ = child.wait();
    }

    #[cfg(unix)]
    #[test]
    fn test_terminate_authorized_pid_does_not_escalate_on_not_found_or_still_running() {
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};

        let mut short_lived = Command::new("true")
            .spawn()
            .expect("failed to spawn short-lived child");
        let exited_pid = short_lived.id();
        let _ = short_lived.wait();

        for escalate in [false, true] {
            let err = terminate_authorized_pid(KillRequest {
                pid: exited_pid,
                force: false,
                escalate,
            })
            .expect_err("exited PID must fail without escalating");
            assert!(
                err.contains("Process not found"),
                "expected Process not found for escalate={escalate}, got: {err}"
            );
        }

        let mut child = Command::new("sh")
            .args(["-c", "trap '' TERM; echo ready; exec sleep 60"])
            .stdout(Stdio::piped())
            .spawn()
            .expect("failed to spawn SIGTERM-ignoring child");
        let child_pid = child.id();
        let mut ready = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut ready)
            .expect("failed to read ready line");
        assert_eq!(ready.trim(), "ready");

        let err = terminate_authorized_pid(KillRequest {
            pid: child_pid,
            force: false,
            escalate: true,
        })
        .expect_err("SIGTERM-ignoring child must fail without escalating");
        assert!(
            err.contains("still running") && err.contains("Force"),
            "expected StillRunning with Force hint, got: {err}"
        );
        assert!(child.try_wait().expect("poll child").is_none());

        terminate_authorized_pid(KillRequest {
            pid: child_pid,
            force: true,
            escalate: false,
        })
        .expect("force=true must terminate SIGTERM-ignoring child");
        let _ = child.wait();
    }
}
