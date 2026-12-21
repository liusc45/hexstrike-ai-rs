use axum::http::StatusCode;
use serde_json::{Value, json};

use crate::{App, envelope::timestamp_now, error::ApiError, pyfmt::py_truthy};

const BOLD: &str = "\x1b[1m";
const RESET: &str = "\x1b[0m";
const MATRIX_GREEN: &str = "\x1b[38;5;46m";
const NEON_BLUE: &str = "\x1b[38;5;51m";
const ELECTRIC_PURPLE: &str = "\x1b[38;5;129m";
const CYBER_ORANGE: &str = "\x1b[38;5;208m";
const HACKER_RED: &str = "\x1b[38;5;196m";
const TERMINAL_GRAY: &str = "\x1b[38;5;240m";
const BRIGHT_WHITE: &str = "\x1b[97m";
const WARNING: &str = "\x1b[38;5;208m";
const ERROR: &str = "\x1b[38;5;196m";

pub async fn handle(
    _app: &App,
    rest: &str,
    _query: &str,
    body: &Value,
) -> Result<(u16, Value), ApiError> {
    match rest {
        "vulnerability-card" => create_vulnerability_card(body).await,
        "summary-report" => create_summary_report(body).await,
        "tool-output" => format_tool_output(body).await,
        _ => Err(ApiError::new(
            StatusCode::NOT_FOUND,
            &format!("No route for /api/visual/{rest}"),
        )),
    }
}

fn server_error(text: &str) -> ApiError {
    let mut error = ApiError::internal(text);
    if let Value::Object(fields) = &mut error.body {
        fields.remove("success");
    }
    error
}

fn has_data(body: &Value) -> Result<bool, ApiError> {
    if body.is_null() {
        return Err(server_error(
            "400 Bad Request: The browser (or proxy) sent a request that this server could not understand.",
        ));
    }
    Ok(py_truthy(body))
}

fn truncate_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

fn str_field<'a>(body: &'a Value, key: &str, default: &'a str) -> &'a str {
    body.get(key).and_then(Value::as_str).unwrap_or(default)
}

fn render_vulnerability_card(vuln: &Value) -> String {
    let severity = str_field(vuln, "severity", "info").to_ascii_lowercase();
    let title = truncate_chars(str_field(vuln, "title", "Unknown Vulnerability"), 60);
    let url = truncate_chars(str_field(vuln, "url", "N/A"), 65);
    let description = truncate_chars(
        str_field(vuln, "description", "No description available"),
        70,
    );
    let cvss = vuln
        .get("cvss_score")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);

    let (severity_color, severity_badge) = match severity.as_str() {
        "critical" => (HACKER_RED, "CRITICAL"),
        "high" => (HACKER_RED, "HIGH"),
        "medium" => (CYBER_ORANGE, "MEDIUM"),
        "low" => (CYBER_ORANGE, "LOW"),
        "info" => (NEON_BLUE, "INFO"),
        _ => (NEON_BLUE, "UNKNOWN"),
    };

    format!(
        "\n{BOLD}╭─────────────────────────────────────────────────────────────────────────────╮{RESET}\n\
{BOLD}│{RESET} {severity_color}{severity_badge}{RESET} {BOLD}{title}{RESET}\n\
{BOLD}├─────────────────────────────────────────────────────────────────────────────┤{RESET}\n\
{BOLD}│{RESET} {NEON_BLUE}Target:{RESET} {url}\n\
{BOLD}│{RESET} {CYBER_ORANGE}CVSS:{RESET} {cvss}/10.0\n\
{BOLD}│{RESET} {CYBER_ORANGE}Description:{RESET}\n\
{BOLD}│{RESET}   {description}\n\
{BOLD}╰─────────────────────────────────────────────────────────────────────────────╯{RESET}\n"
    )
}

