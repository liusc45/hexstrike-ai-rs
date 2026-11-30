use axum::{
    Json,
    body::Bytes,
    extract::{Path, RawQuery, State},
    http::StatusCode,
};
use serde_json::Value;

use super::{bugbounty, ctf, errors, intel, json_body, proc, visual};
use crate::{Shared, error::ApiError};

type Answer = Result<(StatusCode, Json<Value>), ApiError>;

fn reply(result: Result<(u16, Value), ApiError>) -> Answer {
    let (status, value) = result?;
    Ok((
        StatusCode::from_u16(status).unwrap_or(StatusCode::OK),
        Json(value),
    ))
}

pub async fn bugbounty(
    State(app): State<Shared>,
    Path(rest): Path<String>,
    RawQuery(query): RawQuery,
    body: Bytes,
) -> Answer {
    let query = query.unwrap_or_default();
    reply(bugbounty::handle(&app, &rest, &query, &json_body(body)?).await)
}

pub async fn ctf(
    State(app): State<Shared>,
    Path(rest): Path<String>,
    RawQuery(query): RawQuery,
    body: Bytes,
) -> Answer {
    let query = query.unwrap_or_default();
    reply(ctf::handle(&app, &rest, &query, &json_body(body)?).await)
}

pub async fn errors(
    State(app): State<Shared>,
    Path(rest): Path<String>,
    RawQuery(query): RawQuery,
    body: Bytes,
) -> Answer {
    let query = query.unwrap_or_default();
    reply(errors::handle(&app.recovery, &app, &rest, &query, &json_body(body)?).await)
}

pub async fn intel(
    State(app): State<Shared>,
    Path(rest): Path<String>,
    RawQuery(query): RawQuery,
    body: Bytes,
) -> Answer {
    let query = query.unwrap_or_default();
    reply(intel::handle(&app, &rest, &query, &json_body(body)?).await)
}

pub async fn proc(
    State(app): State<Shared>,
    Path(rest): Path<String>,
    RawQuery(query): RawQuery,
    body: Bytes,
) -> Answer {
    let query = query.unwrap_or_default();
    reply(proc::handle(&app.pool, &app, &rest, &query, &json_body(body)?).await)
}

pub async fn visual(
    State(app): State<Shared>,
    Path(rest): Path<String>,
    RawQuery(query): RawQuery,
    body: Bytes,
) -> Answer {
    let query = query.unwrap_or_default();
    reply(visual::handle(&app, &rest, &query, &json_body(body)?).await)
}
