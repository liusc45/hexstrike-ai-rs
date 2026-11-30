#[allow(dead_code)]
mod common;

use common::{capture_app, first_diff, fixtures, json_eq, outcome, strip};
use hexstrike::routes::errors::{ErrorType, Recovery, handle};
use serde_json::{Value, json};
use std::time::{Duration, SystemTime};

#[tokio::test]
async fn answers_what_the_python_handler_answers() {
    let app = capture_app();
    let state = Recovery::default();
    for fixture in fixtures("errors") {
        let rest = fixture.route.trim_start_matches("/api/error-handling/");
        let body = fixture.body.unwrap_or(Value::Null);
        let (status, value) =
            outcome(handle(&state, &app, rest, &fixture.query, &body).await).await;
        assert_eq!(status, fixture.status, "{} {}", fixture.name, fixture.route);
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
async fn statistics_bounds_history_and_counts_all_recent_failures() {
    let app = capture_app();
    let state = Recovery::default();
    let now = SystemTime::now();
    state.record_failure("discarded", ErrorType::Unknown, now);
    for _ in 0..989 {
        state.record_failure("old", ErrorType::Unknown, now - Duration::from_secs(3600));
    }
    for index in 0..11 {
        state.record_failure(&index.to_string(), ErrorType::Timeout, now);
    }
    let (status, body) = handle(&state, &app, "statistics", "", &Value::Null)
        .await
        .unwrap();
    assert_eq!(status, 200);
    let stats = &body["statistics"];
    assert_eq!(stats["total_errors"], 1000);
    assert_eq!(
        stats["error_counts_by_type"],
        json!({"unknown":989, "timeout":11})
    );
    assert_eq!(stats["error_counts_by_tool"]["old"], 989);
    assert!(stats["error_counts_by_tool"].get("discarded").is_none());
    assert_eq!(stats["recent_errors_count"], 11);
    let recent = stats["recent_errors"].as_array().unwrap();
    assert_eq!(recent.len(), 10);
    for (index, failure) in recent.iter().enumerate() {
        assert_eq!(failure["tool"], (index + 1).to_string());
        assert_eq!(failure["error_type"], "timeout");
        assert_eq!(failure["timestamp"], hexstrike::envelope::iso(now));
    }
}
