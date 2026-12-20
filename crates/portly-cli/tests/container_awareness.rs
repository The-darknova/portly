#[cfg(target_os = "linux")]
mod linux_container_cli_tests {
    use std::fs;
    use std::net::TcpListener;
    use std::os::unix::fs::PermissionsExt;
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
                "portly_container_cli_test_{label}_{}_{}",
                std::process::id(),
                unique
            ));
            fs::create_dir_all(&path).expect("failed to create temp dir");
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

    fn write_executable(path: &Path, body: &str) {
        fs::write(path, body).expect("write shim");
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("chmod shim");
    }

    #[test]
    fn test_cli_detects_container_and_stops_via_runtime_shim() {
        let bin = env!("CARGO_BIN_EXE_portly-cli");
        let tmp = TempDirGuard::new("docker_shim");
        let fakebin = tmp.path().join("bin");
        fs::create_dir_all(&fakebin).expect("create fakebin");

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
        let port = listener.local_addr().unwrap().port();
        let stop_log = tmp.path().join("docker_calls.log");

        write_executable(
            &fakebin.join("docker"),
            &format!(
                "#!/bin/sh\nif [ \"$1\" = \"ps\" ]; then\n  printf 'a1b2c3d4e5f600001111222233334444\\tmy-api-container\\tnginx:alpine\\t127.0.0.1:{port}->80/tcp\\n'\n  exit 0\nfi\necho \"$@\" >> '{}'\nexit 0\n",
                stop_log.display()
            ),
        );

        // 1. `portly-cli --json find <port>` includes container metadata.
        let find_out = Command::new(bin)
            .args(["--json", "find", &port.to_string()])
            .env("PATH", &fakebin)
            .output()
            .expect("run portly-cli --json find");
        assert!(find_out.status.success());
        let rows: Vec<serde_json::Value> =
            serde_json::from_slice(&find_out.stdout).expect("parse find JSON");
        let matched = rows
            .iter()
            .find(|r| r["local_port"] == serde_json::json!(port))
            .expect("port should be found");
        assert_eq!(matched["container"]["runtime"], "docker");
        assert_eq!(matched["container"]["name"], "my-api-container");
        assert_eq!(matched["container"]["id"], "a1b2c3d4e5f6");
        assert_eq!(matched["container"]["container_port"], 80);

        // 2. `portly-cli find my-api-container` matches by container name.
        let find_by_name = Command::new(bin)
            .args(["find", "my-api-container"])
            .env("PATH", &fakebin)
            .output()
            .expect("run portly-cli find by container name");
        assert!(find_by_name.status.success());
        let table = String::from_utf8_lossy(&find_by_name.stdout);
        assert!(
            table.contains("my-api-container"),
            "table output should contain container name:\n{table}"
        );

        // 3. `portly-cli kill <port>` invokes `docker stop -- a1b2c3d4e5f6` and exits 0.
        let kill_out = Command::new(bin)
            .args(["kill", &port.to_string()])
            .env("PATH", &fakebin)
            .output()
            .expect("run portly-cli kill");
        assert!(
            kill_out.status.success(),
            "kill failed: stderr={}",
            String::from_utf8_lossy(&kill_out.stderr)
        );

        // 4. `portly-cli kill <port> --force` invokes `docker kill -- a1b2c3d4e5f6`.
        let force_out = Command::new(bin)
            .args(["kill", &port.to_string(), "--force"])
            .env("PATH", &fakebin)
            .output()
            .expect("run portly-cli kill --force");
        assert!(force_out.status.success());

        let logged = fs::read_to_string(&stop_log).expect("docker stop log should exist");
        let lines: Vec<&str> = logged.lines().collect();
        assert_eq!(
            lines,
            vec!["stop -- a1b2c3d4e5f6", "kill -- a1b2c3d4e5f6"],
            "expected graceful stop then forced kill invocations"
        );

        drop(listener);
    }

    #[test]
    fn test_cli_degrades_gracefully_without_runtime_or_with_failing_daemon() {
        let bin = env!("CARGO_BIN_EXE_portly-cli");
        let tmp = TempDirGuard::new("no_runtime");
        let empty_bin = tmp.path().join("empty");
        let failing_bin = tmp.path().join("failing");
        fs::create_dir_all(&empty_bin).expect("create empty bin");
        fs::create_dir_all(&failing_bin).expect("create failing bin");

        write_executable(
            &failing_bin.join("docker"),
            "#!/bin/sh\necho 'Cannot connect to the Docker daemon' >&2\nexit 1\n",
        );

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
        let port = listener.local_addr().unwrap().port();

        for path_dir in [&empty_bin, &failing_bin] {
            let out = Command::new(bin)
                .args(["--json", "find", &port.to_string()])
                .env("PATH", path_dir)
                .output()
                .expect("run portly-cli --json find");
            assert!(out.status.success());
            let rows: Vec<serde_json::Value> =
                serde_json::from_slice(&out.stdout).expect("parse find JSON");
            let row = rows
                .iter()
                .find(|r| r["local_port"] == serde_json::json!(port))
                .expect("listener should still be discovered");
            assert!(
                row.get("container").is_none(),
                "non-container row should omit container field: {row}"
            );
        }

        drop(listener);
    }
}
