use clap::{CommandFactory, Parser, Subcommand};
use colored::*;
use comfy_table::modifiers::UTF8_ROUND_CORNERS;
use comfy_table::presets::UTF8_FULL;
use comfy_table::{Cell, Color, Row, Table};
use portly_core::socket::ListeningSocket;
use std::thread::sleep;
use std::time::Duration;

#[derive(Parser, Debug)]
#[command(name = "portly", author, version, about = "Cross-platform port and process manager", long_about = None)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Commands>,

    /// Emit output in JSON format
    #[arg(short, long, global = true)]
    pub json: bool,
}

#[derive(Subcommand, Debug, Clone)]
pub enum Commands {
    /// List all active listening ports
    List {
        /// Filter by protocol (tcp or udp)
        #[arg(short, long)]
        proto: Option<String>,

        /// Include connected UDP client sockets and non-listening TCP sockets
        #[arg(short, long)]
        all: bool,
    },
    /// Continuously watch active listening ports in the terminal
    Watch {
        /// Polling interval in seconds (default: 2)
        #[arg(short, long, default_value = "2")]
        interval: u64,

        /// Filter by protocol (tcp or udp)
        #[arg(short, long)]
        proto: Option<String>,
    },
    /// Find a listening port or process by number or name
    Find {
        /// Port number or process name query
        target: String,
    },
    /// Terminate the process listening on a specified port
    Kill {
        /// Port number to terminate
        port: u16,

        /// Force termination (SIGKILL)
        #[arg(short, long)]
        force: bool,

        /// Use privilege escalation (pkexec / UAC) if needed
        #[arg(short = 'e', long)]
        escalate: bool,
    },
    /// Open the listening service in default browser
    Open {
        /// Port number to open (optional: auto-detects active web services if omitted)
        port: Option<u16>,

        /// Use HTTPS instead of HTTP
        #[arg(long, conflicts_with = "http")]
        https: bool,

        /// Use HTTP even when use_https is enabled in config
        #[arg(long, conflicts_with = "https")]
        http: bool,
    },
    /// Display or open working directory of process listening on port
    Cwd {
        /// Port number
        port: u16,

        /// Open working directory in an external terminal
        #[arg(short, long)]
        terminal: bool,

        /// Open working directory in preferred code editor (cursor, code, zed)
        #[arg(short, long)]
        editor: bool,

        /// Open working directory in file manager
        #[arg(short, long)]
        reveal: bool,
    },
    /// Generate shell auto-completion script
    Completions {
        /// Target shell (bash, zsh, fish, powershell, elvish)
        shell: clap_complete::Shell,
    },
    /// Detect and report conflicting or colliding listening ports
    Conflicts,
    /// View or update Portly persistent configuration
    Config {
        #[command(subcommand)]
        action: Option<ConfigAction>,
    },
    /// Link or inspect the `portly` command on your system PATH
    InstallCli {
        /// Only check and print current CLI link status without modifying PATH
        #[arg(long)]
        status: bool,
    },
    /// Remove a Portly-managed CLI link or user PATH entry
    UninstallCli,
    /// Launch the desktop GUI
    Gui,
}

#[derive(Subcommand, Debug, Clone)]
pub enum ConfigAction {
    /// Show current configuration values
    Show,
    /// Print the filesystem path to config.toml
    Path,
    /// Set preferred code editor (cursor, code, zed, subl)
    SetEditor { editor: String },
    /// Set preferred terminal emulator (ghostty, kitty, alacritty, wt.exe)
    SetTerminal { terminal: String },
    /// Set default polling refresh interval in seconds
    SetRefresh { interval: u64 },
    /// Set default HTTPS usage (true/false)
    SetHttps {
        #[arg(action = clap::ArgAction::Set)]
        enabled: bool,
    },
    /// Pin a port to the top of the list
    Pin { port: u16 },
    /// Unpin a port
    Unpin { port: u16 },
}

pub fn execute_cli_command(cli: Cli) {
    match cli.command.unwrap_or(Commands::List {
        proto: None,
        all: false,
    }) {
        Commands::List { proto, all } => {
            handle_list(cli.json, proto, all);
        }
        Commands::Watch { interval, proto } => {
            handle_watch(interval, proto);
        }
        Commands::Find { target } => {
            handle_find(cli.json, &target);
        }
        Commands::Kill {
            port,
            force,
            escalate,
        } => {
            handle_kill(port, force, escalate);
        }
        Commands::Open { port, https, http } => {
            handle_open(port, https, http);
        }
        Commands::Cwd {
            port,
            terminal,
            editor,
            reveal,
        } => {
            handle_cwd(port, terminal, editor, reveal);
        }
        Commands::Completions { shell } => {
            let mut cmd = Cli::command();
            clap_complete::generate(shell, &mut cmd, "portly", &mut std::io::stdout());
        }
        Commands::Conflicts => {
            handle_conflicts(cli.json);
        }
        Commands::Config { action } => {
            handle_config(action, cli.json);
        }
        Commands::InstallCli { status } => {
            handle_install_cli(status, cli.json);
        }
        Commands::UninstallCli => {
            handle_uninstall_cli(cli.json);
        }
        Commands::Gui => {
            handle_gui();
        }
    }
}

const GUI_SPAWN_GUARD_ENV: &str = "PORTLY_GUI_SPAWNED";

