use portly_core::socket::{ListeningSocket, PortConflict};
use portly_core::CliLinkStatus;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct KillRequest {
    pub pid: u32,
    pub force: bool,
    pub escalate: bool,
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

pub(crate) fn kill_process_blocking(req: KillRequest) -> Result<(), String> {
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

#[tauri::command]
pub async fn kill_process(req: KillRequest) -> Result<(), String> {
    tokio::task::spawn_blocking(move || kill_process_blocking(req))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn execute_action(req: QuickActionRequest) -> Result<(), String> {
    tokio::task::spawn_blocking(move || match req.action.as_str() {
        "browser" => {
            let use_https = req.protocol.as_deref() == Some("https");
            portly_core::actions::open_in_browser(req.port, use_https).map_err(|e| e.to_string())
        }
        "terminal" => {
            let path = req.target_path.ok_or("Missing target_path")?;
            portly_core::actions::open_directory_in_terminal(std::path::Path::new(&path))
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

#[tauri::command]
pub async fn save_config(config: portly_core::PortlyConfig) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        portly_core::save_config(&config).map_err(|e| e.to_string())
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

    #[test]
    fn test_kill_process_blocking_rejects_protected_and_current_pid_without_escalating() {
        for protected_pid in [0, 1, std::process::id()] {
            let err = kill_process_blocking(KillRequest {
                pid: protected_pid,
                force: false,
                escalate: true,
            })
            .expect_err("protected or current PID must fail without escalating");
            assert!(
                err.contains("refusing to signal protected or current PID"),
                "expected protected PID error for {protected_pid}, got: {err}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn test_kill_process_blocking_does_not_escalate_on_not_found_or_still_running() {
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};

        let mut short_lived = Command::new("true")
            .spawn()
            .expect("failed to spawn short-lived child");
        let exited_pid = short_lived.id();
        let _ = short_lived.wait();

        for escalate in [false, true] {
            let err = kill_process_blocking(KillRequest {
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

        let err = kill_process_blocking(KillRequest {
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

        kill_process_blocking(KillRequest {
            pid: child_pid,
            force: true,
            escalate: false,
        })
        .expect("force=true must terminate SIGTERM-ignoring child");
        let _ = child.wait();
    }
}
