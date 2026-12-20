// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use clap::Parser;
use portly_cli::{execute_cli_command, Cli};

mod commands;
mod tray;

fn main() {
    let args: Vec<String> = std::env::args().collect();

    // If subcommands or CLI flags (except 'gui') are provided, execute CLI headlessly
    if args.len() > 1 && args[1] != "gui" {
        let cli = Cli::parse();
        execute_cli_command(cli);
        return;
    }

    tauri::Builder::default()
        .setup(|app| {
            tray::setup_tray(app)?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::scan_ports,
            commands::detect_conflicts,
            commands::kill_process,
            commands::stop_container,
            commands::execute_action,
            commands::get_config,
            commands::save_config,
            commands::set_theme,
            commands::toggle_pin_port,
            commands::get_cli_link_status,
            commands::install_cli_link,
            commands::uninstall_cli_link
        ])
        .run(tauri::generate_context!())
        .expect("error while running portly desktop application");
}
