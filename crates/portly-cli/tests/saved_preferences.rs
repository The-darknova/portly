#[cfg(target_os = "linux")]
mod linux_saved_preferences_tests {
    use std::fs;
    use std::net::TcpListener;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::thread;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(label: &str) -> Self {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock before UNIX_EPOCH")
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "portly_prefs_test_{label}_{}_{}",
                std::process::id(),
                unique
            ));
            fs::create_dir_all(&path).expect("failed to create temp test dir");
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

    fn write_executable(path: &Path, content: &str) {
        fs::write(path, content).expect("failed to write shim");
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("failed to chmod shim");
    }

    fn wait_for_file(path: &Path) -> String {
        for _ in 0..40 {
            if let Ok(content) = fs::read_to_string(path) {
                if !content.trim().is_empty() {
                    return content;
                }
            }
            thread::sleep(Duration::from_millis(25));
        }
        panic!("timed out waiting for log file {}", path.display());
    }

    #[test]
    fn test_cli_honors_preferred_editor_terminal_and_use_https() {
        let bin = env!("CARGO_BIN_EXE_portly-cli");
        let tmp = TempDirGuard::new("honors_prefs");
        let xdg = tmp.path().join(".config");
        let fakebin = tmp.path().join("fakebin");
        fs::create_dir_all(&xdg).expect("create xdg dir");
        fs::create_dir_all(&fakebin).expect("create fakebin dir");

        let editor_log = tmp.path().join("editor.log");
        let term_log = tmp.path().join("terminal.log");
        let browser_log = tmp.path().join("browser.log");

        // Create shim executables in fakebin and set PATH exclusively to fakebin
        // so desktop apps are never launched and only our configured shims run.
        write_executable(
            &fakebin.join("myeditor"),
            &format!("#!/bin/sh\necho \"$1\" > '{}'\n", editor_log.display()),
        );
        write_executable(
            &fakebin.join("myterm"),
            &format!("#!/bin/sh\npwd > '{}'\n", term_log.display()),
        );
        write_executable(
            &fakebin.join("xdg-open"),
            &format!("#!/bin/sh\necho \"$1\" > '{}'\n", browser_log.display()),
        );

        let portly_cfg_dir = xdg.join("portly");
        fs::create_dir_all(&portly_cfg_dir).expect("create portly config dir");
        fs::write(
            portly_cfg_dir.join("config.toml"),
            "preferred_editor = \"myeditor\"\npreferred_terminal = \"myterm\"\nuse_https = true\n",
        )
        .expect("write config.toml");

        // Bind an ephemeral TCP listener owned by this test process so `cwd` resolves our CWD.
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
        let port = listener.local_addr().unwrap().port();
        let expected_cwd = std::env::current_dir()
            .expect("current_dir")
            .canonicalize()
            .expect("canonicalize cwd");

        // 1. `portly cwd <port> --editor` must launch `myeditor` with the listener's CWD.
        let editor_out = Command::new(bin)
            .args(["cwd", &port.to_string(), "--editor"])
            .env("HOME", tmp.path())
            .env("XDG_CONFIG_HOME", &xdg)
            .env("PATH", &fakebin)
            .output()
            .expect("run portly-cli cwd --editor");
        assert!(
            editor_out.status.success(),
            "cwd --editor failed: stderr={}",
            String::from_utf8_lossy(&editor_out.stderr)
        );
        let logged_editor_arg = PathBuf::from(wait_for_file(&editor_log).trim())
            .canonicalize()
            .expect("canonicalize logged editor arg");
        assert_eq!(logged_editor_arg, expected_cwd);

        // 2. `portly cwd <port> --terminal` must launch `myterm` with CWD set to the listener's CWD.
        let term_out = Command::new(bin)
            .args(["cwd", &port.to_string(), "--terminal"])
            .env("HOME", tmp.path())
            .env("XDG_CONFIG_HOME", &xdg)
            .env("PATH", &fakebin)
            .output()
            .expect("run portly-cli cwd --terminal");
        assert!(
            term_out.status.success(),
            "cwd --terminal failed: stderr={}",
            String::from_utf8_lossy(&term_out.stderr)
        );
        let logged_term_cwd = PathBuf::from(wait_for_file(&term_log).trim())
            .canonicalize()
            .expect("canonicalize logged terminal cwd");
        assert_eq!(logged_term_cwd, expected_cwd);

        // 3. `portly open <port>` must honor `use_https = true` from config.toml.
        let open_https = Command::new(bin)
            .args(["open", &port.to_string()])
            .env("HOME", tmp.path())
            .env("XDG_CONFIG_HOME", &xdg)
            .env("PATH", &fakebin)
            .output()
            .expect("run portly-cli open");
        assert!(
            open_https.status.success(),
            "open failed: stderr={}",
            String::from_utf8_lossy(&open_https.stderr)
        );
        assert_eq!(
            wait_for_file(&browser_log).trim(),
            format!("https://localhost:{port}")
        );

        // 4. `portly open <port> --http` must override `use_https = true`.
        let _ = fs::remove_file(&browser_log);
        let open_http = Command::new(bin)
            .args(["open", &port.to_string(), "--http"])
            .env("HOME", tmp.path())
            .env("XDG_CONFIG_HOME", &xdg)
            .env("PATH", &fakebin)
            .output()
            .expect("run portly-cli open --http");
        assert!(open_http.status.success());
        assert_eq!(
            wait_for_file(&browser_log).trim(),
            format!("http://localhost:{port}")
        );

        drop(listener);
    }

    #[test]
    fn test_cli_cwd_exits_nonzero_when_editor_or_terminal_unavailable() {
        let bin = env!("CARGO_BIN_EXE_portly-cli");
        let tmp = TempDirGuard::new("missing_apps");
        let xdg = tmp.path().join(".config");
        let empty_bin = tmp.path().join("emptybin");
        fs::create_dir_all(&xdg).expect("create xdg dir");
        fs::create_dir_all(&empty_bin).expect("create emptybin dir");

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
        let port = listener.local_addr().unwrap().port();

        let editor_fail = Command::new(bin)
            .args(["cwd", &port.to_string(), "--editor"])
            .env("HOME", tmp.path())
            .env("XDG_CONFIG_HOME", &xdg)
            .env("PATH", &empty_bin)
            .output()
            .expect("run portly-cli cwd --editor with empty PATH");
        assert!(
            !editor_fail.status.success(),
            "cwd --editor must exit non-zero when no editor is found"
        );

        let term_fail = Command::new(bin)
            .args(["cwd", &port.to_string(), "--terminal"])
            .env("HOME", tmp.path())
            .env("XDG_CONFIG_HOME", &xdg)
            .env("PATH", &empty_bin)
            .output()
            .expect("run portly-cli cwd --terminal with empty PATH");
        assert!(
            !term_fail.status.success(),
            "cwd --terminal must exit non-zero when no terminal is found"
        );

        drop(listener);
    }
}