/// Returns true when two paths refer to the same underlying executable file,
/// resolving symlinks (including chained symlinks) and comparing filesystem
/// device/inode identity on Unix (which also catches hardlinks).
pub(crate) fn is_same_executable(a: &std::path::Path, b: &std::path::Path) -> bool {
    let canon_a = std::fs::canonicalize(a).unwrap_or_else(|_| a.to_path_buf());
    let canon_b = std::fs::canonicalize(b).unwrap_or_else(|_| b.to_path_buf());

    if cfg!(target_os = "windows") {
        if canon_a
            .to_string_lossy()
            .eq_ignore_ascii_case(&canon_b.to_string_lossy())
        {
            return true;
        }
    } else if canon_a == canon_b {
        return true;
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(meta_a), Ok(meta_b)) = (std::fs::metadata(&canon_a), std::fs::metadata(&canon_b))
        {
            if meta_a.dev() == meta_b.dev() && meta_a.ino() == meta_b.ino() {
                return true;
            }
        }
    }

    false
}

/// When the bundled `bin/portly.exe` CLI shim is invoked as `portly` with no arguments,
/// launch the sibling desktop GUI executable if present. Standalone `portly-cli` skips this.
pub fn maybe_launch_bundled_gui() -> bool {
    if std::env::var_os(GUI_SPAWN_GUARD_ENV).is_some() {
        return false;
    }

    let args: Vec<String> = std::env::args().collect();
    if args.len() > 1 {
        return false;
    }

    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let is_portly_shim = exe
        .file_stem()
        .and_then(|s| s.to_str())
        .map(|s| s.eq_ignore_ascii_case("portly"))
        .unwrap_or(false);
    if !is_portly_shim {
        return false;
    }

    if let Some(gui_exe) = find_sibling_gui_executable(&exe) {
        if spawn_detached_gui(&gui_exe).is_ok() {
            return true;
        }
    }
    false
}

fn find_sibling_gui_executable(current_exe: &std::path::Path) -> Option<std::path::PathBuf> {
    let bin_name = if cfg!(target_os = "windows") {
        "portly.exe"
    } else {
        "portly"
    };

    let resolved_exe =
        std::fs::canonicalize(current_exe).unwrap_or_else(|_| current_exe.to_path_buf());
    let mut dirs_to_check = Vec::new();
    if let Some(parent) = resolved_exe.parent() {
        dirs_to_check.push(parent.to_path_buf());
        // Bundled layout on Windows: <INSTDIR>\bin\portly.exe -> <INSTDIR>\portly.exe
        if let Some(install_root) = parent.parent() {
            dirs_to_check.push(install_root.to_path_buf());
        }
    }

    for dir in dirs_to_check {
        let candidate = dir.join(bin_name);
        if candidate.is_file() && !is_same_executable(&candidate, &resolved_exe) {
            return Some(candidate);
        }
    }
    None
}

pub(crate) fn find_path_gui_executable_in_candidates<I>(
    current_exe: &std::path::Path,
    candidates: I,
) -> Option<std::path::PathBuf>
where
    I: IntoIterator<Item = std::path::PathBuf>,
{
    candidates
        .into_iter()
        .find(|candidate| candidate.is_file() && !is_same_executable(candidate, current_exe))
}

fn find_path_gui_executable(current_exe: &std::path::Path) -> Option<std::path::PathBuf> {
    let candidates = which::which_all("portly").ok()?;
    find_path_gui_executable_in_candidates(current_exe, candidates)
}

