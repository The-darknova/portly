#[cfg(target_os = "linux")]
#[test]
fn test_cli_udp_list_default_vs_all_with_live_bound_and_connected_sockets() {
    use std::net::UdpSocket;
    use std::process::Command;

    let bin = env!("CARGO_BIN_EXE_portly-cli");

    let server = UdpSocket::bind("127.0.0.1:0").expect("bind UDP server socket");
    let server_port = server.local_addr().unwrap().port();

    let client = UdpSocket::bind("127.0.0.1:0").expect("bind UDP client socket");
    client
        .connect(("127.0.0.1", server_port))
        .expect("connect UDP client socket");
    let client_port = client.local_addr().unwrap().port();

    // 1. Default `list --proto udp --json` must show bound server as UNCONN and exclude connected client.
    let list_out = Command::new(bin)
        .args(["--json", "list", "--proto", "udp"])
        .output()
        .expect("run portly-cli --json list --proto udp");
    assert!(list_out.status.success());
    let list_rows: Vec<serde_json::Value> =
        serde_json::from_slice(&list_out.stdout).expect("parse list JSON");

    let server_row = list_rows
        .iter()
        .find(|r| r["local_port"] == serde_json::json!(server_port));
    assert!(
        server_row.is_some(),
        "bound UDP server port {server_port} should appear in default list"
    );
    assert_eq!(server_row.unwrap()["state"], serde_json::json!("UNCONN"));

    let client_row_default = list_rows
        .iter()
        .find(|r| r["local_port"] == serde_json::json!(client_port));
    assert!(
        client_row_default.is_none(),
        "connected UDP client port {client_port} must NOT appear in default list"
    );

    // 2. `find <client_port> --json` must return empty array for connected UDP client.
    let find_client = Command::new(bin)
        .args(["--json", "find", &client_port.to_string()])
        .output()
        .expect("run portly-cli --json find client_port");
    assert!(find_client.status.success());
    let find_rows: Vec<serde_json::Value> =
        serde_json::from_slice(&find_client.stdout).expect("parse find JSON");
    assert!(
        find_rows.is_empty(),
        "connected UDP client must not appear in find: {find_rows:?}"
    );

    // 3. `list --proto udp --all --json` must include both bound server (UNCONN) and connected client (ESTAB).
    let all_out = Command::new(bin)
        .args(["--json", "list", "--proto", "udp", "--all"])
        .output()
        .expect("run portly-cli --json list --proto udp --all");
    assert!(all_out.status.success());
    let all_rows: Vec<serde_json::Value> =
        serde_json::from_slice(&all_out.stdout).expect("parse list --all JSON");

    let server_row_all = all_rows
        .iter()
        .find(|r| r["local_port"] == serde_json::json!(server_port))
        .expect("bound UDP server should appear in list --all");
    assert_eq!(server_row_all["state"], serde_json::json!("UNCONN"));

    let client_row_all = all_rows
        .iter()
        .find(|r| r["local_port"] == serde_json::json!(client_port))
        .expect("connected UDP client should appear in list --all");
    assert_eq!(client_row_all["state"], serde_json::json!("ESTAB"));

    drop(client);
    drop(server);
}
