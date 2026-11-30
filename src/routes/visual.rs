use axum::http::StatusCode;
use serde_json::{Value, json};

use crate::{App, error::ApiError, pyfmt::py_truthy};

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

async fn create_vulnerability_card(body: &Value) -> Result<(u16, Value), ApiError> {
    if !has_data(body)? {
        return Ok((400, json!({"error": "No data provided"})));
    }
    Err(server_error(
        "type object 'ModernVisualEngine' has no attribute 'render_vulnerability_card'",
    ))
}

async fn create_summary_report(body: &Value) -> Result<(u16, Value), ApiError> {
    if !has_data(body)? {
        return Ok((400, json!({"error": "No data provided"})));
    }
    Err(server_error(
        "'ModernVisualEngine' object has no attribute 'create_summary_report'",
    ))
}

async fn format_tool_output(body: &Value) -> Result<(u16, Value), ApiError> {
    if !has_data(body)? || body.get("tool").is_none() || body.get("output").is_none() {
        return Ok((400, json!({"error": "Tool and output data required"})));
    }
    Err(server_error(
        "type object 'ModernVisualEngine' has no attribute 'format_tool_output'",
    ))
}
