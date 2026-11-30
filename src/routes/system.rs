use axum::{Json, extract::State, http::StatusCode};
use serde_json::{Value, json};

use crate::{Shared, envelope::timestamp_now, health};

pub async fn health(State(app): State<Shared>) -> Json<Value> {
    Json(health::report(&app).await)
}

pub async fn cache_stats(State(app): State<Shared>) -> Json<Value> {
    Json(app.cache.stats())
}

pub async fn cache_clear(State(app): State<Shared>) -> Json<Value> {
    app.cache.clear();
    Json(json!({"success": true, "message": "Cache cleared"}))
}

pub async fn telemetry(State(app): State<Shared>) -> Json<Value> {
    Json(app.telemetry.stats().await)
}

pub async fn error_stats() -> Json<Value> {
    Json(json!({"statistics": {"total_errors": 0}, "success": true, "timestamp": timestamp_now()}))
}

pub async fn not_found(uri: axum::http::Uri) -> crate::error::ApiError {
    crate::error::ApiError::new(
        StatusCode::NOT_FOUND,
        &format!("No route for {}", uri.path()),
    )
}
