use axum::{Json, body::Bytes, extract::State, http::StatusCode};
use serde_json::{Value, json};

use crate::{Shared, error::ApiError, executor::Spawn, pyfmt::py_truthy, tools::run};

pub async fn command(
    State(app): State<Shared>,
    body: Bytes,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    if !app.config.allow_shell {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "/api/command is disabled; start hexstrike with --allow-shell to enable it",
        ));
    }
    let body = super::json_body(body)?;
    let command = body
        .get("command")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if command.is_empty() {
        return Ok((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Command parameter is required"})),
        ));
    }
    let use_cache = body.get("use_cache").map(py_truthy).unwrap_or(true);
    let value = run::execute(
        &app,
        &run::cache_key(command, &Value::Null),
        command,
        Spawn::shell(command).with_path(app.config.search_path.as_deref()),
        app.config.command_timeout,
        use_cache,
    )
    .await;
    Ok((StatusCode::OK, Json(value)))
}
