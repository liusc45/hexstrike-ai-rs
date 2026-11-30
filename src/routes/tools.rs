use axum::{
    Json,
    body::Bytes,
    extract::{Path, State},
    http::StatusCode,
};
use serde_json::Value;

use crate::{Shared, error::ApiError, routes::inspect, tools::run};

pub async fn tool(
    State(app): State<Shared>,
    Path(name): Path<String>,
    body: Bytes,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let spec = app
        .tools
        .get(&name)
        .ok_or_else(|| ApiError::unknown_tool(&name))?;
    if spec.manual && !crate::tools::IN_PROCESS.contains(&name.as_str()) {
        return Err(ApiError::not_implemented(&format!(
            "/api/tools/{name}: {}",
            spec.manual_reason
        )));
    }
    let parsed = super::json_body(body)?;
    let (status, value) = match name.as_str() {
        "graphql_scanner" => inspect::graphql_scanner(&app, &parsed).await?,
        "jwt_analyzer" => inspect::jwt_analyzer(&app, &parsed).await?,
        "api_schema_analyzer" => inspect::api_schema_analyzer(&app, &parsed).await?,
        _ => run::call(&app, spec, &parsed).await?,
    };
    Ok((
        StatusCode::from_u16(status).unwrap_or(StatusCode::OK),
        Json(value),
    ))
}