fn render_summary_report(results: &Value) -> String {
    let vulns = results
        .get("vulnerabilities")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let total_vulns = vulns.len();
    let critical_vulns = vulns
        .iter()
        .filter(|v| {
            v.get("severity")
                .and_then(Value::as_str)
                .is_some_and(|s| s.eq_ignore_ascii_case("critical"))
        })
        .count();
    let high_vulns = vulns
        .iter()
        .filter(|v| {
            v.get("severity")
                .and_then(Value::as_str)
                .is_some_and(|s| s.eq_ignore_ascii_case("high"))
        })
        .count();
    let execution_time = results
        .get("execution_time")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let tools_used: Vec<&str> = results
        .get("tools_used")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let tools_preview = {
        let joined = tools_used
            .iter()
            .take(5)
            .copied()
            .collect::<Vec<_>>()
            .join(", ");
        if tools_used.len() > 5 {
            format!("{joined}...")
        } else {
            joined
        }
    };
    let target = truncate_chars(str_field(results, "target", "Unknown"), 60);

    format!(
        "\n{MATRIX_GREEN}{BOLD}╔══════════════════════════════════════════════════════════════════════════════╗\n\
║                              SCAN SUMMARY REPORT                             ║\n\
╠══════════════════════════════════════════════════════════════════════════════╣{RESET}\n\
{BOLD}║{RESET} {NEON_BLUE}Target:{RESET} {target}\n\
{BOLD}║{RESET} {CYBER_ORANGE}Duration:{RESET} {execution_time:.2} seconds\n\
{BOLD}║{RESET} {WARNING}Tools Used:{RESET} {} tools\n\
{BOLD}╠──────────────────────────────────────────────────────────────────────────────╣{RESET}\n\
{BOLD}║{RESET} {HACKER_RED}Critical:{RESET} {critical_vulns} vulnerabilities\n\
{BOLD}║{RESET} {ERROR}High:{RESET} {high_vulns} vulnerabilities\n\
{BOLD}║{RESET} {MATRIX_GREEN}Total Found:{RESET} {total_vulns} vulnerabilities\n\
{BOLD}╠──────────────────────────────────────────────────────────────────────────────╣{RESET}\n\
{BOLD}║{RESET} {ELECTRIC_PURPLE}Tools:{RESET} {tools_preview}\n\
{MATRIX_GREEN}{BOLD}╚══════════════════════════════════════════════════════════════════════════════╝{RESET}\n",
        tools_used.len()
    )
}

fn render_tool_output(tool: &str, output: &str, success: bool) -> String {
    let status_color = if success { MATRIX_GREEN } else { HACKER_RED };
    let status_text = if success { "SUCCESS" } else { "FAILED" };
    let mut formatted = format!(
        "\n{BOLD}╭─ {} OUTPUT ─────────────────────────────────────────────╮{RESET}\n\
{BOLD}│{RESET} {status_color}Status: {status_text}{RESET}\n\
{BOLD}├─────────────────────────────────────────────────────────────────────────────┤{RESET}\n",
        tool.to_ascii_uppercase()
    );
    let lines: Vec<&str> = output.split('\n').collect();
    for line in lines.iter().take(20) {
        if !line.trim().is_empty() {
            let lower = line.to_ascii_lowercase();
            let color = if ["error", "failed", "denied"]
                .iter()
                .any(|kw| lower.contains(kw))
            {
                ERROR
            } else if ["found", "discovered", "vulnerable"]
                .iter()
                .any(|kw| lower.contains(kw))
            {
                MATRIX_GREEN
            } else if ["warning", "timeout"].iter().any(|kw| lower.contains(kw)) {
                WARNING
            } else {
                BRIGHT_WHITE
            };
            formatted.push_str(&format!(
                "{BOLD}│{RESET} {color}{}{RESET}\n",
                truncate_chars(line, 75)
            ));
        }
    }
    if lines.len() > 20 {
        formatted.push_str(&format!(
            "{BOLD}│{RESET} {TERMINAL_GRAY}... ({} more lines truncated){RESET}\n",
            lines.len() - 20
        ));
    }
    formatted.push_str(&format!(
        "{BOLD}╰─────────────────────────────────────────────────────────────────────────────╯{RESET}"
    ));
    formatted
}

async fn create_vulnerability_card(body: &Value) -> Result<(u16, Value), ApiError> {
    if !has_data(body)? {
        return Ok((400, json!({"error": "No data provided"})));
    }
    Ok((
        200,
        json!({
            "success": true,
            "vulnerability_card": render_vulnerability_card(body),
            "timestamp": timestamp_now(),
        }),
    ))
}

async fn create_summary_report(body: &Value) -> Result<(u16, Value), ApiError> {
    if !has_data(body)? {
        return Ok((400, json!({"error": "No data provided"})));
    }
    Ok((
        200,
        json!({
            "success": true,
            "summary_report": render_summary_report(body),
            "timestamp": timestamp_now(),
        }),
    ))
}

async fn format_tool_output(body: &Value) -> Result<(u16, Value), ApiError> {
    if !has_data(body)? || body.get("tool").is_none() || body.get("output").is_none() {
        return Ok((400, json!({"error": "Tool and output data required"})));
    }
    let tool = str_field(body, "tool", "");
    let output = str_field(body, "output", "");
    let success = body.get("success").is_none_or(py_truthy);
    Ok((
        200,
        json!({
            "success": true,
            "formatted_output": render_tool_output(tool, output, success),
            "timestamp": timestamp_now(),
        }),
    ))
}