fn spawn_detached_gui(gui_exe: &std::path::Path) -> std::io::Result<()> {
    let mut cmd = std::process::Command::new(gui_exe);
    cmd.env(GUI_SPAWN_GUARD_ENV, "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    cmd.spawn()?;
    Ok(())
}

pub fn handle_gui() {
    if std::env::var_os(GUI_SPAWN_GUARD_ENV).is_some() {
        eprintln!(
            "{}: Portly Desktop GUI binary was not found alongside this CLI (recursive launch prevented).",
            "Notice".yellow().bold()
        );
        std::process::exit(1);
    }

    let current_exe = std::env::current_exe().ok();

    if let Some(ref exe) = current_exe {
        if let Some(gui_exe) = find_sibling_gui_executable(exe) {
            match spawn_detached_gui(&gui_exe) {
                Ok(()) => {
                    println!("Launching Portly Desktop GUI...");
                    return;
                }
                Err(e) => {
                    eprintln!(
                        "{}: {}",
                        "Failed to launch Portly Desktop GUI".red().bold(),
                        e
                    );
                    std::process::exit(1);
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        if std::process::Command::new("open")
            .args(["-a", "Portly"])
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
        {
            println!("Launching Portly Desktop GUI...");
            return;
        }
    }

    if let Some(ref exe) = current_exe {
        if let Some(path_gui) = find_path_gui_executable(exe) {
            if std::process::Command::new(&path_gui)
                .arg("gui")
                .env(GUI_SPAWN_GUARD_ENV, "1")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .is_ok()
            {
                println!("Launching Portly Desktop GUI...");
                return;
            }
        }
    }

    eprintln!(
        "{}: Portly Desktop GUI binary was not found alongside this CLI.",
        "Notice".yellow().bold()
    );
    std::process::exit(1);
}

pub fn handle_install_cli(status_only: bool, json: bool) {
    let result = if status_only {
        Ok(portly_core::get_cli_link_status())
    } else {
        portly_core::install_cli_link()
    };

    match result {
        Ok(status) => print_cli_link_status(&status, json),
        Err(e) => {
            eprintln!("{}: {}", "Failed to install CLI link".red().bold(), e);
            std::process::exit(1);
        }
    }
}

pub fn handle_uninstall_cli(json: bool) {
    match portly_core::uninstall_cli_link() {
        Ok(status) => print_cli_link_status(&status, json),
        Err(e) => {
            eprintln!("{}: {}", "Failed to uninstall CLI link".red().bold(), e);
            std::process::exit(1);
        }
    }
}

fn print_cli_link_status(status: &portly_core::CliLinkStatus, json: bool) {
    if json {
        println!("{}", serde_json::to_string_pretty(status).unwrap());
        return;
    }

    let state_label = match status.state {
        portly_core::CliLinkState::Linked => "Linked".green().bold(),
        portly_core::CliLinkState::SystemManaged => "System Managed".cyan().bold(),
        portly_core::CliLinkState::LinkedNotInPath => "Linked (Not in PATH)".yellow().bold(),
        portly_core::CliLinkState::NotLinked => "Not Linked".red().bold(),
    };

    println!("{}: {}", "CLI Status".bold(), state_label);
    println!("{}: {}", "Source Binary".bold(), status.source_executable);
    if let Some(ref link_path) = status.link_path {
        println!("{}: {}", "Link Target".bold(), link_path);
    }
    if let Some(ref active) = status.active_on_path {
        println!("{}: {}", "Active on PATH".bold(), active);
    }
    println!("{}", status.message);
}

pub fn handle_list(json: bool, proto_filter: Option<String>, include_all: bool) {
    let scan_res = if include_all {
        portly_core::os::scan_all_sockets_impl()
    } else {
        portly_core::os::scan_listening_sockets_impl()
    };
    let sockets = match scan_res {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{}: {}", "Error scanning sockets".red().bold(), e);
            std::process::exit(1);
        }
    };

    let filtered: Vec<ListeningSocket> = sockets
        .into_iter()
        .filter(|s| {
            if let Some(ref p) = proto_filter {
                let p_str = format!("{:?}", s.protocol).to_lowercase();
                p_str == p.to_lowercase()
            } else {
                true
            }
        })
        .collect();

    if json {
        println!("{}", serde_json::to_string_pretty(&filtered).unwrap());
    } else {
        render_table(&filtered);
    }
}

pub fn handle_watch(interval_secs: u64, proto_filter: Option<String>) {
    println!("{}", "Watching listening ports (Ctrl+C to stop)...".cyan());
    loop {
        // Clear terminal screen using ANSI escape sequence
        print!("\x1B[2J\x1B[1;1H");
        println!(
            "{} - Refreshing every {}s (Ctrl+C to quit)\n",
            "Portly Live Monitor".green().bold(),
            interval_secs
        );
        handle_list(false, proto_filter.clone(), false);
        sleep(Duration::from_secs(interval_secs.max(1)));
    }
}

pub fn handle_find(json: bool, target: &str) {
    let sockets = match portly_core::os::scan_listening_sockets_impl() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{}: {}", "Error scanning sockets".red().bold(), e);
            std::process::exit(1);
        }
    };

    let q = target.to_lowercase();
    let matches: Vec<ListeningSocket> = sockets
        .into_iter()
        .filter(|s| {
            s.local_port.to_string() == target
                || s.process_name
                    .as_deref()
                    .map(|n| n.to_lowercase().contains(&q))
                    .unwrap_or(false)
                || s.all_pids().into_iter().any(|p| p.to_string() == target)
                || s.container
                    .as_ref()
                    .map(|c| {
                        c.name.to_lowercase().contains(&q)
                            || c.id.to_lowercase().contains(&q)
                            || c.runtime.to_string().contains(&q)
                            || c.image
                                .as_deref()
                                .map(|img| img.to_lowercase().contains(&q))
                                .unwrap_or(false)
                    })
                    .unwrap_or(false)
        })
        .collect();

    if json {
        println!("{}", serde_json::to_string_pretty(&matches).unwrap());
    } else if matches.is_empty() {
        println!(
            "{}",
            format!("No listening sockets found matching '{target}'").yellow()
        );
    } else {
        render_table(&matches);
    }
}

pub fn handle_conflicts(json: bool) {
    let sockets = match portly_core::os::scan_listening_sockets_impl() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{}: {}", "Error scanning sockets".red().bold(), e);
            std::process::exit(1);
        }
    };

    let conflicts = portly_core::detect_port_conflicts(&sockets);

    if json {
        println!("{}", serde_json::to_string_pretty(&conflicts).unwrap());
    } else if conflicts.is_empty() {
        println!(
            "{}",
            "✓ No port conflicts detected across active sockets."
                .green()
                .bold()
        );
    } else {
        println!(
            "{}: Found {} port conflict(s) across active sockets!\n",
            "WARNING".red().bold(),
            conflicts.len()
        );
        for c in &conflicts {
            println!(
                "• Port {} ({:?}) - Competing PIDs: {:?}",
                c.port.to_string().yellow().bold(),
                c.protocol,
                c.distinct_pids
            );
            for s in &c.sockets {
                println!(
                    "    - Address: {:<15} | Process: {:<15} | PID: {:?}",
                    s.local_address,
                    s.process_name.as_deref().unwrap_or("-"),
                    s.pid
                );
            }
        }
    }
}

fn collect_port_target_pids(sockets: &[ListeningSocket], port: u16) -> Vec<u32> {
    let raw: Vec<u32> = sockets
        .iter()
        .filter(|s| s.local_port == port)
        .flat_map(|s| s.all_pids())
        .collect();
    portly_core::normalize_associated_pids(&raw)
}

