use portly_core::socket::{is_web_port, ListeningSocket, Protocol};
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Duration;
use tauri::{
    menu::{Menu, MenuBuilder, MenuItem, SubmenuBuilder},
    tray::{MouseButton, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, Runtime,
};

pub const TRAY_ID: &str = "portly-tray";
pub const WEB_PORT_MENU_PREFIX: &str = "web_port:";
const MAX_INLINE_WEB_PORTS: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayWebPort {
    pub port: u16,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraySnapshot {
    pub tooltip: String,
    pub web_ports: Vec<TrayWebPort>,
}

#[derive(Default)]
pub struct TrayState {
    snapshot: Mutex<Option<TraySnapshot>>,
}

pub fn format_tray_tooltip(active_port_count: usize) -> String {
    if active_port_count == 1 {
        "Portly: 1 active port".to_string()
    } else {
        format!("Portly: {active_port_count} active ports")
    }
}

pub fn parse_web_port_menu_id(id: &str) -> Option<u16> {
    id.strip_prefix(WEB_PORT_MENU_PREFIX)?.parse::<u16>().ok()
}

pub fn extract_web_ports(sockets: &[ListeningSocket]) -> Vec<TrayWebPort> {
    let mut by_port: BTreeMap<u16, Option<String>> = BTreeMap::new();

    for socket in sockets {
        if socket.protocol != Protocol::Tcp || !is_web_port(socket.local_port) {
            continue;
        }
        let candidate_name = socket
            .process_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(ToOwned::to_owned);

        by_port
            .entry(socket.local_port)
            .and_modify(|existing| {
                if existing.is_none() && candidate_name.is_some() {
                    *existing = candidate_name.clone();
                }
            })
            .or_insert(candidate_name);
    }

    by_port
        .into_iter()
        .map(|(port, name)| {
            let label = match name {
                Some(proc_name) => format!("Open :{port} ({proc_name})"),
                None => format!("Open :{port}"),
            };
            TrayWebPort { port, label }
        })
        .collect()
}

fn build_tray_menu<R: Runtime>(
    app: &AppHandle<R>,
    web_ports: &[TrayWebPort],
) -> tauri::Result<Menu<R>> {
    let show_i = MenuItem::with_id(app, "show", "Show Portly", true, None::<&str>)?;
    let quit_i = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;

    let mut builder = MenuBuilder::new(app).item(&show_i).separator();

    if web_ports.is_empty() {
        let empty_i = MenuItem::with_id(
            app,
            "no_web_ports",
            "No active web ports",
            false,
            None::<&str>,
        )?;
        builder = builder.item(&empty_i);
    } else {
        let header_i = MenuItem::with_id(
            app,
            "web_ports_header",
            format!("Quick Launch Web Ports ({})", web_ports.len()),
            false,
            None::<&str>,
        )?;
        builder = builder.item(&header_i);

        let (inline_ports, overflow_ports) = if web_ports.len() > MAX_INLINE_WEB_PORTS {
            web_ports.split_at(MAX_INLINE_WEB_PORTS)
        } else {
            (web_ports, &[][..])
        };

        for wp in inline_ports {
            let id = format!("{WEB_PORT_MENU_PREFIX}{}", wp.port);
            let item = MenuItem::with_id(app, id, &wp.label, true, None::<&str>)?;
            builder = builder.item(&item);
        }

        if !overflow_ports.is_empty() {
            let mut sub = SubmenuBuilder::new(app, "More Web Ports");
            for wp in overflow_ports {
                let id = format!("{WEB_PORT_MENU_PREFIX}{}", wp.port);
                let item = MenuItem::with_id(app, id, &wp.label, true, None::<&str>)?;
                sub = sub.item(&item);
            }
            let submenu = sub.build()?;
            builder = builder.item(&submenu);
        }
    }

    builder.separator().item(&quit_i).build()
}

pub fn update_tray_from_sockets<R: Runtime>(app: &AppHandle<R>, sockets: &[ListeningSocket]) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };

    let next_snapshot = TraySnapshot {
        tooltip: format_tray_tooltip(sockets.len()),
        web_ports: extract_web_ports(sockets),
    };

    if let Some(state) = app.try_state::<TrayState>() {
        let mut guard = state.snapshot.lock().unwrap_or_else(|e| e.into_inner());
        if guard.as_ref() == Some(&next_snapshot) {
            return;
        }
        *guard = Some(next_snapshot.clone());
    }

    let _ = tray.set_tooltip(Some(&next_snapshot.tooltip));
    if let Ok(menu) = build_tray_menu(app, &next_snapshot.web_ports) {
        let _ = tray.set_menu(Some(menu));
    }
}

