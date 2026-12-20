use portly_core::socket::{ListeningSocket, PortConflict};
use portly_core::CliLinkStatus;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct KillRequest {
    pub pid: u32,
    #[serde(default)]
    pub pids: Vec<u32>,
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
    let mut raw_pids = req.pids;
    if req.pid != 0 {
        raw_pids.push(req.pid);
    }
    let target_pids = portly_core::normalize_associated_pids(&raw_pids);
    if target_pids.is_empty() {
        return Err("No valid PID specified to terminate".to_string());
    }

    let mut signaled_any = false;
    let mut not_found_pids = Vec::new();
    let mut errors = Vec::new();
    for pid in target_pids {
        match portly_core::killer::terminate_process(pid, req.force) {
            Ok(()) => {
                signaled_any = true;
            }
            // Sibling workers on a shared socket may exit as soon as the master exits.
            Err(portly_core::CoreError::ProcessNotFound(p)) => {
                not_found_pids.push(p);
            }
            Err(portly_core::CoreError::PermissionDenied(_)) if req.escalate => {
                match portly_core::killer::terminate_with_elevation(pid, req.force) {
                    Ok(()) => signaled_any = true,
                    Err(err) => errors.push(format!("PID {pid}: {err}")),
                }
            }
            Err(err) => errors.push(format!("PID {pid}: {err}")),
        }
    }

    if !errors.is_empty() {
        return Err(errors.join("; "));
    }

    if !signaled_any {
        if let Some(&first_missing) = not_found_pids.first() {
            return Err(portly_core::CoreError::ProcessNotFound(first_missing).to_string());
        }
        return Err("No matching process was terminated".to_string());
    }

    Ok(())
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
    fn test_kill_process_blocking_rejects_empty_or_zero_pids() {
        let err = kill_process_blocking(KillRequest {
            pid: 0,
            pids: vec![0],
            force: false,
            escalate: false,
        })
        .expect_err("zero/empty PIDs must be rejected");
        assert!(
            err.contains("No valid PID specified"),
            "expected invalid PID error, got: {err}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_kill_process_blocking_errors_when_all_missing_and_succeeds_when_live_plus_exited() {
        use std::process::Command;

        let mut short_lived = Command::new("true")
            .spawn()
            .expect("spawn short-lived process");
        let exited_pid = short_lived.id();
        let _ = short_lived.wait();

        // Single already-exited PID must return Err (ProcessNotFound), not Ok(()).
        let single_err = kill_process_blocking(KillRequest {
            pid: exited_pid,
            pids: vec![exited_pid],
            force: false,
            escalate: false,
        })
        .expect_err("single exited PID must fail with ProcessNotFound");
        assert!(
            single_err.contains("Process not found"),
            "expected Process not found error, got: {single_err}"
        );

        // Multi-PID request with one live child + one already-exited sibling must succeed.
        let mut live_child = Command::new("sleep")
            .arg("60")
            .spawn()
            .expect("spawn sleep child");
        let live_pid = live_child.id();

        kill_process_blocking(KillRequest {
            pid: live_pid,
            pids: vec![live_pid, exited_pid],
            force: false,
            escalate: false,
        })
        .expect("multi-PID kill with live child + already-exited sibling should succeed");

        let status = live_child.wait().expect("reap terminated child");
        assert!(!status.success());
    }
}
