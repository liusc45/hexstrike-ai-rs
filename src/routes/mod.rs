mod command;
mod files;
mod processes;
mod system;
mod tools;

use std::sync::Arc;

use axum::{
    Router,
    extract::{DefaultBodyLimit, Path},
    routing::{delete, get, post},
};
use serde_json::Value;

use crate::{App, error::ApiError};

const BODY_LIMIT: usize = 101 * 1024 * 1024;

pub fn router(app: Arc<App>) -> Router {
    let pending = |prefix: &'static str| {
        move |Path(rest): Path<String>| {
            std::future::ready(ApiError::not_implemented(&format!("{prefix}{rest}")))
        }
    };
    let removed = |prefix: &'static str| {
        move |Path(rest): Path<String>| {
            std::future::ready(ApiError::removed(&format!(
                "{prefix}{rest}: arbitrary Python execution"
            )))
        }
    };
    Router::new()
        .route("/health", get(system::health))
        .route("/api/command", post(command::command))
        .route("/api/tools/{name}", post(tools::tool))
        .route("/api/processes/list", get(processes::list))
        .route("/api/processes/dashboard", get(processes::dashboard))
        .route("/api/processes/status/{pid}", get(processes::status))
        .route("/api/processes/terminate/{pid}", post(processes::terminate))
        .route("/api/processes/pause/{pid}", post(processes::pause))
        .route("/api/processes/resume/{pid}", post(processes::resume))
        .route("/api/files/create", post(files::create))
        .route("/api/files/modify", post(files::modify))
        .route(
            "/api/files/delete",
            delete(files::delete).post(files::delete),
        )
        .route("/api/files/list", get(files::list))
        .route("/api/payloads/generate", post(files::payload))
        .route("/api/cache/stats", get(system::cache_stats))
        .route("/api/cache/clear", post(system::cache_clear))
        .route("/api/telemetry", get(system::telemetry))
        .route("/api/error-handling/statistics", get(system::error_stats))
        .route(
            "/api/error-handling/test-recovery",
            post(|| {
                std::future::ready(ApiError::not_implemented(
                    "/api/error-handling/test-recovery",
                ))
            }),
        )
        .route(
            "/api/python/{*rest}",
            post(removed("/api/python/")).delete(removed("/api/python/")),
        )
        .route("/api/visual/{*rest}", post(pending("/api/visual/")))
        .route("/api/ai/{*rest}", post(pending("/api/ai/")))
        .route("/api/bugbounty/{*rest}", post(pending("/api/bugbounty/")))
        .route("/api/vuln-intel/{*rest}", post(pending("/api/vuln-intel/")))
        .route(
            "/api/intelligence/{*rest}",
            post(pending("/api/intelligence/")),
        )
        .fallback(system::not_found)
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
        .with_state(app)
}

fn json_body(body: axum::body::Bytes) -> Result<Value, ApiError> {
    if body.is_empty() {
        return Ok(Value::Object(Default::default()));
    }
    let value: Value = serde_json::from_slice(&body)
        .map_err(|error| ApiError::bad_request(&format!("Invalid JSON body: {error}")))?;
    if !value.is_object() {
        return Err(ApiError::bad_request("JSON body must be an object"));
    }
    Ok(value)
}