fn wait_until_port_is_free(port: u16, timeout: Duration) -> Option<Vec<u32>> {
    let start = std::time::Instant::now();
    loop {
        if let Ok(sockets) = portly_core::os::scan_listening_sockets_impl() {
            let remaining_sockets: Vec<&ListeningSocket> =
                sockets.iter().filter(|s| s.local_port == port).collect();
            if remaining_sockets.is_empty() {
                return None;
            }
            if start.elapsed() >= timeout {
                let raw: Vec<u32> = remaining_sockets
                    .into_iter()
                    .flat_map(|s| s.all_pids())
                    .collect();
                return Some(portly_core::normalize_associated_pids(&raw));
            }
        } else if start.elapsed() >= timeout {
            return None;
        }
        sleep(Duration::from_millis(50));
    }
}

fn terminate_target_pid(
    pid: u32,
    force: bool,
    escalate: bool,
) -> Result<(), portly_core::CoreError> {
    match portly_core::killer::terminate_process(pid, force) {
        Ok(()) => Ok(()),
        Err(portly_core::CoreError::PermissionDenied(_)) if escalate => {
            println!("Unprivileged termination denied for PID {pid}. Retrying with elevation...");
            portly_core::killer::terminate_with_elevation(pid, force)
        }
        Err(e) => Err(e),
    }
}

pub fn handle_kill(port: u16, force: bool, escalate: bool) {
    let sockets = match portly_core::os::scan_listening_sockets_impl() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{}: {}", "Error scanning sockets".red().bold(), e);
            std::process::exit(1);
        }
    };

    let matching: Vec<&ListeningSocket> = sockets.iter().filter(|s| s.local_port == port).collect();

    if matching.is_empty() {
        eprintln!(
            "{}: No process found listening on port {}",
            "Error".red().bold(),
            port
        );
        std::process::exit(1);
    }

    if let Some(container) = matching.iter().find_map(|s| s.container.as_ref()) {
        let action_verb = if force { "Force killing" } else { "Stopping" };
        println!(
            "{} {} container {} ({}) on port {}...",
            action_verb,
            container.runtime.to_string().cyan(),
            container.name.bold(),
            container.id.magenta(),
            port.to_string().green()
        );

        match portly_core::stop_container(container.runtime, &container.id, force) {
            Ok(()) => {
                println!("{}", "Container stopped successfully.".green().bold());
                return;
            }
            Err(e) => {
                eprintln!("{}: {}", "Failed to stop container".red().bold(), e);
                std::process::exit(1);
            }
        }
    }

    let target_pids = collect_port_target_pids(&sockets, port);

    if target_pids.is_empty() {
        eprintln!(
            "{}: Found port {} but could not determine PID (elevated process?)",
            "Error".red().bold(),
            port
        );
        std::process::exit(1);
    }

    for &pid in &target_pids {
        if let Err(e) = portly_core::killer::validate_pid(pid) {
            eprintln!("{}: {}", "Failed to terminate process".red().bold(), e);
            std::process::exit(1);
        }
    }

    if target_pids.len() == 1 {
        let pid = target_pids[0];
        let proc_name = matching[0].process_name.as_deref().unwrap_or("unknown");
        println!(
            "Terminating process {} (PID: {}) on port {}...",
            proc_name.bold(),
            pid.to_string().cyan(),
            port.to_string().green()
        );
    } else {
        let pid_list = target_pids
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        println!(
            "Terminating {} processes holding port {} (PIDs: {})...",
            target_pids.len().to_string().bold(),
            port.to_string().green(),
            pid_list.cyan()
        );
    }

    let mut errors: Vec<(u32, portly_core::CoreError)> = Vec::new();
    for &pid in &target_pids {
        let res = match terminate_target_pid(pid, force, escalate) {
            Ok(()) => Ok(()),
            // A worker process may have already exited when its master was signaled first.
            Err(portly_core::CoreError::ProcessNotFound(_)) => Ok(()),
            Err(e) => Err(e),
        };
        if let Err(err) = res {
            errors.push((pid, err));
        }
    }

    if !errors.is_empty() {
        for (pid, err) in &errors {
            match err {
                portly_core::CoreError::StillRunning {
                    pid,
                    signal,
                    waited_ms,
                } => {
                    if force {
                        eprintln!(
                            "{}: Process {} is still running after {} (waited {}ms).",
                            "Failed to terminate process".red().bold(),
                            pid,
                            signal,
                            waited_ms
                        );
                    } else {
                        eprintln!(
                            "{}: Process {} is still running after {} (waited {}ms). Retry with --force (-f) to send SIGKILL.",
                            "Failed to terminate process".red().bold(),
                            pid,
                            signal,
                            waited_ms
                        );
                    }
                }
                portly_core::CoreError::PermissionDenied(pid) => {
                    eprintln!(
                        "{}: Permission denied when terminating PID {}. Retry with --escalate (-e) to use elevated privileges.",
                        "Failed to terminate process".red().bold(),
                        pid
                    );
                }
                other => {
                    eprintln!(
                        "{} (PID {}): {}",
                        "Failed to terminate process".red().bold(),
                        pid,
                        other
                    );
                }
            }
        }
        std::process::exit(1);
    }

    if let Some(remaining) = wait_until_port_is_free(port, Duration::from_secs(2)) {
        let rem_str = if remaining.is_empty() {
            "unknown/elevated".to_string()
        } else {
            remaining
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        };
        eprintln!(
            "{}: Port {} is still listening (remaining PIDs: {}). Retry with --force (-f) if processes ignore SIGTERM.",
            "Failed to free port".red().bold(),
            port,
            rem_str
        );
        std::process::exit(1);
    }

    if target_pids.len() == 1 {
        println!("{}", "Process terminated successfully.".green().bold());
    } else {
        println!(
            "{}",
            format!(
                "All {} processes terminated; port {} is now free.",
                target_pids.len(),
                port
            )
            .green()
            .bold()
        );
    }
}

