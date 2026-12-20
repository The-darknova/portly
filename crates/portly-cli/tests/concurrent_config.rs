use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

struct TempConfigDir(PathBuf);

impl TempConfigDir {
    fn new(label: &str) -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock before UNIX_EPOCH")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "portly_cli_concurrent_cfg_{label}_{}_{}",
            std::process::id(),
            unique
        ));
        fs::create_dir_all(&path).expect("failed to create temp config dir");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempConfigDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn test_multiprocess_concurrent_pins_and_settings_preserve_all_updates() {
    let bin = env!("CARGO_BIN_EXE_portly-cli");
    let tmp = TempConfigDir::new("multiprocess");
    let xdg = tmp.path().join(".config");
    fs::create_dir_all(&xdg).expect("create xdg dir");

    // Seed editor and terminal settings first.
    for args in [
        ["config", "set-editor", "keepme"],
        ["config", "set-terminal", "keepterm"],
    ] {
        let status = Command::new(bin)
            .args(args)
            .env("HOME", tmp.path())
            .env("XDG_CONFIG_HOME", &xdg)
            .status()
            .expect("failed to run seed config command");
        assert!(status.success(), "seed command {args:?} failed");
    }

    // Spawn 10 concurrent pin processes plus concurrent refresh update.
    let mut children = Vec::new();
    for i in 1..=10u16 {
        let port = (3000 + i).to_string();
        let child = Command::new(bin)
            .args(["config", "pin", &port])
            .env("HOME", tmp.path())
            .env("XDG_CONFIG_HOME", &xdg)
            .spawn()
            .expect("failed to spawn pin worker");
        children.push(child);
    }

    let refresh_worker = Command::new(bin)
        .args(["config", "set-refresh", "5"])
        .env("HOME", tmp.path())
        .env("XDG_CONFIG_HOME", &xdg)
        .spawn()
        .expect("failed to spawn set-refresh worker");
    children.push(refresh_worker);

    for mut child in children {
        let status = child.wait().expect("failed to wait for worker");
        assert!(status.success(), "concurrent worker exited with {status}");
    }

    let show = Command::new(bin)
        .args(["--json", "config", "show"])
        .env("HOME", tmp.path())
        .env("XDG_CONFIG_HOME", &xdg)
        .output()
        .expect("failed to run config show");
    assert!(show.status.success());

    let parsed: serde_json::Value =
        serde_json::from_slice(&show.stdout).expect("valid JSON from config show");
    assert_eq!(parsed["preferred_editor"], serde_json::json!("keepme"));
    assert_eq!(parsed["preferred_terminal"], serde_json::json!("keepterm"));
    assert_eq!(parsed["auto_refresh_secs"], serde_json::json!(5));

    let mut pins: Vec<u64> = parsed["pinned_ports"]
        .as_array()
        .expect("pinned_ports should be an array")
        .iter()
        .map(|v| v.as_u64().expect("pin should be integer"))
        .collect();
    pins.sort_unstable();
    let expected: Vec<u64> = (3001..=3010).collect();
    assert_eq!(pins, expected, "all 10 concurrent pins must survive");

    // Ensure no leftover .tmp files exist in config directory.
    let portly_dir = xdg.join("portly");
    let stray_tmps: Vec<_> = fs::read_dir(&portly_dir)
        .expect("read portly config dir")
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(
        stray_tmps.is_empty(),
        "found stray .tmp files: {stray_tmps:?}"
    );
}
