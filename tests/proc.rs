#[allow(dead_code)]
mod common;

use common::{capture_app, first_diff, fixtures, json_eq, outcome, strip};
use hexstrike::routes::proc::{Pool, handle};
use serde_json::{Value, json};

#[tokio::test]
async fn answers_what_the_python_handler_answers() {
    let app = capture_app();
    let state = Pool::default();
    for fixture in fixtures("proc") {
        let rest = fixture.route.trim_start_matches("/api/process/");
        let body = fixture.body.clone().unwrap_or(Value::Null);
        let result = handle(&state, &app, rest, &fixture.query, &body).await;
        let (status, value) = outcome(result).await;
        assert_eq!(status, fixture.status, "{} {}", fixture.name, fixture.route);
        if status == 200 || value.get("pid").is_some() {
            assert!(value["timestamp"].is_string(), "{}", fixture.name);
        }
        if status == 200 {
            for path in [
                "/current_usage",
                "/stats/resource_usage",
                "/dashboard/resource_usage",
                "/health_report/system_stats/resource_usage",
            ] {
                if let Some(usage) = value.pointer(path) {
                    for key in [
                        "timestamp",
                        "cpu_percent",
                        "memory_percent",
                        "memory_available_gb",
                        "disk_percent",
                        "disk_free_gb",
                        "network_bytes_sent",
                        "network_bytes_recv",
                    ] {
                        assert!(usage[key].is_number(), "{} {path}/{key}", fixture.name);
                    }
                }
            }
            if rest == "performance-dashboard" {
                for key in ["cpu_status", "memory_status", "disk_status"] {
                    assert!(matches!(
                        value["dashboard"]["system_health"][key].as_str(),
                        Some("healthy" | "warning" | "critical")
                    ));
                }
            }
            if rest == "health-check" {
                let report = &value["health_report"];
                assert!(
                    report["issues"]
                        .as_array()
                        .unwrap()
                        .contains(&json!("Low cache hit rate"))
                );
                assert!(
                    report["recommendations"]
                        .as_array()
                        .unwrap()
                        .contains(&json!("Review cache TTL settings or increase cache size"))
                );
            }
        }
        let actual = strip(&value, &fixture.ignore);
        assert!(
            json_eq(&actual, &fixture.response),
            "{} {}: {}",
            fixture.name,
            fixture.route,
            first_diff(&actual, &fixture.response, "$")
        );
    }
}

#[tokio::test]
async fn termination_reaches_only_the_registered_control_channel() {
    use hexstrike::process::Control;
    use std::time::Duration;

    let app = capture_app();
    let pool = Pool::default();
    let (tx, rx) = tokio::sync::watch::channel(Control::Run);
    app.processes
        .register(42, "fixture", Duration::from_secs(10), tx);
    let (code, value) = handle(&pool, &app, "terminate-gracefully/42", "", &json!({}))
        .await
        .unwrap();
    assert_eq!(code, 200);
    assert_eq!(value["message"], "Process 42 terminated successfully");
    assert_eq!(*rx.borrow(), Control::Terminate);
    assert_eq!(value["pid"], 42);
    assert_eq!(value["success"], true);
}

#[tokio::test]
async fn clear_preserves_process_cache_counters() {
    let app = capture_app();
    let state = Pool::default();
    app.cache.set("hit".into(), json!(1));
    app.cache.get("hit");
    app.cache.get("miss");
    handle(&state, &app, "clear-cache", "", &json!({}))
        .await
        .unwrap();
    let (_, value) = handle(&state, &app, "cache-stats", "", &json!({}))
        .await
        .unwrap();
    assert_eq!(
        value["cache_stats"],
        json!({"size":0,"max_size":2000,"hit_count":1,"miss_count":1,"hit_rate":50.0,"utilization":0.0})
    );
}