pub fn handle_open(port: Option<u16>, https: bool, http: bool) {
    let target_port = match port {
        Some(p) => p,
        None => {
            let sockets = portly_core::os::scan_listening_sockets_impl().unwrap_or_default();
            let detected_web = sockets
                .iter()
                .find(|s| {
                    s.protocol == portly_core::Protocol::Tcp
                        && portly_core::is_web_port(s.local_port)
                })
                .or_else(|| {
                    sockets
                        .iter()
                        .find(|s| portly_core::is_web_port(s.local_port))
                });

            if let Some(sock) = detected_web {
                println!(
                    "No port specified. Detected active web service on port {} ({})",
                    sock.local_port.to_string().cyan().bold(),
                    sock.process_name.as_deref().unwrap_or("unknown")
                );
                sock.local_port
            } else if let Some(first_sock) = sockets.iter().find(|s| s.local_port > 1024) {
                println!(
                    "No port specified. Detected active service on port {} ({})",
                    first_sock.local_port.to_string().cyan().bold(),
                    first_sock.process_name.as_deref().unwrap_or("unknown")
                );
                first_sock.local_port
            } else {
                eprintln!(
                    "{}: No active listening web ports found. Specify a port: 'portly open <PORT>'",
                    "Notice".yellow().bold()
                );
                return;
            }
        }
    };

    if let Ok(sockets) = portly_core::os::scan_listening_sockets_impl() {
        let is_listening = sockets.iter().any(|s| s.local_port == target_port);
        if !is_listening {
            println!(
                "{}: No active process detected listening on port {}. If your server is not running, the browser may report 'Connection refused'.",
                "Note".yellow().bold(),
                target_port.to_string().yellow()
            );
        }
    }

    let protocol_override = if https {
        Some("https")
    } else if http {
        Some("http")
    } else {
        None
    };
    let cfg = portly_core::load_config();
    let use_https = portly_core::actions::resolve_use_https(protocol_override, cfg.use_https);
    let url = portly_core::actions::build_browser_url(target_port, use_https);

    println!("Opening {} in default browser...", url.green().bold());
    if let Err(e) = portly_core::actions::open_in_browser(target_port, use_https) {
        eprintln!("{}: {}", "Failed to open browser".red().bold(), e);
        std::process::exit(1);
    }
}

pub fn handle_cwd(port: u16, terminal: bool, editor: bool, reveal: bool) {
    let sockets = match portly_core::os::scan_listening_sockets_impl() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{}: {}", "Error scanning sockets".red().bold(), e);
            std::process::exit(1);
        }
    };

    let target_sock = sockets.into_iter().find(|s| s.local_port == port);

    let Some(sock) = target_sock else {
        eprintln!(
            "{}: No process found listening on port {}",
            "Error".red().bold(),
            port
        );
        std::process::exit(1);
    };

    let Some(cwd) = sock.cwd else {
        eprintln!(
            "{}: Could not determine working directory for port {}",
            "Error".red().bold(),
            port
        );
        std::process::exit(1);
    };

    println!("Working directory: {}", cwd.cyan().bold());

    let cfg = portly_core::load_config();
    let mut had_error = false;

    if terminal {
        if let Err(e) = portly_core::actions::open_directory_in_terminal(
            &cwd,
            cfg.preferred_terminal.as_deref(),
        ) {
            eprintln!("{}: {}", "Failed to open terminal".red().bold(), e);
            had_error = true;
        }
    }

    if editor {
        if let Err(e) =
            portly_core::actions::open_directory_in_editor(&cwd, cfg.preferred_editor.as_deref())
        {
            eprintln!("{}: {}", "Failed to open code editor".red().bold(), e);
            had_error = true;
        }
    }

    if reveal {
        if let Err(e) = portly_core::actions::open_directory_in_file_manager(&cwd) {
            eprintln!("{}: {}", "Failed to reveal directory".red().bold(), e);
            had_error = true;
        }
    }

    if had_error {
        std::process::exit(1);
    }
}

pub fn format_process_with_metrics(socket: &ListeningSocket) -> String {
    let name = socket.process_name.as_deref().unwrap_or("-");
    match (socket.memory_bytes, socket.cpu_usage) {
        (Some(mem), Some(cpu)) => {
            let mem_mb = mem as f64 / (1024.0 * 1024.0);
            format!("{name} ({mem_mb:.1} MB, {cpu:.1}%)")
        }
        (Some(mem), None) => {
            let mem_mb = mem as f64 / (1024.0 * 1024.0);
            format!("{name} ({mem_mb:.1} MB)")
        }
        (None, Some(cpu)) => format!("{name} ({cpu:.1}%)"),
        (None, None) => name.to_string(),
    }
}

pub fn format_pids_column(socket: &ListeningSocket) -> String {
    let pids = socket.all_pids();
    match pids.len() {
        0 => "-".to_string(),
        1 => pids[0].to_string(),
        2..=4 => pids
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(", "),
        n => {
            let head = pids[..3]
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            format!("{head} (+{})", n - 3)
        }
    }
}

pub fn format_process_column(socket: &ListeningSocket) -> String {
    let base = format_process_with_metrics(socket);
    if let Some(ref c) = socket.container {
        if base == "-" || base == c.name {
            format!("[{}] {}", c.runtime, c.name)
        } else {
            format!("{base} [{}: {}]", c.runtime, c.name)
        }
    } else {
        base
    }
}

