use std::collections::HashMap;

use axum::{
    Json,
    body::Bytes,
    extract::{Query, State},
    http::StatusCode,
};
use serde_json::{Value, json};

use crate::{Shared, pyfmt::py_truthy};

pub async fn create(State(app): State<Shared>, body: Bytes) -> (StatusCode, Json<Value>) {
    let body = match super::json_body(body) {
        Ok(body) => body,
        Err(error) => return (error.status, Json(error.body)),
    };
    let name = text(&body, "filename");
    if name.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Filename is required"})),
        );
    }
    let content = body
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let binary = body.get("binary").map(py_truthy).unwrap_or(false);
    (
        StatusCode::OK,
        Json(app.files.create(&name, content, binary)),
    )
}

pub async fn modify(State(app): State<Shared>, body: Bytes) -> (StatusCode, Json<Value>) {
    let body = match super::json_body(body) {
        Ok(body) => body,
        Err(error) => return (error.status, Json(error.body)),
    };
    let name = text(&body, "filename");
    if name.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Filename is required"})),
        );
    }
    let content = body
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let append = body.get("append").map(py_truthy).unwrap_or(false);
    (
        StatusCode::OK,
        Json(app.files.modify(&name, content, append)),
    )
}

pub async fn delete(State(app): State<Shared>, body: Bytes) -> (StatusCode, Json<Value>) {
    let body = match super::json_body(body) {
        Ok(body) => body,
        Err(error) => return (error.status, Json(error.body)),
    };
    let name = text(&body, "filename");
    if name.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Filename is required"})),
        );
    }
    (StatusCode::OK, Json(app.files.delete(&name)))
}

pub async fn list(
    State(app): State<Shared>,
    Query(query): Query<HashMap<String, String>>,
) -> Json<Value> {
    Json(
        app.files
            .list(query.get("directory").map_or(".", String::as_str)),
    )
}

pub async fn payload(State(app): State<Shared>, body: Bytes) -> (StatusCode, Json<Value>) {
    let body = match super::json_body(body) {
        Ok(body) => body,
        Err(error) => return (error.status, Json(error.body)),
    };
    match app.files.payload(&body) {
        Ok(value) => (StatusCode::OK, Json(value)),
        Err(value) => (StatusCode::BAD_REQUEST, Json(value)),
    }
}

fn text(body: &Value, key: &str) -> String {
    body.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}
