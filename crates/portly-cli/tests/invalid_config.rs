#[cfg(target_os = "linux")]
mod linux_invalid_config_cli_tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(label: &str) -> Self {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock before UNIX_EPOCH")
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "portly_cli_invalid_cfg_{label}_{}_{}",
                std::process::id(),
                unique
            ));
            fs::create_dir_all(&path).expect("create temp dir");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn test_cli_reports_invalid_config_and_never_overwrites_file() {
        let bin = env!("CARGO_BIN_EXE_portly-cli");
        let tmp = TempDirGuard::new("invalid_toml");
        let xdg = tmp.path().join(".config");
        let cfg_dir = xdg.join("portly");
        fs::create_dir_all(&cfg_dir).expect("create config dir");

        let cfg_path = cfg_dir.join("config.toml");
        let original = concat!(
            "preferred_editor = \"zed\"\n",
            "preferred_terminal = \"ghostty\"\n",
            "auto_refresh_secs = 5\n",
            "use_https = true\n",
            "pinned_ports = [3000, 8080]\n",
            "theme = \"Light\"\n",
        );
        fs::write(&cfg_path, original).expect("write invalid config.toml");

        // 1. `config path` still works so the user can locate the broken file.
        let path_out = Command::new(bin)
            .args(["config", "path"])
            .env("HOME", tmp.path())
            .env("XDG_CONFIG_HOME", &xdg)
            .output()
            .expect("run portly-cli config path");
        assert!(path_out.status.success());
        assert_eq!(
            String::from_utf8_lossy(&path_out.stdout).trim(),
            cfg_path.to_string_lossy()
        );

        // 2. `config` (default Show) and `--json config` must exit non-zero and report the parse error.
        for args in [vec!["config"], vec!["--json", "config", "show"]] {
            let show_out = Command::new(bin)
                .args(&args)
                .env("HOME", tmp.path())
                .env("XDG_CONFIG_HOME", &xdg)
                .output()
                .expect("run portly-cli config show");
            assert!(
                !show_out.status.success(),
                "{args:?} must exit non-zero on invalid config.toml"
            );
            let stderr = String::from_utf8_lossy(&show_out.stderr);
            assert!(
                stderr.contains("Invalid config file") && stderr.contains("Light"),
                "stderr should name invalid config and bad variant, got:\n{stderr}"
            );
        }

        // 3. Mutating commands (`pin`, `set-editor`, `set-terminal`, `set-refresh`, `unpin`) must fail
        //    and leave `config.toml` byte-for-byte identical.
        for args in [
            vec!["config", "pin", "9000"],
            vec!["config", "unpin", "3000"],
            vec!["config", "set-editor", "code"],
            vec!["config", "set-terminal", "kitty"],
            vec!["config", "set-refresh", "10"],
        ] {
            let mut_out = Command::new(bin)
                .args(&args)
                .env("HOME", tmp.path())
                .env("XDG_CONFIG_HOME", &xdg)
                .output()
                .expect("run mutating config command");
            assert!(
                !mut_out.status.success(),
                "{args:?} must refuse to overwrite invalid config.toml"
            );
            let stderr = String::from_utf8_lossy(&mut_out.stderr);
            assert!(
                stderr.contains("Invalid config file") && stderr.contains("Light"),
                "expected parse error on stderr for {args:?}, got:\n{stderr}"
            );
        }

        let after_bytes = fs::read(&cfg_path).expect("read config.toml bytes");
        assert_eq!(
            after_bytes,
            original.as_bytes(),
            "config.toml must remain byte-for-byte intact after failed config writes"
        );
    }

    #[test]
    fn test_cli_missing_config_loads_defaults_cleanly() {
        let bin = env!("CARGO_BIN_EXE_portly-cli");
        let tmp = TempDirGuard::new("missing");
        let xdg = tmp.path().join(".config");
        fs::create_dir_all(&xdg).expect("create xdg dir");

        let show_out = Command::new(bin)
            .args(["--json", "config"])
            .env("HOME", tmp.path())
            .env("XDG_CONFIG_HOME", &xdg)
            .output()
            .expect("run portly-cli --json config on missing file");
        assert!(
            show_out.status.success(),
            "missing config should succeed with defaults: stderr={}",
            String::from_utf8_lossy(&show_out.stderr)
        );
        let json: serde_json::Value =
            serde_json::from_slice(&show_out.stdout).expect("parse default config JSON");
        assert_eq!(json["theme"], "dark");
        assert_eq!(json["auto_refresh_secs"], 2);
        assert_eq!(json["pinned_ports"], serde_json::json!([]));
    }
}
