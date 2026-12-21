mod forensics;
mod unicode;
mod workflows;

use axum::http::StatusCode;
use serde_json::Value;

use crate::{App, error::ApiError};

pub(super) type Reply = Result<(u16, Value), ApiError>;

pub async fn handle(app: &App, rest: &str, _query: &str, body: &Value) -> Reply {
    match rest {
        "create-challenge-workflow" => workflows::create_challenge_workflow(params(body)?).await,
        "auto-solve-challenge" => workflows::auto_solve_challenge(params(body)?).await,
        "team-strategy" => workflows::team_strategy(params(body)?).await,
        "cryptography-solver" => forensics::cryptography_solver(params(body)?).await,
        "forensics-analyzer" => forensics::forensics_analyzer(app, params(body)?).await,
        "suggest-tools" | "binary-analyzer" => {
            Err(ApiError::not_implemented(&format!("/api/ctf/{rest}")))
        }
        _ => Err(ApiError::new(
            StatusCode::NOT_FOUND,
            &format!("No route for /api/ctf/{rest}"),
        )),
    }
}

pub(super) fn server_error(message: &str) -> ApiError {
    let mut error = ApiError::internal(message);
    if let Some(map) = error.body.as_object_mut() {
        map.remove("success");
    }
    error
}

pub(super) fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_f64() => "float",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

pub(super) fn missing_attr(value: &Value, method: &str) -> ApiError {
    server_error(&format!(
        "'{}' object has no attribute '{method}'",
        type_name(value)
    ))
}

fn params(body: &Value) -> Result<&Value, ApiError> {
    if body.is_null() {
        return Err(server_error(
            "400 Bad Request: The browser (or proxy) sent a request that this server could not understand.",
        ));
    }
    body.is_object()
        .then_some(body)
        .ok_or_else(|| missing_attr(body, "get"))
}
