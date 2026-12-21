mod catalog;

use std::{
    collections::{BTreeMap, VecDeque},
    sync::Mutex,
    time::{Duration, SystemTime},
};

use axum::http::{Method, StatusCode};
use serde::Serialize;
use serde_json::{Value, json};

use catalog::strategies;
pub use catalog::{classify, is_retryable};

use crate::{
    App,
    envelope::{iso, timestamp_now},
    error::ApiError,
    pyfmt::py_truthy,
    util::lock,
};

type Answer = Result<(u16, Value), ApiError>;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorType {
    Timeout,
    PermissionDenied,
    NetworkUnreachable,
    RateLimited,
    ToolNotFound,
    InvalidParameters,
    ResourceExhausted,
    AuthenticationFailed,
    TargetUnreachable,
    ParsingError,
    Unknown,
}

struct Failure {
    tool: String,
    kind: ErrorType,
    time: SystemTime,
}

#[derive(Default)]
pub struct Recovery {
    history: Mutex<VecDeque<Failure>>,
}

impl Recovery {
    pub fn record_failure(&self, tool: &str, kind: ErrorType, time: SystemTime) {
        let mut history = lock(&self.history);
        if history.len() == 1000 {
            history.pop_front();
        }
        history.push_back(Failure {
            tool: tool.into(),
            kind,
            time,
        });
    }
}

/// Returns the HTTP method expected by the original Python route for `/api/error-handling/{rest}`.
pub fn expected_method(rest: &str) -> Option<Method> {
    match rest {
        "statistics" | "fallback-chains" | "alternative-tools" => Some(Method::GET),
        "test-recovery" | "execute-with-recovery" | "classify-error" | "parameter-adjustments" => {
            Some(Method::POST)
        }
        _ => None,
    }
}

async fn statistics(state: &Recovery) -> Answer {
    let history = lock(&state.history);
    let stats = if history.is_empty() {
        json!({"total_errors": 0})
    } else {
        let mut types = BTreeMap::new();
        let mut tools = BTreeMap::new();
        let mut recent = VecDeque::new();
        let mut count = 0;
        let now = SystemTime::now();
        for failure in history.iter() {
            *types.entry(&failure.kind).or_insert(0) += 1;
            *tools.entry(&failure.tool).or_insert(0) += 1;
            if now.duration_since(failure.time).unwrap_or_default() < Duration::from_secs(3600) {
                count += 1;
                if recent.len() == 10 {
                    recent.pop_front();
                }
                recent.push_back(json!({"tool": failure.tool, "error_type": failure.kind, "timestamp": iso(failure.time)}));
            }
        }
        json!({"total_errors": history.len(), "error_counts_by_type": types,
            "error_counts_by_tool": tools, "recent_errors_count": count, "recent_errors": recent})
    };
    Ok((
        200,
        json!({"success": true, "statistics": stats, "timestamp": timestamp_now()}),
    ))
}

fn internal(message: &str) -> ApiError {
    let mut error = ApiError::internal(message);
    if let Value::Object(body) = &mut error.body {
        body.remove("success");
    }
    error
}

fn missing_attribute(value: &Value, attribute: &str) -> ApiError {
    let kind = match value {
        Value::Null => "NoneType",
        Value::Array(_) => "list",
        Value::Bool(_) => "bool",
        Value::String(_) => "str",
        Value::Object(_) => "dict",
        Value::Number(n) if n.is_f64() => "float",
        Value::Number(_) => "int",
    };
    internal(&format!("'{kind}' object has no attribute '{attribute}'"))
}

async fn classify_error(body: &Value) -> Answer {
    if body.is_null() {
        return Err(internal(
            "400 Bad Request: The browser (or proxy) sent a request that this server could not understand.",
        ));
    }
    let data = body
        .as_object()
        .ok_or_else(|| missing_attribute(body, "get"))?;
    let Some(message) = data.get("error_message").filter(|v| py_truthy(v)) else {
        return Ok((400, json!({"error": "error_message is required"})));
    };
    let kind = classify(
        message
            .as_str()
            .ok_or_else(|| missing_attribute(message, "lower"))?,
    );
    Ok((
        200,
        json!({"success": true, "error_type": kind, "recovery_strategies": strategies(kind), "timestamp": timestamp_now()}),
    ))
}

pub async fn handle(
    state: &Recovery,
    _app: &App,
    rest: &str,
    _query: &str,
    body: &Value,
) -> Answer {
    match rest {
        "statistics" => statistics(state).await,
        "classify-error" => classify_error(body).await,
        "test-recovery"
        | "fallback-chains"
        | "execute-with-recovery"
        | "parameter-adjustments"
        | "alternative-tools" => Err(ApiError::not_implemented(&format!(
            "/api/error-handling/{rest}"
        ))),
        _ => Err(ApiError::new(
            StatusCode::NOT_FOUND,
            &format!("No route for /api/error-handling/{rest}"),
        )),
    }
}
