pub mod bugbounty;
mod command;
pub mod ctf;
pub mod errors;
mod families;
mod files;
pub mod inspect;
mod inspect_logic;
pub mod intel;
pub mod proc;
mod processes;
mod system;
mod tools;
pub mod visual;

use std::sync::Arc;

use axum::{
    Router,
    extract::{DefaultBodyLimit, Path, Request, State},
    middleware::{self, Next},
    response::Response,
    routing::{delete, get, post},
};
use serde_json::Value;

use crate::{App, error::ApiError};

const JSON_BODY_LIMIT: usize = 2 * 1024 * 1024;
const FILES_BODY_LIMIT: usize = 101 * 1024 * 1024;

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
    let file_routes = Router::new()
        .route("/api/files/create", post(files::create))
        .route("/api/files/modify", post(files::modify))
        .route(
            "/api/files/delete",
            delete(files::delete).post(files::delete),
        )
        .route("/api/files/list", get(files::list))
        .layer(DefaultBodyLimit::max(FILES_BODY_LIMIT));

    let json_routes = Router::new()
        .route("/health", get(system::health))
        .route("/api/command", post(command::command))
        .route("/api/tools/{name}", post(tools::tool))
        .route("/api/processes/list", get(processes::list))
        .route("/api/processes/dashboard", get(processes::dashboard))
        .route("/api/processes/status/{pid}", get(processes::status))
        .route("/api/processes/terminate/{pid}", post(processes::terminate))
        .route("/api/processes/pause/{pid}", post(processes::pause))
        .route("/api/processes/resume/{pid}", post(processes::resume))
        .route(
            "/api/process/{*rest}",
            get(families::proc).post(families::proc),
        )
        .route("/api/ctf/{*rest}", post(families::ctf))
        .route("/api/payloads/generate", post(files::payload))
        .route("/api/cache/stats", get(system::cache_stats))
        .route("/api/cache/clear", post(system::cache_clear))
        .route("/api/telemetry", get(system::telemetry))
        .route(
            "/api/error-handling/{*rest}",
            get(families::errors).post(families::errors),
        )
        .route(
            "/api/python/{*rest}",
            post(removed("/api/python/")).delete(removed("/api/python/")),
        )
        .route("/api/visual/{*rest}", post(families::visual))
        .route("/api/ai/{*rest}", post(pending("/api/ai/")))
        .route("/api/bugbounty/{*rest}", post(families::bugbounty))
        .route("/api/vuln-intel/{*rest}", post(pending("/api/vuln-intel/")))
        .route("/api/intelligence/{*rest}", post(families::intel))
        .fallback(system::not_found)
        .layer(DefaultBodyLimit::max(JSON_BODY_LIMIT));

    json_routes
        .merge(file_routes)
        .layer(middleware::from_fn(json_only))
        .layer(middleware::from_fn_with_state(app.clone(), require_token))
        .with_state(app)
}

async fn json_only(request: Request, next: Next) -> Result<Response, ApiError> {
    let headers = request.headers();
    let has_body = headers
        .get(axum::http::header::CONTENT_LENGTH)
        .is_some_and(|len| std::str::from_utf8(len.as_bytes()).is_ok_and(|len| len != "0"))
        || headers.contains_key(axum::http::header::TRANSFER_ENCODING);
    let is_json = headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .split(';')
                .next()
                .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("application/json"))
        });
    if has_body && !is_json {
        return Err(ApiError::new(
            axum::http::StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Content-Type must be application/json",
        ));
    }
    Ok(next.run(request).await)
}

async fn require_token(
    State(app): State<Arc<App>>,
    request: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let Some(token) = app.config.token.as_deref() else {
        return Ok(next.run(request).await);
    };
    if request.uri().path() == "/health" {
        return Ok(next.run(request).await);
    }
    let presented = request
        .headers()
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    if presented.is_some_and(|value| constant_eq(value.as_bytes(), token.as_bytes())) {
        Ok(next.run(request).await)
    } else {
        Err(ApiError::new(
            axum::http::StatusCode::UNAUTHORIZED,
            "unauthorized",
        ))
    }
}

fn constant_eq(left: &[u8], right: &[u8]) -> bool {
    let mut diff = left.len() ^ right.len();
    for (a, b) in left.iter().zip(right.iter()) {
        diff |= (*a ^ *b) as usize;
    }
    diff == 0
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
