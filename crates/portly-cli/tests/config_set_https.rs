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
            "portly_cli_config_test_{label}_{}_{}",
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

fn portly_cli_bin() -> &'static str {
    env!("CARGO_BIN_EXE_portly-cli")
}

#[cfg(target_os = "linux")]
#[test]
fn test_cli_config_set_https_persists_true_and_false() {
    let tmp = TempConfigDir::new("set_https");
    let config_file = tmp.path().join("portly").join("config.toml");

    // Set use_https = true
    let set_true = Command::new(portly_cli_bin())
        .args(["config", "set-https", "true"])
        .env("XDG_CONFIG_HOME", tmp.path())
        .output()
        .expect("failed to run portly-cli config set-https true");
    assert!(
        set_true.status.success(),
        "set-https true failed: stdout={} stderr={}",
        String::from_utf8_lossy(&set_true.stdout),
        String::from_utf8_lossy(&set_true.stderr)
    );

    let toml_true = fs::read_to_string(&config_file).expect("config.toml should be written");
    assert!(
        toml_true.contains("use_https = true"),
        "expected use_https = true in config.toml, got:\n{toml_true}"
    );

    let show_true = Command::new(portly_cli_bin())
        .args(["--json", "config", "show"])
        .env("XDG_CONFIG_HOME", tmp.path())
        .output()
        .expect("failed to run portly-cli --json config show");
    assert!(show_true.status.success());
    let json_true: serde_json::Value =
        serde_json::from_slice(&show_true.stdout).expect("valid JSON from config show");
    assert_eq!(json_true["use_https"], serde_json::json!(true));

    // Set use_https = false
    let set_false = Command::new(portly_cli_bin())
        .args(["config", "set-https", "false"])
        .env("XDG_CONFIG_HOME", tmp.path())
        .output()
        .expect("failed to run portly-cli config set-https false");
    assert!(
        set_false.status.success(),
        "set-https false failed: stdout={} stderr={}",
        String::from_utf8_lossy(&set_false.stdout),
        String::from_utf8_lossy(&set_false.stderr)
    );

    let toml_false = fs::read_to_string(&config_file).expect("config.toml should exist");
    assert!(
        toml_false.contains("use_https = false"),
        "expected use_https = false in config.toml, got:\n{toml_false}"
    );

    let show_false = Command::new(portly_cli_bin())
        .args(["--json", "config", "show"])
        .env("XDG_CONFIG_HOME", tmp.path())
        .output()
        .expect("failed to run portly-cli --json config show");
    assert!(show_false.status.success());
    let json_false: serde_json::Value =
        serde_json::from_slice(&show_false.stdout).expect("valid JSON from config show");
    assert_eq!(json_false["use_https"], serde_json::json!(false));
}

#[test]
fn test_cli_config_set_https_rejects_missing_and_invalid_values() {
    let tmp = TempConfigDir::new("set_https_invalid");

    let missing = Command::new(portly_cli_bin())
        .args(["config", "set-https"])
        .env("XDG_CONFIG_HOME", tmp.path())
        .output()
        .expect("failed to run portly-cli config set-https");
    assert_eq!(
        missing.status.code(),
        Some(2),
        "missing argument should exit with clap error code 2"
    );

    let invalid = Command::new(portly_cli_bin())
        .args(["config", "set-https", "maybe"])
        .env("XDG_CONFIG_HOME", tmp.path())
        .output()
        .expect("failed to run portly-cli config set-https maybe");
    assert_eq!(
        invalid.status.code(),
        Some(2),
        "invalid boolean argument should exit with clap error code 2"
    );
}

#[test]
fn test_cli_completions_bash_succeeds() {
    let output = Command::new(portly_cli_bin())
        .args(["completions", "bash"])
        .output()
        .expect("failed to run portly-cli completions bash");
    assert!(
        output.status.success(),
        "completions bash failed: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("set-https"),
        "bash completion output should include set-https"
    );
}
