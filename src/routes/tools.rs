use axum::{
    Json,
    body::Bytes,
    extract::{Path, State},
    http::StatusCode,
};
use serde_json::Value;

use crate::{Shared, error::ApiError, tools::run};

pub async fn tool(
    State(app): State<Shared>,
    Path(name): Path<String>,
    body: Bytes,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let spec = app
        .tools
        .get(&name)
        .ok_or_else(|| ApiError::unknown_tool(&name))?;
    if spec.manual {
        return Err(ApiError::not_implemented(&format!(
            "/api/tools/{name}: {}",
            spec.manual_reason
        )));
    }
    let (status, value) = run::call(&app, spec, &super::json_body(body)?).await?;
    Ok((
        StatusCode::from_u16(status).unwrap_or(StatusCode::OK),
        Json(value),
    ))
}
