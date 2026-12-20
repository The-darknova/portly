#[cfg(target_os = "linux")]
mod linux_shared_socket_tests {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};

    #[test]
    fn test_prefork_shared_socket_reports_all_pids_deterministically_and_kill_frees_port() {
        let bin = env!("CARGO_BIN_EXE_portly-cli");

        // Spawn a Python pre-fork server: 1 master + 3 forked workers sharing one listening TCP FD.
        let script = r#"
import os, socket, sys, time
s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind(("127.0.0.1", 0))
s.listen(16)
port = s.getsockname()[1]
children = []
for _ in range(3):
    pid = os.fork()
    if pid == 0:
        time.sleep(60)
        os._exit(0)
    children.append(pid)
print(f"{port} {os.getpid()} " + " ".join(str(c) for c in children), flush=True)
time.sleep(60)
"#;

        let mut master = Command::new("python3")
            .args(["-c", script])
            .stdout(Stdio::piped())
            .spawn()
            .expect("failed to spawn pre-fork python3 server");

        let mut line = String::new();
        BufReader::new(master.stdout.take().unwrap())
            .read_line(&mut line)
            .expect("failed to read port and PIDs");
        let parts: Vec<u64> = line
            .split_whitespace()
            .map(|s| s.parse::<u64>().expect("parse int"))
            .collect();
        assert_eq!(parts.len(), 5, "expected port + 4 PIDs, got: {line}");
        let port = parts[0];
        let mut expected_pids = parts[1..].to_vec();
        expected_pids.sort_unstable();
        let expected_primary = expected_pids[0];

        // Run `portly-cli --json find <port>` 5 times: primary PID must be identical every time
        // and `pids` must contain all 4 holders.
        for run in 0..5 {
            let out = Command::new(bin)
                .args(["--json", "find", &port.to_string()])
                .output()
                .expect("run portly-cli --json find");
            assert!(out.status.success());
            let rows: Vec<serde_json::Value> =
                serde_json::from_slice(&out.stdout).expect("parse find JSON");
            assert_eq!(
                rows.len(),
                1,
                "run {run}: expected 1 shared socket row, got: {rows:?}"
            );
            assert_eq!(
                rows[0]["pid"].as_u64(),
                Some(expected_primary),
                "run {run}: primary PID must be deterministically the lowest/master PID"
            );
            let actual_pids: Vec<u64> = rows[0]["pids"]
                .as_array()
                .expect("pids array")
                .iter()
                .map(|v| v.as_u64().unwrap())
                .collect();
            assert_eq!(
                actual_pids, expected_pids,
                "run {run}: all 4 holders must be reported in pids"
            );
        }

        // Finding by a worker PID (not the primary/master) must also match the shared socket.
        let worker_pid = expected_pids[3];
        let worker_find = Command::new(bin)
            .args(["--json", "find", &worker_pid.to_string()])
            .output()
            .expect("run portly-cli --json find <worker_pid>");
        assert!(worker_find.status.success());
        let worker_rows: Vec<serde_json::Value> =
            serde_json::from_slice(&worker_find.stdout).expect("parse worker find JSON");
        assert!(
            worker_rows
                .iter()
                .any(|r| r["local_port"] == serde_json::json!(port)),
            "find by worker PID {worker_pid} should match shared socket on port {port}"
        );

        // `portly-cli kill <port>` must terminate all 4 holders and free the port.
        let kill_out = Command::new(bin)
            .args(["kill", &port.to_string()])
            .output()
            .expect("run portly-cli kill");
        assert!(
            kill_out.status.success(),
            "portly-cli kill failed: stdout={} stderr={}",
            String::from_utf8_lossy(&kill_out.stdout),
            String::from_utf8_lossy(&kill_out.stderr)
        );

        let _ = master.wait();

        let after = Command::new(bin)
            .args(["--json", "find", &port.to_string()])
            .output()
            .expect("run post-kill find");
        assert!(after.status.success());
        let after_rows: Vec<serde_json::Value> =
            serde_json::from_slice(&after.stdout).expect("parse post-kill JSON");
        assert!(
            after_rows.is_empty(),
            "port {port} must no longer be listening after portly kill: {after_rows:?}"
        );
    }

    #[test]
    fn test_reuseport_peers_all_reported_and_killed_by_port() {
        let bin = env!("CARGO_BIN_EXE_portly-cli");

        let script = r#"
import os, socket, time
s1 = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
s1.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s1.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEPORT, 1)
s1.bind(("127.0.0.1", 0))
s1.listen(8)
port = s1.getsockname()[1]

pid = os.fork()
if pid == 0:
    s1.close()
    s2 = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    s2.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    s2.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEPORT, 1)
    s2.bind(("127.0.0.1", port))
    s2.listen(8)
    print(f"READY {port} {os.getppid()} {os.getpid()}", flush=True)
    time.sleep(60)
    os._exit(0)
time.sleep(60)
"#;

        let mut master = Command::new("python3")
            .args(["-c", script])
            .stdout(Stdio::piped())
            .spawn()
            .expect("failed to spawn SO_REUSEPORT peers");

        let mut line = String::new();
        BufReader::new(master.stdout.take().unwrap())
            .read_line(&mut line)
            .expect("failed to read READY line");
        let tokens: Vec<&str> = line.split_whitespace().collect();
        assert_eq!(tokens.len(), 4, "unexpected output: {line}");
        assert_eq!(tokens[0], "READY");
        let port: u64 = tokens[1].parse().unwrap();
        let pid1: u64 = tokens[2].parse().unwrap();
        let pid2: u64 = tokens[3].parse().unwrap();

        let find_out = Command::new(bin)
            .args(["--json", "find", &port.to_string()])
            .output()
            .expect("run find on SO_REUSEPORT port");
        assert!(find_out.status.success());
        let rows: Vec<serde_json::Value> =
            serde_json::from_slice(&find_out.stdout).expect("parse JSON");
        let mut found_pids: Vec<u64> = rows.iter().filter_map(|r| r["pid"].as_u64()).collect();
        found_pids.sort_unstable();
        let mut expected = vec![pid1, pid2];
        expected.sort_unstable();
        assert_eq!(
            found_pids, expected,
            "both SO_REUSEPORT peer PIDs must be reported"
        );

        let kill_out = Command::new(bin)
            .args(["kill", &port.to_string()])
            .output()
            .expect("run kill on SO_REUSEPORT port");
        assert!(
            kill_out.status.success(),
            "kill on SO_REUSEPORT port failed: stderr={}",
            String::from_utf8_lossy(&kill_out.stderr)
        );
        let _ = master.wait();

        let after = Command::new(bin)
            .args(["--json", "find", &port.to_string()])
            .output()
            .expect("post-kill find");
        let after_rows: Vec<serde_json::Value> =
            serde_json::from_slice(&after.stdout).expect("parse post-kill JSON");
        assert!(
            after_rows.is_empty(),
            "port {port} must be free after killing SO_REUSEPORT peers"
        );
    }
}
