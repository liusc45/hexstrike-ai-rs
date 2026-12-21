#[allow(dead_code)]
mod common;

use common::capture_app;
use serde_json::{Value, json};

#[tokio::test]
async fn visual_routes_render_cards_reports_and_tool_output() {
    let app = capture_app();

    let (status, card) = hexstrike::routes::visual::handle(
        &app,
        "vulnerability-card",
        "",
        &json!({
            "severity": "critical",
            "title": "SQL Injection",
            "url": "https://example.com/login",
            "description": "Unsanitized input in login query",
            "cvss_score": 9.8
        }),
    )
    .await
    .unwrap();
    assert_eq!(status, 200);
    assert_eq!(card["success"], true);
    let rendered = card["vulnerability_card"].as_str().unwrap();
    assert!(rendered.contains("CRITICAL"));
    assert!(rendered.contains("SQL Injection"));
    assert!(rendered.contains("9.8/10.0"));
    assert!(card["timestamp"].is_string());

    let (status, report) = hexstrike::routes::visual::handle(
        &app,
        "summary-report",
        "",
        &json!({
            "target": "example.com",
            "tools_used": ["nmap", "nuclei"],
            "execution_time": 12.5,
            "vulnerabilities": [{"severity": "critical"}, {"severity": "high"}, {"severity": "info"}]
        }),
    )
    .await
    .unwrap();
    assert_eq!(status, 200);
    assert_eq!(report["success"], true);
    let rendered = report["summary_report"].as_str().unwrap();
    assert!(rendered.contains("example.com"));
    assert!(rendered.contains("12.50 seconds"));
    assert!(rendered.contains("3 vulnerabilities"));
    assert!(rendered.contains("nmap, nuclei"));
    assert!(report["timestamp"].is_string());

    let (status, output) = hexstrike::routes::visual::handle(
        &app,
        "tool-output",
        "",
        &json!({
            "tool": "nmap",
            "output": "80/tcp open http\nerror: probe timed out",
            "success": true
        }),
    )
    .await
    .unwrap();
    assert_eq!(status, 200);
    assert_eq!(output["success"], true);
    let rendered = output["formatted_output"].as_str().unwrap();
    assert!(rendered.contains("NMAP OUTPUT"));
    assert!(rendered.contains("SUCCESS"));
    assert!(rendered.contains("80/tcp open http"));
    assert!(output["timestamp"].is_string());
}

#[tokio::test]
async fn visual_routes_validate_empty_and_missing_fields() {
    let app = capture_app();
    let (status, body) =
        hexstrike::routes::visual::handle(&app, "vulnerability-card", "", &json!({}))
            .await
            .unwrap();
    assert_eq!((status, body), (400, json!({"error": "No data provided"})));

    let (status, body) = hexstrike::routes::visual::handle(&app, "summary-report", "", &json!({}))
        .await
        .unwrap();
    assert_eq!((status, body), (400, json!({"error": "No data provided"})));

    let (status, body) =
        hexstrike::routes::visual::handle(&app, "tool-output", "", &json!({"tool": "nmap"}))
            .await
            .unwrap();
    assert_eq!(
        (status, body),
        (400, json!({"error": "Tool and output data required"}))
    );

    let err = hexstrike::routes::visual::handle(&app, "vulnerability-card", "", &Value::Null)
        .await
        .unwrap_err();
    assert_eq!(err.status.as_u16(), 500);
}
