#[allow(dead_code)]
mod common;

use std::{
    fs,
    io::{Read, Write},
    net::TcpStream,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

use axum::http::StatusCode;
use common::call;
use hexstrike::{App, config::Config, tools};
use serde_json::{Value, json};

const ECHO_STUB: &str = r#"#!/bin/sh
printf 'PWD:%s\n' "$PWD"
printf 'ARGC:%s\n' "$#"
for a in "$@"; do
    printf 'ARG:%s\n' "$a"
done
printf 'STDIN:\n'
cat
"#;

fn make_temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "hexstrike-direct-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn install_stub(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, ECHO_STUB).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn direct_app(bin_dir: &Path) -> Arc<App> {
    let config = Config {
        files_dir: bin_dir.to_path_buf(),
        search_path: Some(vec![
            bin_dir.to_path_buf(),
            PathBuf::from("/usr/bin"),
            PathBuf::from("/bin"),
        ]),
        ..Config::default()
    };
    Arc::new(App::with_tools(config, tools::TOOLS_JSON))
}

#[tokio::test]
async fn five_piped_routes_pass_argv_and_stdin_without_shell_injection() {
    let dir = make_temp_dir("piped");
    for tool in ["anew", "hakrawler", "qsreplace", "rpcclient", "uro"] {
        install_stub(&dir, tool);
    }
    let sentinel = dir.join("pwned");
    let app = direct_app(&dir);

    let payloads = [
        "' ; id ; '".to_string(),
        format!("x' ; touch {} ; '", sentinel.display()),
    ];

    for payload in &payloads {
        // anew
        let (status, val) = call(
            app.clone(),
            "POST",
            "/api/tools/anew",
            Some(json!({"input_data": payload, "output_file": payload})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "anew: {val}");
        assert_eq!(val["return_code"], 0);
        let out = val["stdout"].as_str().unwrap();
        assert!(out.contains(&format!("ARG:{payload}\n")), "anew out: {out}");
        assert!(
            out.contains(&format!("STDIN:\n{payload}\n")),
            "anew out: {out}"
        );

        // hakrawler
        let (status, val) = call(
            app.clone(),
            "POST",
            "/api/tools/hakrawler",
            Some(json!({"url": payload, "depth": 3, "forms": false, "robots": false, "sitemap": false})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "hakrawler: {val}");
        let out = val["stdout"].as_str().unwrap();
        assert!(
            out.contains("ARG:-d\nARG:3\nARG:-u\n"),
            "hakrawler out: {out}"
        );
        assert!(
            out.contains(&format!("STDIN:\n{payload}\n")),
            "hakrawler out: {out}"
        );

        // qsreplace
        let (status, val) = call(
            app.clone(),
            "POST",
            "/api/tools/qsreplace",
            Some(json!({"urls": payload, "replacement": payload})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "qsreplace: {val}");
        let out = val["stdout"].as_str().unwrap();
        assert!(
            out.contains(&format!("ARG:{payload}\n")),
            "qsreplace out: {out}"
        );
        assert!(
            out.contains(&format!("STDIN:\n{payload}\n")),
            "qsreplace out: {out}"
        );

        // rpcclient
        let (status, val) = call(
            app.clone(),
            "POST",
            "/api/tools/rpcclient",
            Some(json!({"target": payload, "username": "u", "password": "p", "commands": payload})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "rpcclient: {val}");
        let out = val["stdout"].as_str().unwrap();
        assert!(out.contains("ARG:-U\nARG:u%p\n"), "rpcclient out: {out}");
        assert!(
            out.contains(&format!("ARG:{payload}\n")),
            "rpcclient out: {out}"
        );
        let expected_stdin = payload.replace(';', "\n");
        assert!(
            out.contains(&format!("STDIN:\n{expected_stdin}\n")),
            "rpcclient out: {out}"
        );

        // uro
        let (status, val) = call(
            app.clone(),
            "POST",
            "/api/tools/uro",
            Some(json!({"urls": payload, "whitelist": "foo bar"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "uro: {val}");
        let out = val["stdout"].as_str().unwrap();
        assert!(
            out.contains("ARG:--whitelist\nARG:foo\nARG:bar\n"),
            "uro out: {out}"
        );
        assert!(
            out.contains(&format!("STDIN:\n{payload}\n")),
            "uro out: {out}"
        );

        assert!(
            !sentinel.exists(),
            "command injection created sentinel for payload {payload}"
        );
    }

    // additional_args with shell syntax must be rejected with 400 on every route
    for (route, body) in [
        (
            "anew",
            json!({"input_data": "a", "additional_args": "x; id"}),
        ),
        (
            "hakrawler",
            json!({"url": "https://example.com", "additional_args": "x | id"}),
        ),
        (
            "qsreplace",
            json!({"urls": "https://example.com?a=1", "additional_args": "$(id)"}),
        ),
        (
            "rpcclient",
            json!({"target": "127.0.0.1", "additional_args": "it's"}),
        ),
        (
            "uro",
            json!({"urls": "https://example.com?a=1", "additional_args": "a & b"}),
        ),
        (
            "libc-database",
            json!({"action": "find", "symbols": "printf", "additional_args": "x; id"}),
        ),
    ] {
        let (status, val) = call(
            app.clone(),
            "POST",
            &format!("/api/tools/{route}"),
            Some(body),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{route}: {val}");
    }

    // 400 validation errors match the original Python messages
    for (route, body, expected_error) in [
        ("anew", json!({}), "Input data is required"),
        ("hakrawler", json!({}), "URL parameter is required"),
        ("qsreplace", json!({}), "URLs parameter is required"),
        ("rpcclient", json!({}), "Target parameter is required"),
        ("uro", json!({}), "URLs parameter is required"),
        (
            "libc-database",
            json!({"action": "find"}),
            "Symbols parameter is required for find action",
        ),
        (
            "libc-database",
            json!({"action": "dump"}),
            "libc_id parameter is required for dump/download actions",
        ),
        (
            "libc-database",
            json!({"action": "download"}),
            "libc_id parameter is required for dump/download actions",
        ),
        (
            "libc-database",
            json!({"action": "bogus"}),
            "Invalid action: bogus",
        ),
    ] {
        let (status, val) = call(
            app.clone(),
            "POST",
            &format!("/api/tools/{route}"),
            Some(body),
        )
        .await;
        assert_eq!(
            (status, val),
            (StatusCode::BAD_REQUEST, json!({"error": expected_error})),
            "{route}"
        );
    }

    let _ = fs::remove_dir_all(&dir);
}

fn spawn_server_with_home(home: &Path, port: u16) -> Child {
    Command::new(env!("CARGO_BIN_EXE_hexstrike"))
        .args(["serve", "--port", &port.to_string()])
        .env("HEXSTRIKE_HOST", "127.0.0.1")
        .env("HOME", home)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

fn http_request(port: u16, method: &str, path: &str, body: Option<&str>) -> (u16, Value) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let payload = body.unwrap_or("");
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    stream.write_all(req.as_bytes()).unwrap();
    let mut raw = String::new();
    stream.read_to_string(&mut raw).unwrap();
    let (head, body_str) = raw.split_once("\r\n\r\n").unwrap();
    let status: u16 = head
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let value: Value = serde_json::from_str(body_str).unwrap_or(Value::Null);
    (status, value)
}

#[test]
fn libc_database_runs_in_directory_without_shell_injection() {
    let home = make_temp_dir("libc-home");
    let libc_dir = home.join("libc-database");
    fs::create_dir_all(&libc_dir).unwrap();
    for script in ["find", "dump", "download"] {
        install_stub(&libc_dir, script);
    }
    let sentinel = home.join("pwned");
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut server = spawn_server_with_home(&home, port);
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    let payload = format!("x' ; touch {} ; '", sentinel.display());
    for (action, field) in [
        ("find", "symbols"),
        ("dump", "libc_id"),
        ("download", "libc_id"),
    ] {
        let body = json!({"action": action, field: payload}).to_string();
        let (status, val) = http_request(port, "POST", "/api/tools/libc-database", Some(&body));
        assert_eq!(status, 200, "{action}: {val}");
        assert_eq!(val["return_code"], 0, "{action}: {val}");
        let out = val["stdout"].as_str().unwrap();
        let expected_dir = libc_dir.canonicalize().unwrap();
        assert!(
            out.contains(&format!("PWD:{}\n", expected_dir.display()))
                || out.contains(&format!("PWD:{}\n", libc_dir.display())),
            "wrong cwd for {action}: {out}"
        );
        assert!(
            out.contains("ARG:x ; touch"),
            "balanced quotes should be literal argv for {action}: {out}"
        );
        assert!(!sentinel.exists(), "injection executed for {action}");
    }

    let _ = server.kill();
    let _ = server.wait();
    let _ = fs::remove_dir_all(&home);
}
