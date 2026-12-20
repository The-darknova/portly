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

#[tauri::command]
pub async fn kill_process(req: KillRequest) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        if req.escalate {
            portly_core::killer::terminate_with_elevation(req.pid, req.force)
                .map_err(|e| e.to_string())
        } else {
            portly_core::killer::terminate_process(req.pid, req.force)
                .or_else(|_| portly_core::killer::terminate_with_elevation(req.pid, req.force))
                .map_err(|e| e.to_string())
        }
    })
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
}