pub fn render_table(sockets: &[ListeningSocket]) {
    let mut table = Table::new();
    table
        .load_preset(UTF8_FULL)
        .apply_modifier(UTF8_ROUND_CORNERS)
        .set_header(vec![
            Cell::new("Proto").fg(Color::Cyan),
            Cell::new("State").fg(Color::DarkCyan),
            Cell::new("Port").fg(Color::Green),
            Cell::new("Process").fg(Color::Yellow),
            Cell::new("PID").fg(Color::Magenta),
            Cell::new("User").fg(Color::White),
            Cell::new("Working Directory (CWD)").fg(Color::Blue),
            Cell::new("Address"),
        ]);

    for s in sockets {
        let proto = format!("{:?}", s.protocol).to_uppercase();
        let state = s.state.as_str();
        let port = s.local_port.to_string();
        let process_display = format_process_column(s);
        let pid = format_pids_column(s);
        let user = s.user.as_deref().unwrap_or("-");
        let cwd = s.cwd.as_deref().unwrap_or("-");
        let addr = &s.local_address;

        let user_cell = if user == "root" || user == "root/system" {
            Cell::new(user).fg(Color::Red)
        } else {
            Cell::new(user).fg(Color::White)
        };

        table.add_row(Row::from(vec![
            Cell::new(proto),
            Cell::new(state).fg(Color::DarkCyan),
            Cell::new(port).fg(Color::Green),
            Cell::new(process_display).fg(Color::Yellow),
            Cell::new(pid).fg(Color::Magenta),
            user_cell,
            Cell::new(cwd),
            Cell::new(addr),
        ]));
    }

    println!("{table}");
}

