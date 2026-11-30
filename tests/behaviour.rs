mod common;

use std::{
    io::{Read, Write},
    net::TcpStream,
    time::{Duration, Instant},
};

use axum::http::StatusCode;
use common::{call, call_raw, test_app, test_app_with};
use serde_json::json;

const HEAD: usize = 524_288;
const CAP: usize = 1_048_576;

fn is_iso(timestamp: &str) -> bool {
    let b = timestamp.as_bytes();
    b.len() == 26
        && b[..4].iter().all(u8::is_ascii_digit)
        && b[10] == b'T'
        && b[19] == b'.'
        && b[20..].iter().all(u8::is_ascii_digit)
}

#[tokio::test]
async fn recovery_metadata_matches_on_success_and_failure() {
    let app = test_app();
    let (status, value) = call(
        app.clone(),
        "POST",
        "/api/tools/recovered",
        Some(json!({"target": "ok"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        value["recovery_info"],
        json!({"attempts_made": 1, "recovery_applied": false, "recovery_history": []})
    );

    let (status, value) = call(
        app,
        "POST",
        "/api/tools/recovered",
        Some(json!({"target": "--fail"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        (value["return_code"].as_i64(), value["success"].as_bool()),
        (Some(1), Some(false))
    );
    assert_eq!(value["stderr"], "boom\n");
    let info = &value["recovery_info"];
    assert_eq!(info["attempts_made"], 1);
    assert_eq!(info["recovery_applied"], false);
    assert_eq!(info["final_action"], "operation_aborted");
    assert_eq!(info["recovery_history"].as_array().unwrap().len(), 1);
    assert_eq!(
        info["recovery_history"][0],
        json!({"attempt": 1, "error": "boom\n", "recovery_action": "abort_operation", "timestamp": info["recovery_history"][0]["timestamp"]})
    );
    assert!(
        is_iso(info["recovery_history"][0]["timestamp"].as_str().unwrap()),
        "{info}"
    );
}

#[tokio::test]
async fn shell_flagged_routes_run_through_sh_and_others_never_do() {
    let app = test_app();
    let (status, value) = call(app.clone(), "POST", "/api/tools/piped", Some(json!({}))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(value["stdout"], "argc=0\n", "{value}");

    let (status, value) = call(
        app.clone(),
        "POST",
        "/api/tools/piped-strict",
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(value["success"], false);
    assert!(
        value["error"]
            .as_str()
            .unwrap()
            .contains("Shell syntax '|'"),
        "{value}"
    );
    let (_, telemetry) = call(app, "GET", "/api/telemetry", None).await;
    assert_eq!(
        telemetry["commands_executed"], 1,
        "a rejected request executed something"
    );
}

#[tokio::test]
async fn spawn_failures_use_the_python_error_shape() {
    let (status, value) = call(test_app(), "POST", "/api/tools/broken", Some(json!({}))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(value["return_code"], -1);
    assert_eq!(value["success"], false);
    assert_eq!(value["timed_out"], false);
    assert_eq!(value["partial_results"], false);
    assert_eq!(value["stdout"], "");
    assert!(
        value["stderr"]
            .as_str()
            .unwrap()
            .starts_with("Error executing command: "),
        "{value}"
    );
}

#[tokio::test]
async fn mkdir_routes_create_the_directory_first() {
    let dir = std::env::temp_dir().join(format!("hexstrike-mkdir-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let target = dir.join("a/b");
    let (status, value) = call(
        test_app(),
        "POST",
        "/api/tools/mkdirs",
        Some(json!({"dir": target.to_string_lossy()})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(value["stdout"], "argc=1\narg=ok\n", "{value}");
    assert!(target.is_dir());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn invalid_json_and_missing_required_keys_answer_400_and_500() {
    let app = test_app();
    let (status, value) = call_raw(app.clone(), "POST", "/api/tools/fake", b"{oops".to_vec()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(value["success"], false);
    assert!(
        value["error"]
            .as_str()
            .unwrap()
            .starts_with("Invalid JSON body: "),
        "{value}"
    );

    let (status, value) = call_raw(app.clone(), "POST", "/api/tools/fake", Vec::new()).await;
    assert_eq!(
        (status, value),
        (
            StatusCode::BAD_REQUEST,
            json!({"error": "Target parameter is required"})
        )
    );

    let (status, value) = call(app, "POST", "/api/tools/strict", Some(json!({}))).await;
    assert_eq!(
        (status, value),
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({"error": "Server error: 'url'", "success": false})
        )
    );
}

#[tokio::test]
async fn non_utf8_output_is_decoded_lossily() {
    let (status, value) = call(
        test_app(),
        "POST",
        "/api/command",
        Some(json!({"command": "printf '\\377\\376'"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(value["stdout"], "\u{FFFD}\u{FFFD}");
    assert_eq!(value["success"], true);
}

#[tokio::test]
async fn output_above_the_cap_is_marked_truncated_in_the_envelope() {
    let app = test_app();
    let (status, value) = call(
        app.clone(),
        "POST",
        "/api/command",
        Some(json!({"command": format!("/usr/bin/head -c {} /dev/zero", CAP + 1)})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(value["output_truncated"], true);
    let mut expected = vec![0u8; HEAD];
    expected.extend_from_slice(b"\n[... 1 bytes elided ...]\n");
    expected.extend_from_slice(&vec![0u8; HEAD]);
    assert_eq!(
        value["stdout"].as_str().unwrap().as_bytes(),
        expected.as_slice()
    );
    assert_eq!(value["success"], true);

    let (status, value) = call(
        app,
        "POST",
        "/api/command",
        Some(json!({"command": format!("/usr/bin/head -c {CAP} /dev/zero")})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(value.get("output_truncated").is_none(), "{value}");
    assert_eq!(value["stdout"].as_str().unwrap().len(), CAP);
}

#[tokio::test]
async fn a_descendant_holding_the_output_pipe_is_reported() {
    let (status, value) = call(test_app(), "POST", "/api/tools/detached", Some(json!({}))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(value["return_code"], 0, "{value}");
    assert_eq!(value["output_incomplete"], true, "{value}");
    assert_eq!(value["stdout"], "argc=1\narg=--detach\n");
}

#[tokio::test]
async fn file_confinement_covers_symlinks_inside_the_base() {
    use std::os::unix::fs::symlink;
    let app = test_app();
    let outside = app
        .config
        .files_dir
        .parent()
        .unwrap()
        .join(format!("hexstrike-outside-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&outside);
    std::fs::create_dir(&outside).unwrap();
    symlink(&outside, app.config.files_dir.join("link")).unwrap();
    let (status, value) = call(
        app.clone(),
        "POST",
        "/api/files/create",
        Some(json!({"filename": "link/pwn.txt", "content": "x"})),
    )
    .await;
    assert_eq!(
        (status, value),
        (
            StatusCode::OK,
            json!({"success": false, "error": "Path escapes the files directory"})
        )
    );
    assert!(std::fs::read_dir(&outside).unwrap().next().is_none());
    std::fs::remove_dir_all(&outside).unwrap();
}

#[tokio::test]
async fn per_route_timeouts_are_clamped_and_follow_python_truthiness() {
    let tools = r#"[
 {"route":"clamped","method":"POST","tool":"hexstrike-fake","manual":false,"manual_reason":"","shell":false,
  "params":{"t":{"default":null,"has_default":true}},
  "pre":[{"op":"bset","target":"command","text":["hexstrike-fake ok"]}],
  "exec":{"op":"exec","kind":"plain","tool":null,"cache":[],"cmd":"command","timeout":[{"var":"t"}]},"post":[]}
]"#;
    let app = test_app_with(tools);
    let started = Instant::now();
    let (status, value) = call(
        app.clone(),
        "POST",
        "/api/tools/clamped",
        Some(json!({"t": 0})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(value["return_code"], 0, "{value}");
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "a zero timeout was not clamped up to one second"
    );
    for body in [json!({"t": "abc"}), json!({"t": null}), json!({})] {
        let (status, value) = call(app.clone(), "POST", "/api/tools/clamped", Some(body)).await;
        assert_eq!(
            (status, value["return_code"].clone()),
            (StatusCode::OK, json!(0))
        );
    }
}

#[tokio::test]
async fn the_binary_survives_past_ten_seconds_and_exits_cleanly_on_sigterm() {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut server = std::process::Command::new(env!("CARGO_BIN_EXE_hexstrike"))
        .args(["serve", "--port", &port.to_string()])
        .env("HEXSTRIKE_HOST", "127.0.0.1")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        assert!(
            server.try_wait().unwrap().is_none(),
            "server exited before answering"
        );
        if health(port) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "server did not answer /health in time"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_secs(11));
    assert!(
        server.try_wait().unwrap().is_none(),
        "server exited on its own"
    );
    assert!(health(port));

    assert!(
        std::process::Command::new("kill")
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
}

fn health(port: u16) -> bool {
    let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) else {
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
