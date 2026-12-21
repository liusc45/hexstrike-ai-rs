use axum::{
    Json,
    body::Bytes,
    extract::{Path, RawQuery, State},
    http::{HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};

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

fn check_method(actual: &Method, expected: Option<Method>) -> Option<Response> {
    let expected = expected?;
    if actual == expected {
        return None;
    }
    let allow = HeaderValue::from_static(if expected == Method::GET {
        "GET"
    } else {
        "POST"
    });
    let mut response = (
        StatusCode::METHOD_NOT_ALLOWED,
        Json(json!({"error": "Method not allowed", "success": false})),
    )
        .into_response();
    response.headers_mut().insert(header::ALLOW, allow);
    Some(response)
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
    method: Method,
    Path(rest): Path<String>,
    RawQuery(query): RawQuery,
    body: Bytes,
) -> Response {
    if let Some(rejected) = check_method(&method, errors::expected_method(&rest)) {
        return rejected;
    }
    let query = query.unwrap_or_default();
    let body = match json_body(body) {
        Ok(body) => body,
        Err(error) => return error.into_response(),
    };
    reply(errors::handle(&app.recovery, &app, &rest, &query, &body).await).into_response()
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
    method: Method,
    Path(rest): Path<String>,
    RawQuery(query): RawQuery,
    body: Bytes,
) -> Response {
    if let Some(rejected) = check_method(&method, proc::expected_method(&rest)) {
        return rejected;
    }
    let query = query.unwrap_or_default();
    let body = match json_body(body) {
        Ok(body) => body,
        Err(error) => return error.into_response(),
    };
    reply(proc::handle(&app.pool, &app, &rest, &query, &body).await).into_response()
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
