use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};

#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub body: Value,
}

impl ApiError {
    pub fn new(status: StatusCode, message: &str) -> Self {
        Self {
            status,
            body: json!({"error": message, "success": false}),
        }
    }

    pub fn bad_request(message: &str) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }

    pub fn internal(message: &str) -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Server error: {message}"),
        )
    }

    pub fn unknown_tool(route: &str) -> Self {
        Self::new(StatusCode::NOT_FOUND, &format!("Unknown tool: {route}"))
    }

    pub fn not_implemented(route: &str) -> Self {
        Self {
            status: StatusCode::NOT_IMPLEMENTED,
            body: json!({
                "error": format!("Not implemented in hexstrike-rs yet: {route}"),
                "success": false,
                "not_implemented": true,
            }),
        }
    }

    pub fn removed(what: &str) -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            &format!("{what} was removed in hexstrike-rs"),
        )
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(self.body)).into_response()
    }
}
