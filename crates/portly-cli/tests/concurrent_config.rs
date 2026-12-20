use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TEMP_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempConfigDir(PathBuf);

impl TempConfigDir {
    fn new(label: &str) -> Self {
        let seq = TEMP_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock before UNIX_EPOCH")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "portly_cli_concurrent_cfg_{label}_{}_{}_{}",
            std::process::id(),
            seq,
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

struct IsolatedConfigEnv {
    _tmp: TempConfigDir,
    portly_dir: PathBuf,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    home_dir: PathBuf,
    #[cfg(target_os = "linux")]
    xdg_config_home: PathBuf,
}

impl IsolatedConfigEnv {
    fn new(label: &str) -> Self {
        let tmp = TempConfigDir::new(label);

        #[cfg(target_os = "linux")]
        {
            let home_dir = tmp.path().to_path_buf();
            let xdg_config_home = home_dir.join(".config");
            fs::create_dir_all(&xdg_config_home).expect("create xdg dir");
            let portly_dir = xdg_config_home.join("portly");
            Self {
                _tmp: tmp,
                portly_dir,
                home_dir,
                xdg_config_home,
            }
        }

        #[cfg(target_os = "macos")]
        {
            let home_dir = tmp.path().to_path_buf();
            let portly_dir = home_dir
                .join("Library")
                .join("Application Support")
                .join("portly");
            Self {
                _tmp: tmp,
                portly_dir,
                home_dir,
            }
        }

        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            let portly_dir = tmp.path().join("portly");
            Self {
                _tmp: tmp,
                portly_dir,
            }
        }
    }

    fn apply(&self, cmd: &mut Command) {
        #[cfg(target_os = "linux")]
        {
            cmd.env_remove("PORTLY_CONFIG_DIR")
                .env("HOME", &self.home_dir)
                .env("XDG_CONFIG_HOME", &self.xdg_config_home);
        }

        #[cfg(target_os = "macos")]
        {
            cmd.env_remove("PORTLY_CONFIG_DIR")
                .env("HOME", &self.home_dir);
        }

        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            cmd.env("PORTLY_CONFIG_DIR", &self.portly_dir);
        }
    }
}

#[test]
fn test_portly_config_dir_env_override() {
    let bin = env!("CARGO_BIN_EXE_portly-cli");
    let tmp = TempConfigDir::new("env_override");
    let custom_dir = tmp.path().join("custom_portly_cfg");

    let path_output = Command::new(bin)
        .args(["config", "path"])
        .env("PORTLY_CONFIG_DIR", &custom_dir)
        .output()
        .expect("failed to run config path");
    assert!(path_output.status.success());
    let reported_path = PathBuf::from(String::from_utf8_lossy(&path_output.stdout).trim());
    assert_eq!(reported_path, custom_dir.join("config.toml"));

    let status = Command::new(bin)
        .args(["config", "set-editor", "helix"])
        .env("PORTLY_CONFIG_DIR", &custom_dir)
        .status()
        .expect("failed to run set-editor");
    assert!(status.success());

    let show = Command::new(bin)
        .args(["--json", "config", "show"])
        .env("PORTLY_CONFIG_DIR", &custom_dir)
        .output()
        .expect("failed to run config show");
    assert!(show.status.success());

    let parsed: serde_json::Value =
        serde_json::from_slice(&show.stdout).expect("valid JSON from config show");
    assert_eq!(parsed["preferred_editor"], serde_json::json!("helix"));
    assert!(custom_dir.join("config.toml").exists());
}

#[test]
fn test_multiprocess_concurrent_pins_and_settings_preserve_all_updates() {
    let bin = env!("CARGO_BIN_EXE_portly-cli");
    let env = IsolatedConfigEnv::new("multiprocess");

    // Verify isolation before performing any writes.
    let mut path_cmd = Command::new(bin);
    path_cmd.args(["config", "path"]);
    env.apply(&mut path_cmd);
    let path_output = path_cmd.output().expect("failed to run config path");
    assert!(path_output.status.success());
    let reported_path = PathBuf::from(String::from_utf8_lossy(&path_output.stdout).trim());
    assert_eq!(reported_path, env.portly_dir.join("config.toml"));

    // Seed editor and terminal settings first.
    for args in [
        ["config", "set-editor", "keepme"],
        ["config", "set-terminal", "keepterm"],
    ] {
        let mut cmd = Command::new(bin);
        cmd.args(args);
        env.apply(&mut cmd);
        let status = cmd.status().expect("failed to run seed config command");
        assert!(status.success(), "seed command {args:?} failed");
    }

    // Spawn 10 concurrent pin processes plus concurrent refresh update.
    let mut children = Vec::new();
    for i in 1..=10u16 {
        let port = (3000 + i).to_string();
        let mut cmd = Command::new(bin);
        cmd.args(["config", "pin", &port]);
        env.apply(&mut cmd);
        let child = cmd.spawn().expect("failed to spawn pin worker");
        children.push(child);
    }

    let mut refresh_cmd = Command::new(bin);
    refresh_cmd.args(["config", "set-refresh", "5"]);
    env.apply(&mut refresh_cmd);
    let refresh_worker = refresh_cmd
        .spawn()
        .expect("failed to spawn set-refresh worker");
    children.push(refresh_worker);

    for mut child in children {
        let status = child.wait().expect("failed to wait for worker");
        assert!(status.success(), "concurrent worker exited with {status}");
    }

    let mut show_cmd = Command::new(bin);
    show_cmd.args(["--json", "config", "show"]);
    env.apply(&mut show_cmd);
    let show = show_cmd.output().expect("failed to run config show");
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
    let stray_tmps: Vec<_> = fs::read_dir(&env.portly_dir)
        .expect("read portly config dir")
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(
        stray_tmps.is_empty(),
        "found stray .tmp files: {stray_tmps:?}"
    );
}
