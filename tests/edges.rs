mod common;

use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use axum::http::StatusCode;
use common::{call, test_app};
use serde_json::json;

#[tokio::test]
async fn test_recovery_route_is_registered_as_pending() {
    let (status, value) = call(
        test_app(),
        "POST",
        "/api/error-handling/test-recovery",
        Some(json!({"tool_name": "nmap", "error_type": "timeout", "target": "127.0.0.1"})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_IMPLEMENTED);
    assert_eq!(
        value,
        json!({
            "error": "Not implemented in hexstrike-rs yet: /api/error-handling/test-recovery",
            "success": false,
            "not_implemented": true,
        })
    );
}

fn spawn_server(args: &[&str]) -> Child {
    Command::new(env!("CARGO_BIN_EXE_hexstrike"))
        .args(args)
        .env_remove("HEXSTRIKE_HOST")
        .env_remove("HEXSTRIKE_PORT")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

fn health(host: &str, port: u16) -> bool {
    let Ok(mut stream) = TcpStream::connect((host, port)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    if stream
        .write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .is_err()
    {
        return false;
    }
    let mut response = String::new();
    stream.read_to_string(&mut response).is_ok() && response.starts_with("HTTP/1.1 200")
}

fn wait_for_health(server: &mut Child, hosts: &[&str], port: u16) {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        assert!(
            server.try_wait().unwrap().is_none(),
            "server exited before answering"
        );
        if hosts.iter().any(|host| health(host, port)) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "server did not answer /health in time"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn terminate(server: &mut Child) -> String {
    assert!(
        Command::new("kill")
            .args(["-TERM", &server.id().to_string()])
            .status()
            .unwrap()
            .success()
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = server.try_wait().unwrap() {
            assert_eq!(status.code(), Some(0), "unclean shutdown");
            break;
        }
        assert!(Instant::now() < deadline, "server ignored SIGTERM");
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut stderr = String::new();
    if let Some(mut pipe) = server.stderr.take() {
        let _ = pipe.read_to_string(&mut stderr);
    }
    stderr
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

#[test]
fn serve_accepts_localhost_as_host() {
    let port = free_port();
    let mut server = spawn_server(&["serve", "--host", "localhost", "--port", &port.to_string()]);
    wait_for_health(&mut server, &["127.0.0.1", "::1"], port);
    let stderr = terminate(&mut server);
    assert!(stderr.contains("listening on"), "{stderr}");
}

#[test]
fn serve_accepts_a_bare_ipv6_host() {
    let Ok(probe) = TcpListener::bind("[::1]:0") else {
        eprintln!("skipping serve_accepts_a_bare_ipv6_host: cannot bind [::1]:0 on this host");
        return;
    };
    let port = probe.local_addr().unwrap().port();
    drop(probe);
    let mut server = spawn_server(&["serve", "--host", "::1", "--port", &port.to_string()]);
    wait_for_health(&mut server, &["::1"], port);
    let stderr = terminate(&mut server);
    assert!(stderr.contains("listening on"), "{stderr}");
}

#[test]
fn flags_without_the_serve_word_still_start_the_server() {
    let port = free_port();
    let mut server = spawn_server(&["--host", "127.0.0.1", "--port", &port.to_string()]);
    wait_for_health(&mut server, &["127.0.0.1"], port);
    terminate(&mut server);
}

#[test]
fn bind_failure_keeps_exit_one_and_the_cannot_bind_message() {
    let blocker = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = blocker.local_addr().unwrap().port();
    let output = Command::new(env!("CARGO_BIN_EXE_hexstrike"))
        .args(["serve", "--host", "127.0.0.1", "--port", &port.to_string()])
        .env_remove("HEXSTRIKE_HOST")
        .env_remove("HEXSTRIKE_PORT")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("cannot bind"), "{stderr}");
}