pub fn handle_config(action: Option<ConfigAction>, json: bool) {
    let config_path = portly_core::get_config_path();

    match action.unwrap_or(ConfigAction::Show) {
        ConfigAction::Show => {
            let config = match portly_core::try_load_config() {
                Ok(cfg) => cfg,
                Err(e) => {
                    eprintln!("{}: {}", "Failed to load config".red().bold(), e);
                    eprintln!(
                        "{}: Fix or remove the invalid config file before modifying settings.",
                        "Hint".yellow().bold()
                    );
                    std::process::exit(1);
                }
            };
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&config).unwrap_or_default()
                );
            } else {
                println!("{}: {}", "Config Path".cyan().bold(), config_path.display());
                println!(
                    "{}: {}",
                    "Preferred Editor".bold(),
                    config
                        .preferred_editor
                        .as_deref()
                        .unwrap_or("auto-detect (cursor, code, zed)")
                );
                println!(
                    "{}: {}",
                    "Preferred Terminal".bold(),
                    config
                        .preferred_terminal
                        .as_deref()
                        .unwrap_or("auto-detect (ghostty, kitty, alacritty)")
                );
                println!(
                    "{}: {}s",
                    "Refresh Interval".bold(),
                    config.auto_refresh_secs
                );
                println!("{}: {}", "Use HTTPS Default".bold(), config.use_https);
                println!(
                    "{}: {:?}",
                    "Pinned Ports".bold(),
                    if config.pinned_ports.is_empty() {
                        "none".to_string()
                    } else {
                        format!("{:?}", config.pinned_ports)
                    }
                );
            }
        }
        ConfigAction::Path => {
            println!("{}", config_path.display());
        }
        ConfigAction::SetEditor { editor } => {
            if let Err(e) = portly_core::update_config(|cfg| {
                cfg.preferred_editor = Some(editor.clone());
            }) {
                eprintln!("{}: {}", "Failed to save config".red().bold(), e);
                std::process::exit(1);
            }
            println!("Preferred editor updated to: {}", editor.green().bold());
        }
        ConfigAction::SetTerminal { terminal } => {
            if let Err(e) = portly_core::update_config(|cfg| {
                cfg.preferred_terminal = Some(terminal.clone());
            }) {
                eprintln!("{}: {}", "Failed to save config".red().bold(), e);
                std::process::exit(1);
            }
            println!("Preferred terminal updated to: {}", terminal.green().bold());
        }
        ConfigAction::SetRefresh { interval } => {
            if let Err(e) = portly_core::update_config(|cfg| {
                cfg.auto_refresh_secs = interval;
            }) {
                eprintln!("{}: {}", "Failed to save config".red().bold(), e);
                std::process::exit(1);
            }
            println!(
                "Refresh interval updated to: {}s",
                interval.to_string().green().bold()
            );
        }
        ConfigAction::SetHttps { enabled } => {
            if let Err(e) = portly_core::update_config(|cfg| {
                cfg.use_https = enabled;
            }) {
                eprintln!("{}: {}", "Failed to save config".red().bold(), e);
                std::process::exit(1);
            }
            println!(
                "HTTPS default set to: {}",
                enabled.to_string().green().bold()
            );
        }
        ConfigAction::Pin { port } => {
            if let Err(e) = portly_core::update_config(|cfg| {
                if !cfg.pinned_ports.contains(&port) {
                    cfg.pinned_ports.push(port);
                }
            }) {
                eprintln!("{}: {}", "Failed to save config".red().bold(), e);
                std::process::exit(1);
            }
            println!("Pinned port {}", port.to_string().green().bold());
        }
        ConfigAction::Unpin { port } => {
            if let Err(e) = portly_core::update_config(|cfg| {
                cfg.pinned_ports.retain(|&p| p != port);
            }) {
                eprintln!("{}: {}", "Failed to save config".red().bold(), e);
                std::process::exit(1);
            }
            println!("Unpinned port {}", port.to_string().yellow().bold());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cli_parses_install_and_uninstall_commands() {
        let install_cli = Cli::try_parse_from(["portly", "install-cli"]).unwrap();
        assert!(matches!(
            install_cli.command,
            Some(Commands::InstallCli { status: false })
        ));

        let status_cli =
            Cli::try_parse_from(["portly", "--json", "install-cli", "--status"]).unwrap();
        assert!(status_cli.json);
        assert!(matches!(
            status_cli.command,
            Some(Commands::InstallCli { status: true })
        ));

        let uninstall_cli = Cli::try_parse_from(["portly", "uninstall-cli"]).unwrap();
        assert!(matches!(
            uninstall_cli.command,
            Some(Commands::UninstallCli)
        ));

        let gui_cli = Cli::try_parse_from(["portly", "gui"]).unwrap();
        assert!(matches!(gui_cli.command, Some(Commands::Gui)));

        let list_all_cli = Cli::try_parse_from(["portly", "list", "--proto", "udp", "--all"])
            .expect("parse list --all");
        assert!(matches!(
            list_all_cli.command,
            Some(Commands::List {
                proto: Some(ref p),
                all: true
            }) if p == "udp"
        ));
    }

    #[test]
    fn test_cli_parses_open_https_and_http_flags() {
        let default_open = Cli::try_parse_from(["portly", "open", "3000"]).unwrap();
        assert!(matches!(
            default_open.command,
            Some(Commands::Open {
                port: Some(3000),
                https: false,
                http: false
            })
        ));

        let https_open = Cli::try_parse_from(["portly", "open", "3000", "--https"]).unwrap();
        assert!(matches!(
            https_open.command,
            Some(Commands::Open {
                port: Some(3000),
                https: true,
                http: false
            })
        ));

        let http_open = Cli::try_parse_from(["portly", "open", "3000", "--http"]).unwrap();
        assert!(matches!(
            http_open.command,
            Some(Commands::Open {
                port: Some(3000),
                https: false,
                http: true
            })
        ));

        assert!(
            Cli::try_parse_from(["portly", "open", "3000", "--https", "--http"]).is_err(),
            "--https and --http must conflict"
        );
    }

    #[test]
    fn test_cli_command_debug_assert() {
        Cli::command().debug_assert();
    }

    #[test]
    fn test_cli_parses_config_set_https_and_rejects_invalid_values() {
        let enable_cli =
            Cli::try_parse_from(["portly", "config", "set-https", "true"]).expect("parse true");
        assert!(matches!(
            enable_cli.command,
            Some(Commands::Config {
                action: Some(ConfigAction::SetHttps { enabled: true })
            })
        ));

        let disable_cli =
            Cli::try_parse_from(["portly", "config", "set-https", "false"]).expect("parse false");
        assert!(matches!(
            disable_cli.command,
            Some(Commands::Config {
                action: Some(ConfigAction::SetHttps { enabled: false })
            })
        ));

        let missing_err = Cli::try_parse_from(["portly", "config", "set-https"])
            .expect_err("missing value for set-https must fail");
        assert_eq!(
            missing_err.kind(),
            clap::error::ErrorKind::MissingRequiredArgument
        );

        let invalid_err = Cli::try_parse_from(["portly", "config", "set-https", "notabool"])
            .expect_err("invalid boolean for set-https must fail");
        assert_eq!(invalid_err.kind(), clap::error::ErrorKind::InvalidValue);
    }

    #[test]
    fn test_cli_parses_and_generates_completions() {
        let completions_cli =
            Cli::try_parse_from(["portly", "completions", "bash"]).expect("parse completions bash");
        assert!(matches!(
            completions_cli.command,
            Some(Commands::Completions {
                shell: clap_complete::Shell::Bash
            })
        ));

        let mut cmd = Cli::command();
        let mut buf = Vec::new();
        clap_complete::generate(clap_complete::Shell::Bash, &mut cmd, "portly", &mut buf);
        let script = String::from_utf8(buf).expect("completion output should be valid UTF-8");
        assert!(!script.is_empty(), "completion script should not be empty");
        assert!(
            script.contains("set-https"),
            "completion script should include set-https subcommand"
        );
    }

    #[test]
    fn test_format_process_with_metrics_and_json_fields() {
        let sock = ListeningSocket {
            protocol: portly_core::Protocol::Tcp,
            local_address: "127.0.0.1".to_string(),
            local_port: 5173,
            pid: Some(4321),
            pids: vec![4321],
            process_name: Some("vite".to_string()),
            process_path: Some("/usr/bin/vite".to_string()),
            cwd: Some("/tmp/app".to_string()),
            user: Some("danny".to_string()),
            state: "LISTEN".to_string(),
            is_elevated: false,
            parent_pid: Some(4000),
            process_tree: vec![
                portly_core::ProcessAncestor {
                    pid: 1000,
                    name: "zsh".to_string(),
                },
                portly_core::ProcessAncestor {
                    pid: 4000,
                    name: "npm".to_string(),
                },
            ],
            memory_bytes: Some(50 * 1024 * 1024),
            cpu_usage: Some(2.5),
            container: None,
        };

        assert_eq!(format_process_with_metrics(&sock), "vite (50.0 MB, 2.5%)");

        let json = serde_json::to_value(&sock).unwrap();
        assert_eq!(json["parent_pid"], 4000);
        assert_eq!(json["memory_bytes"], 50 * 1024 * 1024);
        assert_eq!(json["cpu_usage"], 2.5);
        assert_eq!(json["process_tree"].as_array().unwrap().len(), 2);
        assert_eq!(json["pids"], serde_json::json!([4321]));
        assert!(
            json.get("container").is_none(),
            "non-container rows should omit container field in JSON"
        );
    }

    #[test]
    fn test_format_pids_column_and_collect_port_target_pids() {
        let mut sock = ListeningSocket {
            protocol: portly_core::Protocol::Tcp,
            local_address: "127.0.0.1".to_string(),
            local_port: 18090,
            pid: Some(9958),
            pids: vec![9958, 9959, 9960, 9961],
            process_name: Some("python3".to_string()),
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
        };
        assert_eq!(format_pids_column(&sock), "9958, 9959, 9960, 9961");

        sock.pids.push(9962);
        assert_eq!(format_pids_column(&sock), "9958, 9959, 9960 (+2)");

        let sock2 = ListeningSocket {
            pid: Some(9963),
            pids: vec![9963],
            ..sock.clone()
        };
        assert_eq!(
            collect_port_target_pids(&[sock, sock2], 18090),
            vec![9958, 9959, 9960, 9961, 9962, 9963]
        );
    }

    #[test]
    fn test_format_process_column_and_json_for_container_socket() {
        let sock = ListeningSocket {
            protocol: portly_core::Protocol::Tcp,
            local_address: "0.0.0.0".to_string(),
            local_port: 8080,
            pid: None,
            pids: Vec::new(),
            process_name: Some("web-app".to_string()),
            process_path: None,
            cwd: None,
            user: Some("docker".to_string()),
            state: "LISTEN".to_string(),
            is_elevated: false,
            parent_pid: None,
            process_tree: Vec::new(),
            memory_bytes: None,
            cpu_usage: None,
            container: Some(portly_core::ContainerInfo {
                runtime: portly_core::ContainerRuntime::Docker,
                id: "18472c5bfd07".to_string(),
                name: "web-app".to_string(),
                image: Some("nginx:alpine".to_string()),
                container_port: Some(80),
            }),
        };

        assert_eq!(format_process_column(&sock), "[docker] web-app");

        let json = serde_json::to_value(&sock).unwrap();
        assert_eq!(json["container"]["runtime"], "docker");
        assert_eq!(json["container"]["name"], "web-app");
        assert_eq!(json["container"]["id"], "18472c5bfd07");
        assert_eq!(json["container"]["container_port"], 80);
    }

    #[cfg(unix)]
    #[test]
    fn test_terminate_target_pid_does_not_escalate_on_missing_or_still_running() {
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};

        // Nonexistent PID must return ProcessNotFound without invoking elevation even when escalate=true.
        let mut short_lived = Command::new("true")
            .spawn()
            .expect("failed to spawn short-lived child");
        let exited_pid = short_lived.id();
        let _ = short_lived.wait();

        for escalate in [false, true] {
            let err = terminate_target_pid(exited_pid, false, escalate)
                .expect_err("exited PID must fail with ProcessNotFound");
            assert!(
                matches!(err, portly_core::CoreError::ProcessNotFound(p) if p == exited_pid),
                "expected ProcessNotFound({exited_pid}) for escalate={escalate}, got: {err:?}"
            );
        }

        // SIGTERM-ignoring process must report StillRunning without escalating, then yield to force=true.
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

        let err = terminate_target_pid(child_pid, false, false)
            .expect_err("SIGTERM-ignoring child must fail with StillRunning");
        assert!(
            matches!(
                err,
                portly_core::CoreError::StillRunning {
                    pid,
                    signal: "SIGTERM",
                    ..
                } if pid == child_pid
            ),
            "expected StillRunning after SIGTERM, got: {err:?}"
        );
        assert!(child.try_wait().expect("poll child").is_none());

        terminate_target_pid(child_pid, true, false)
            .expect("force=true (SIGKILL) must terminate SIGTERM-ignoring child");
        let _ = child.wait();
    }

    #[cfg(unix)]
    #[test]
    fn test_gui_executable_identity_rejects_symlinks_chained_symlinks_and_hardlinks() {
        use std::os::unix::fs::symlink;
        use std::time::{SystemTime, UNIX_EPOCH};

        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "portly_gui_identity_test_{}_{}",
            std::process::id(),
            unique
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let current = std::env::current_exe().unwrap();
        let direct_link = dir.join("portly");
        symlink(&current, &direct_link).unwrap();

        let chained_link = dir.join("portly_chained");
        symlink(&direct_link, &chained_link).unwrap();

        let distinct_bin = dir.join("portly_distinct");
        std::fs::write(&distinct_bin, "#!/bin/sh\nexit 0\n").unwrap();

        // Hardlink to a file in the same temp dir (guaranteed same filesystem).
        let hardlink_target = dir.join("cli_copy");
        std::fs::write(&hardlink_target, "#!/bin/sh\nexit 0\n").unwrap();
        let hardlink = dir.join("portly_hardlink");
        std::fs::hard_link(&hardlink_target, &hardlink).unwrap();

        assert!(is_same_executable(&current, &direct_link));
        assert!(is_same_executable(&current, &chained_link));
        assert!(is_same_executable(&hardlink_target, &hardlink));
        assert!(!is_same_executable(&current, &distinct_bin));

        // PATH candidate resolution skips symlinks to self and picks distinct binary later on PATH.
        assert_eq!(
            find_path_gui_executable_in_candidates(
                &current,
                vec![direct_link.clone(), chained_link.clone()]
            ),
            None
        );
        assert_eq!(
            find_path_gui_executable_in_candidates(
                &current,
                vec![direct_link, chained_link, distinct_bin.clone()]
            ),
            Some(distinct_bin)
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
