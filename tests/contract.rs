mod common;

use std::{sync::Arc, time::Duration};

use axum::http::StatusCode;
use common::{call, test_app};
use hexstrike::config::Config;
use serde_json::{Value, json};

fn is_iso(timestamp: &str) -> bool {
    let b = timestamp.as_bytes();
    b.len() == 26
        && b[..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[7] == b'-'
        && b[10] == b'T'
        && b[13] == b':'
        && b[16] == b':'
        && b[19] == b'.'
        && b[20..].iter().all(u8::is_ascii_digit)
}

#[tokio::test]
async fn health_reports_the_values_the_mcp_reads() {
    let (status, value) = call(test_app(), "GET", "/health", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(value["status"], "healthy");
    assert_eq!(
        value["message"],
        "HexStrike AI Tools API Server is operational"
    );
    assert_eq!(value["version"], env!("CARGO_PKG_VERSION"));
    let tools = value["tools_status"].as_object().unwrap();
    assert_eq!(tools.len(), 124);
    let available = tools.values().filter(|v| *v == &Value::Bool(true)).count();
    assert_eq!(value["total_tools_available"], available);
    assert_eq!(value["total_tools_count"], 127);
    assert_eq!(value["all_essential_tools_available"], false);
    assert_eq!(
        value["category_stats"]["essential"],
        json!({"total": 8, "available": 0})
    );
    assert!(value["cache_stats"]["max_size"].is_u64());
    assert!(value["telemetry"]["commands_executed"].is_u64());
    assert!(value["uptime"].is_number());
}

#[tokio::test]
async fn tool_route_runs_validates_caches_and_flags_missing_binaries() {
    let app = test_app();
    let (status, value) = call(
        app.clone(),
        "POST",
        "/api/tools/fake",
        Some(json!({"target": "hello world"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(is_iso(value["timestamp"].as_str().unwrap()), "{value}");
    assert_eq!(
        value,
        json!({
            "stdout": "argc=2\narg=hello\narg=world\n",
            "stderr": "",
            "return_code": 0,
            "success": true,
            "timed_out": false,
            "partial_results": false,
            "execution_time": value["execution_time"],
            "timestamp": value["timestamp"],
            "recovery_info": {"attempts_made": 1, "recovery_applied": false, "recovery_history": []},
        })
    );

    let (status, replay) = call(
        app.clone(),
        "POST",
        "/api/tools/fake",
        Some(json!({"target": "hello world"})),
    )
    .await;
    assert_eq!((status, replay), (StatusCode::OK, value));

    let (status, value) = call(app.clone(), "POST", "/api/tools/fake", None).await;
    assert_eq!(
        (status, value),
        (
            StatusCode::BAD_REQUEST,
            json!({"error": "Target parameter is required"})
        )
    );

    let (status, value) = call(
        app.clone(),
        "POST",
        "/api/tools/fake",
        Some(json!({"target": "a|b"})),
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

    let (_, stats) = call(app.clone(), "GET", "/api/cache/stats", None).await;
    assert_eq!(
        stats,
        json!({"size": 1, "max_size": 1000, "hit_rate": "50.0%", "hits": 1, "misses": 1, "evictions": 0})
    );
    let (_, telemetry) = call(app.clone(), "GET", "/api/telemetry", None).await;
    assert_eq!(
        telemetry["commands_executed"], 1,
        "a rejected request executed something"
    );

    let (status, value) = call(
        app.clone(),
        "POST",
        "/api/tools/fake",
        Some(json!({"target": "-n --evil"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(value["stdout"], "argc=2\narg=-n\narg=--evil\n");

    let (status, value) = call(app.clone(), "POST", "/api/tools/missing", Some(json!({}))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        value,
        json!({
            "stdout": "",
            "stderr": "sh: hexstrike-missing: command not found\n",
            "return_code": 127,
            "success": false,
            "timed_out": false,
            "partial_results": false,
            "execution_time": 0.0,
            "timestamp": value["timestamp"],
            "error_code": "tool_unavailable",
            "tool": "hexstrike-missing",
        })
    );

    let (status, value) = call(app.clone(), "POST", "/api/tools/nope", None).await;
    assert_eq!(
        (status, value),
        (
            StatusCode::NOT_FOUND,
            json!({"error": "Unknown tool: nope", "success": false})
        )
    );

    let (status, value) = call(app, "POST", "/api/tools/legacy", None).await;
    assert_eq!(status, StatusCode::NOT_IMPLEMENTED);
    assert_eq!(value["not_implemented"], true);
    assert_eq!(
        value["error"],
        "Not implemented in hexstrike-rs yet: /api/tools/legacy: writes a temp script"
    );
}

#[tokio::test]
async fn wrappers_keep_their_place_in_front_of_the_command() {
    let (status, value) = call(
        test_app(),
        "POST",
        "/api/tools/wrapped",
        Some(json!({"target": "hi"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(value["stdout"], "argc=2\narg=echo\narg=hi\n", "{value}");
}

#[tokio::test]
async fn timeouts_keep_partial_output_are_cached_like_python_and_count_as_failures() {
    let app = test_app();
    let (status, first) = call(app.clone(), "POST", "/api/tools/slow", Some(json!({}))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(first["return_code"], -1);
    assert_eq!(first["stdout"], "argc=1\narg=--sleep\n");
    assert_eq!(first["stderr"], "");
    assert_eq!(first["success"], true);
    assert_eq!(first["timed_out"], true);
    assert_eq!(first["partial_results"], true);
    let elapsed = first["execution_time"].as_f64().unwrap();
    assert!(
        (1.0..2.0).contains(&elapsed),
        "execution_time was {elapsed}"
    );

    let (_, second) = call(app.clone(), "POST", "/api/tools/slow", Some(json!({}))).await;
    assert_eq!(second, first);

    let (_, stats) = call(app.clone(), "GET", "/api/cache/stats", None).await;
    assert_eq!(
        (
            stats["hits"].as_u64(),
            stats["misses"].as_u64(),
            stats["size"].as_u64()
        ),
        (Some(1), Some(1), Some(1))
    );
    let (_, telemetry) = call(app, "GET", "/api/telemetry", None).await;
    assert_eq!(telemetry["commands_executed"], 1);
    assert_eq!(telemetry["success_rate"], "0.0%");
    assert_eq!(
        telemetry["average_execution_time"],
        format!("{elapsed:.2}s")
    );
}

#[tokio::test]
async fn process_controls_act_on_a_running_job() {
    let app = test_app();
    let server = app.clone();
    let job =
        tokio::spawn(async move { call(server, "POST", "/api/tools/slow", Some(json!({}))).await });
    let pid = loop {
        let (_, list) = call(app.clone(), "GET", "/api/processes/list", None).await;
        if let Some(pid) = list["active_processes"]
            .as_object()
            .and_then(|active| active.keys().next())
        {
            break pid.clone();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(list_status(app.clone(), &pid).await["status"], "running");
    for verb in ["pause", "resume"] {
        let (status, value) = call(
            app.clone(),
            "POST",
            &format!("/api/processes/{verb}/{pid}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{value}");
        assert_eq!(
            value["message"],
            format!("Process {pid} {verb}d successfully")
        );
    }
    assert_eq!(list_status(app.clone(), &pid).await["status"], "running");
    let (status, value) = call(
        app.clone(),
        "POST",
        &format!("/api/processes/terminate/{pid}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{value}");
    assert_eq!(
        value["message"],
        format!("Process {pid} terminated successfully")
    );
    let (status, job) = job.await.unwrap();
    assert_eq!(status, StatusCode::OK);
    assert_ne!(job["return_code"], 0, "{job}");
    let (_, list) = call(app, "GET", "/api/processes/list", None).await;
    assert_eq!(
        list,
        json!({"success": true, "active_processes": {}, "total_count": 0})
    );
}

async fn list_status(app: Arc<hexstrike::App>, pid: &str) -> Value {
    let (status, value) = call(app, "GET", &format!("/api/processes/status/{pid}"), None).await;
    assert_eq!(status, StatusCode::OK, "{value}");
    assert_eq!(value["success"], true);
    assert_eq!(
        value["process"]["pid"].as_u64().map(|pid| pid.to_string()),
        Some(pid.to_string())
    );
    value["process"].clone()
}

#[tokio::test]
async fn command_route_is_opt_in_and_honours_use_cache() {
    let locked = Arc::new(hexstrike::App::with_tools(Config::default(), "[]"));
    let (status, value) = call(
        locked,
        "POST",
        "/api/command",
        Some(json!({"command": "echo hi"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        value,
        json!({"error": "/api/command is disabled; start hexstrike with --allow-shell to enable it", "success": false})
    );

    let app = test_app();
    let (status, value) = call(
        app.clone(),
        "POST",
        "/api/command",
        Some(json!({"command": "echo hi"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(value["stdout"], "hi\n");
    assert_eq!(value["return_code"], 0);
    let (_, again) = call(
        app.clone(),
        "POST",
        "/api/command",
        Some(json!({"command": "echo hi"})),
    )
    .await;
    assert_eq!(again, value);
    for _ in 0..2 {
        let (status, _) = call(
            app.clone(),
            "POST",
            "/api/command",
            Some(json!({"command": "echo hi", "use_cache": false})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }
    let (_, stats) = call(app.clone(), "GET", "/api/cache/stats", None).await;
    assert_eq!(
        (stats["hits"].as_u64(), stats["misses"].as_u64()),
        // use_cache=false bypasses the cache entirely in Python (no miss recorded)
        (Some(1), Some(1))
    );
    let (status, value) = call(app, "POST", "/api/command", None).await;
    assert_eq!(
        (status, value),
        (
            StatusCode::BAD_REQUEST,
            json!({"error": "Command parameter is required"})
        )
    );
}

#[tokio::test]
async fn files_and_payloads_stay_inside_their_directory_and_match_python() {
    let app = test_app();
    let dir = app.config.files_dir.clone();
    let (status, value) = call(
        app.clone(),
        "POST",
        "/api/files/create",
        Some(json!({"filename": "notes/a.txt", "content": "hello"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        value,
        json!({"success": true, "path": dir.join("notes/a.txt").to_string_lossy(), "size": 5})
    );
    for name in ["../escape.txt", "/etc/hosts", "a/../../escape.txt"] {
        let (status, value) = call(
            app.clone(),
            "POST",
            "/api/files/create",
            Some(json!({"filename": name, "content": "x"})),
        )
        .await;
        assert_eq!(
            (status, value.clone()),
            (
                StatusCode::OK,
                json!({"success": false, "error": "Path escapes the files directory"})
            ),
            "{name}"
        );
    }
    assert!(!dir.parent().unwrap().join("escape.txt").exists());

    let (status, value) = call(
        app.clone(),
        "GET",
        "/api/files/list?directory=missing",
        None,
    )
    .await;
    assert_eq!(
        (status, value),
        (
            StatusCode::OK,
            json!({"success": false, "error": "Directory does not exist"})
        )
    );
    let (_, value) = call(app.clone(), "GET", "/api/files/list", None).await;
    assert_eq!(value["success"], true);
    assert_eq!(value["files"].as_array().unwrap().len(), 1);
    assert_eq!(value["files"][0]["name"], "notes");
    assert_eq!(value["files"][0]["type"], "directory");
    assert!(
        is_iso(value["files"][0]["modified"].as_str().unwrap()),
        "{value}"
    );

    let (status, value) = call(
        app.clone(),
        "POST",
        "/api/files/modify",
        Some(json!({"filename": "notes/a.txt", "content": "!", "append": true})),
    )
    .await;
    assert_eq!(
        (status, value),
        (
            StatusCode::OK,
            json!({"success": true, "path": dir.join("notes/a.txt").to_string_lossy()})
        )
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("notes/a.txt")).unwrap(),
        "hello!"
    );
    let (_, value) = call(
        app.clone(),
        "POST",
        "/api/files/modify",
        Some(json!({"filename": "nope.txt"})),
    )
    .await;
    assert_eq!(
        value,
        json!({"success": false, "error": "File does not exist"})
    );

    for (method, expected) in [
        ("POST", json!({"success": true})),
        (
            "DELETE",
            json!({"success": false, "error": "File does not exist"}),
        ),
    ] {
        let (status, value) = call(
            app.clone(),
            method,
            "/api/files/delete",
            Some(json!({"filename": "notes/a.txt"})),
        )
        .await;
        assert_eq!((status, value), (StatusCode::OK, expected.clone()));
    }
    assert!(!dir.join("notes/a.txt").exists());
    let (status, _) = call(
        app.clone(),
        "DELETE",
        "/api/files/delete",
        Some(json!({"filename": ""})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, value) = call(
        app.clone(),
        "POST",
        "/api/payloads/generate",
        Some(json!({"type": "cyclic", "size": 30, "filename": "cyc.txt"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        value["payload_info"],
        json!({"type": "cyclic", "size": 30, "pattern": "A"})
    );
    assert_eq!(value["size"], 30);
    assert_eq!(
        std::fs::read_to_string(dir.join("cyc.txt")).unwrap(),
        "ABCDEFGHIJKLMNOPQRSTUVWXYZABCD"
    );

    let (_, value) = call(
        app.clone(),
        "POST",
        "/api/payloads/generate",
        Some(json!({"type": "buffer", "pattern": "AB", "size": 5, "filename": "buf.txt"})),
    )
    .await;
    assert_eq!(value["success"], true);
    assert_eq!(
        std::fs::read_to_string(dir.join("buf.txt")).unwrap(),
        "ABAB"
    );

    let (_, value) = call(
        app.clone(),
        "POST",
        "/api/payloads/generate",
        Some(json!({"type": "random", "size": 64, "filename": "rnd.txt"})),
    )
    .await;
    assert_eq!(value["success"], true);
    let random = std::fs::read_to_string(dir.join("rnd.txt")).unwrap();
    assert_eq!(random.len(), 64);
    assert!(random.chars().all(|c| c.is_ascii_alphanumeric()));

    for (body, expected) in [
        (
            json!({"type": "wat"}),
            json!({"error": "Invalid payload type"}),
        ),
        (
            json!({"type": "buffer", "pattern": ""}),
            json!({"error": "Pattern must not be empty"}),
        ),
        (
            json!({"type": "buffer", "size": 104857601}),
            json!({"error": "Payload size too large (max 100MB)"}),
        ),
    ] {
        let (status, value) = call(app.clone(), "POST", "/api/payloads/generate", Some(body)).await;
        assert_eq!((status, value), (StatusCode::BAD_REQUEST, expected));
    }
}

#[tokio::test]
async fn unported_and_unused_routes_answer_explicitly() {
    let app = test_app();
    let (status, value) = call(
        app.clone(),
        "POST",
        "/api/intelligence/smart-scan",
        Some(json!({"target": "x"})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_IMPLEMENTED);
    assert_eq!(
        value,
        json!({"error": "Not implemented in hexstrike-rs yet: /api/intelligence/smart-scan", "success": false, "not_implemented": true})
    );

    let (status, value) = call(
        app.clone(),
        "POST",
        "/api/python/execute",
        Some(json!({"script": "pass"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(value["success"], false);

    for (method, path, expected) in [
        (
            "GET",
            "/api/error-handling/fallback-chains",
            StatusCode::NOT_IMPLEMENTED,
        ),
        (
            "POST",
            "/api/ctf/suggest-tools",
            StatusCode::NOT_IMPLEMENTED,
        ),
        (
            "POST",
            "/api/process/execute-async",
            StatusCode::NOT_IMPLEMENTED,
        ),
        (
            "POST",
            "/api/error-handling/classify-error",
            StatusCode::BAD_REQUEST,
        ),
        ("GET", "/api/process/pool-stats", StatusCode::OK),
    ] {
        let (status, _) = call(app.clone(), method, path, None).await;
        assert_eq!(status, expected, "{method} {path}");
    }

    let (status, value) = call(app.clone(), "GET", "/api/error-handling/statistics", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(value["success"], true);
    assert_eq!(value["statistics"], json!({"total_errors": 0}));
    assert!(is_iso(value["timestamp"].as_str().unwrap()), "{value}");

    let (status, dashboard) = call(app.clone(), "GET", "/api/processes/dashboard", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(dashboard["processes"], json!([]));
    assert_eq!(dashboard["total_processes"], 0);
    assert!(dashboard["system_load"]["cpu_percent"].is_number());

    let (status, _) = call(app, "GET", "/nowhere", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_token_is_checked_on_every_request_except_health() {
    use axum::body::Body;
    use axum::http::Request;
    use hexstrike::routes::router;
    use tower::ServiceExt;

    let base = test_app();
    let mut config = base.config.clone();
    config.token = Some("s3cret".into());
    let app = Arc::new(hexstrike::App::with_tools(config, "[]"));
    let open = router(app.clone())
        .oneshot(
            Request::builder()
                .uri("/health")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(open.status(), StatusCode::OK);
    let denied = router(app.clone())
        .oneshot(
            Request::builder()
                .uri("/api/telemetry")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
    let allowed = router(app)
        .oneshot(
            Request::builder()
                .uri("/api/telemetry")
                .header("authorization", "Bearer s3cret")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(allowed.status(), StatusCode::OK);
}

#[tokio::test]
async fn a_body_that_is_not_json_is_refused_like_flask_did() {
    use axum::body::Body;
    use axum::http::Request;
    use hexstrike::routes::router;
    use tower::ServiceExt;

    let post = |content_type: Option<&str>, body: &'static str| {
        let mut request = Request::builder()
            .method("POST")
            .uri("/api/tools/fake")
            .header("content-length", body.len());
        if let Some(value) = content_type {
            request = request.header("content-type", value);
        }
        request.body(Body::from(body)).unwrap()
    };
    let text = r#"{"target":"127.0.0.1"}"#;
    for content_type in [
        Some("text/plain"),
        Some("application/x-www-form-urlencoded"),
        None,
    ] {
        let status = router(test_app())
            .oneshot(post(content_type, text))
            .await
            .unwrap()
            .status();
        assert_eq!(
            status,
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "{content_type:?}"
        );
    }
    let reached_handler = StatusCode::BAD_REQUEST;
    let status = router(test_app())
        .oneshot(post(Some("application/json; charset=utf-8"), r#"{}"#))
        .await
        .unwrap()
        .status();
    assert_eq!(status, reached_handler);
    let status = router(test_app())
        .oneshot(post(None, ""))
        .await
        .unwrap()
        .status();
    assert_eq!(status, reached_handler);
}

#[tokio::test]
async fn every_manual_route_is_either_in_process_or_answers_501() {
    let app = Arc::new(hexstrike::App::new(Config::default()));
    let mut manual = 0;
    for spec in app.tools.all().filter(|spec| spec.manual) {
        manual += 1;
        let (status, value) = call(
            app.clone(),
            "POST",
            &format!("/api/tools/{}", spec.route),
            Some(json!({})),
        )
        .await;
        if hexstrike::tools::IN_PROCESS.contains(&spec.route.as_str()) {
            assert_eq!(status, StatusCode::BAD_REQUEST, "{}", spec.route);
        } else {
            assert_eq!(status, StatusCode::NOT_IMPLEMENTED, "{}", spec.route);
            assert_eq!(value["not_implemented"], true, "{}", spec.route);
        }
    }
    assert_eq!(manual, 15);
    assert_eq!(hexstrike::tools::IN_PROCESS.len(), 3);
}

#[tokio::test]
async fn process_and_error_routes_enforce_http_methods_with_allow_header() {
    use axum::body::Body;
    use axum::http::{Request, header};
    use hexstrike::routes::router;
    use tower::ServiceExt;

    let app = test_app();
    for (method, path, expected_allow) in [
        ("GET", "/api/process/clear-cache", "POST"),
        ("POST", "/api/process/pool-stats", "GET"),
        ("POST", "/api/process/cache-stats", "GET"),
        ("POST", "/api/process/resource-usage", "GET"),
        ("POST", "/api/process/performance-dashboard", "GET"),
        ("POST", "/api/process/health-check", "GET"),
        ("GET", "/api/process/auto-scaling", "POST"),
        ("GET", "/api/process/scale-pool", "POST"),
        ("GET", "/api/process/terminate-gracefully/1", "POST"),
        ("GET", "/api/process/execute-async", "POST"),
        ("POST", "/api/process/get-task-result/abc", "GET"),
        ("POST", "/api/error-handling/statistics", "GET"),
        ("POST", "/api/error-handling/fallback-chains", "GET"),
        ("POST", "/api/error-handling/alternative-tools", "GET"),
        ("GET", "/api/error-handling/classify-error", "POST"),
        ("GET", "/api/error-handling/test-recovery", "POST"),
        ("GET", "/api/error-handling/execute-with-recovery", "POST"),
        ("GET", "/api/error-handling/parameter-adjustments", "POST"),
    ] {
        let req = Request::builder()
            .method(method)
            .uri(path)
            .header("content-type", "application/json")
            .body(Body::empty())
            .unwrap();
        let res = router(app.clone()).oneshot(req).await.unwrap();
        assert_eq!(
            res.status(),
            StatusCode::METHOD_NOT_ALLOWED,
            "{method} {path}"
        );
        assert_eq!(
            res.headers()
                .get(header::ALLOW)
                .and_then(|v| v.to_str().ok()),
            Some(expected_allow),
            "{method} {path}"
        );
    }
    // Unknown subroute stays 404
    let (status, _) = call(app, "GET", "/api/process/terminate-gracefully/abc", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn json_routes_limit_body_to_2mib_while_files_route_allows_larger_uploads() {
    use axum::body::Body;
    use axum::http::Request;
    use hexstrike::routes::router;
    use tower::ServiceExt;

    let app = test_app();
    let pad = "a".repeat(2 * 1024 * 1024 + 1024);
    let oversized_json = format!(r#"{{"target":"{pad}"}}"#);
    let req = Request::builder()
        .method("POST")
        .uri("/api/tools/fake")
        .header("content-type", "application/json")
        .body(Body::from(oversized_json))
        .unwrap();
    let res = router(app.clone()).oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::PAYLOAD_TOO_LARGE);

    let big_content = "b".repeat(3 * 1024 * 1024);
    let big_file_body = json!({"filename": "large.txt", "content": big_content}).to_string();
    let req = Request::builder()
        .method("POST")
        .uri("/api/files/create")
        .header("content-type", "application/json")
        .body(Body::from(big_file_body))
        .unwrap();
    let res = router(app).oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
}

#[tokio::test]
async fn failures_record_into_error_statistics_and_pool_counters() {
    let app = test_app();
    let (status, _) = call(app.clone(), "POST", "/api/tools/missing", Some(json!({}))).await;
    assert_eq!(status, StatusCode::OK);
    let (status, stats) = call(app.clone(), "GET", "/api/error-handling/statistics", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(stats["statistics"]["total_errors"], 1);
    assert_eq!(
        stats["statistics"]["error_counts_by_type"]["tool_not_found"],
        1
    );
    assert_eq!(
        stats["statistics"]["error_counts_by_tool"]["hexstrike-missing"],
        1
    );

    let (status, pool) = call(app, "GET", "/api/process/pool-stats", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        pool["stats"]["process_pool"]["performance_metrics"]["tasks_failed"],
        1
    );
    assert_eq!(pool["stats"]["performance_dashboard"]["executions"], 1);
}

#[tokio::test]
async fn recovery_retries_transient_errors_and_succeeds() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("hexstrike-flaky-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let marker = dir.join("attempted");
    let script = format!(
        "#!/bin/sh\nif [ ! -f '{m}' ]; then\n  touch '{m}'\n  echo 'connection refused' >&2\n  exit 1\nfi\necho 'recovered'\n",
        m = marker.display()
    );
    let bin = dir.join("flaky");
    std::fs::write(&bin, script).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();

    let tools = r#"[{"route":"flaky","method":"POST","tool":"flaky","manual":false,"manual_reason":"","shell":false,
        "params":{},
        "pre":[{"op":"bset","target":"command","text":["flaky"]}],
        "exec":{"op":"exec","kind":"recovery","tool":"flaky","cache":[],"cmd":"command"},"post":[]}]"#;
    let config = Config {
        files_dir: dir.clone(),
        search_path: Some(vec![
            dir.clone(),
            std::path::PathBuf::from("/usr/bin"),
            std::path::PathBuf::from("/bin"),
        ]),
        ..Config::default()
    };
    let app = Arc::new(hexstrike::App::with_tools(config, tools));
    let (status, val) = call(app.clone(), "POST", "/api/tools/flaky", Some(json!({}))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(val["success"], true);
    assert_eq!(val["stdout"], "recovered\n");
    assert_eq!(val["recovery_info"]["attempts_made"], 2);
    assert_eq!(val["recovery_info"]["recovery_applied"], true);
    assert_eq!(
        val["recovery_info"]["recovery_history"][0]["recovery_action"],
        "retry_with_backoff"
    );

    let (_, stats) = call(app, "GET", "/api/error-handling/statistics", None).await;
    assert_eq!(stats["statistics"]["total_errors"], 1);
    assert_eq!(
        stats["statistics"]["error_counts_by_type"]["network_unreachable"],
        1
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn health_endpoint_is_fast_after_warmup() {
    let app = test_app();
    let _ = call(app.clone(), "GET", "/health", None).await;
    let started = std::time::Instant::now();
    let (status, _) = call(app, "GET", "/health", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        started.elapsed() < Duration::from_millis(100),
        "/health took {:?}",
        started.elapsed()
    );
}