pub fn setup_tray(app: &tauri::App) -> tauri::Result<()> {
    app.manage(TrayState::default());

    let Some(icon) = app.default_window_icon() else {
        return Ok(());
    };

    let handle = app.handle();
    let initial_menu = build_tray_menu(handle, &[])?;
    let initial_tooltip = format_tray_tooltip(0);

    let _tray = TrayIconBuilder::with_id(TRAY_ID)
        .icon(icon.clone())
        .tooltip(&initial_tooltip)
        .menu(&initial_menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| {
            let id = event.id.as_ref();
            if let Some(port) = parse_web_port_menu_id(id) {
                std::thread::spawn(move || {
                    let use_https = portly_core::load_config().use_https;
                    if let Err(err) = portly_core::actions::open_in_browser(port, use_https) {
                        tracing::error!("Failed to launch port {port} from tray: {err}");
                    }
                });
                return;
            }

            match id {
                "show" => {
                    if let Some(window) = app.get_webview_window("main") {
                        let _ = window.show();
                        let _ = window.set_focus();
                    }
                }
                "quit" => {
                    app.exit(0);
                }
                _ => {}
            }
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                ..
            } = event
            {
                let app = tray.app_handle();
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.show();
                    let _ = window.set_focus();
                }
            }
        })
        .build(app)?;

    spawn_tray_refresh_loop(app.handle().clone());
    Ok(())
}

fn spawn_tray_refresh_loop(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        loop {
            let scan_res = tokio::task::spawn_blocking(|| {
                let sockets = portly_core::os::scan_listening_sockets_impl()?;
                let conflicts = portly_core::detect_port_conflicts(&sockets);
                Ok::<_, portly_core::CoreError>((sockets, conflicts))
            })
            .await;

            if let Ok(Ok((sockets, conflicts))) = scan_res {
                update_tray_from_sockets(&app, &sockets);
                let _ = app.emit("ports-updated", &sockets);
                for conflict in conflicts {
                    let payload = serde_json::json!({
                        "port": conflict.port,
                        "pids": conflict.distinct_pids,
                    });
                    let _ = app.emit("port-conflict-detected", payload);
                }
            }

            let refresh_secs = tokio::task::spawn_blocking(portly_core::load_config)
                .await
                .map(|cfg| cfg.auto_refresh_secs.max(2))
                .unwrap_or(2);
            tokio::time::sleep(Duration::from_secs(refresh_secs)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_socket(port: u16, proto: Protocol, name: Option<&str>) -> ListeningSocket {
        ListeningSocket {
            protocol: proto,
            local_address: "127.0.0.1".to_string(),
            local_port: port,
            pid: Some(1000 + u32::from(port)),
            pids: vec![1000 + u32::from(port)],
            process_name: name.map(ToOwned::to_owned),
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
    fn test_format_tray_tooltip() {
        assert_eq!(format_tray_tooltip(0), "Portly: 0 active ports");
        assert_eq!(format_tray_tooltip(1), "Portly: 1 active port");
        assert_eq!(format_tray_tooltip(14), "Portly: 14 active ports");
    }

    #[test]
    fn test_extract_web_ports_dedup_sort_and_filter() {
        let sockets = vec![
            make_socket(5173, Protocol::Tcp, Some("vite")),
            make_socket(5173, Protocol::Tcp, Some("vite")),
            make_socket(5432, Protocol::Tcp, Some("postgres")),
            make_socket(8080, Protocol::Udp, Some("quic")),
            make_socket(3000, Protocol::Tcp, None),
            make_socket(3000, Protocol::Tcp, Some("node")),
        ];

        let web_ports = extract_web_ports(&sockets);
        assert_eq!(
            web_ports,
            vec![
                TrayWebPort {
                    port: 3000,
                    label: "Open :3000 (node)".to_string(),
                },
                TrayWebPort {
                    port: 5173,
                    label: "Open :5173 (vite)".to_string(),
                },
            ]
        );
    }

    #[test]
    fn test_parse_web_port_menu_id() {
        assert_eq!(parse_web_port_menu_id("web_port:5173"), Some(5173));
        assert_eq!(parse_web_port_menu_id("web_port:invalid"), None);
        assert_eq!(parse_web_port_menu_id("show"), None);
    }
}
