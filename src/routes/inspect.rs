use serde_json::{Value, json};

use super::inspect_logic::*;

use crate::{
    error::ApiError,
    pyfmt::{py_str, py_truthy},
    tools::run,
};

pub async fn graphql_scanner(app: &crate::App, body: &Value) -> Result<(u16, Value), ApiError> {
    let endpoint = match required(body, "endpoint", "GraphQL endpoint parameter is required") {
        Ok(value) => value,
        Err(error) => return Ok((400, error)),
    };
    let introspection = body.get("introspection").is_none_or(py_truthy);
    let query_depth = body.get("query_depth").cloned().unwrap_or(json!(10));
    let _mutations = body.get("test_mutations").is_none_or(py_truthy);
    let endpoint_str = py_str(&endpoint);
    let mut results = json!({
        "endpoint": endpoint,
        "tests_performed": [],
        "vulnerabilities": [],
        "recommendations": []
    });
    if introspection {
        let clean = clean_introspection_query();
        let command = format!(
            "curl -s -X POST -H 'Content-Type: application/json' -d '{{\"query\":\"{clean}\"}}' '{endpoint_str}'"
        );
        let result = run::command(app, &command, false).await?;
        results["tests_performed"]
            .as_array_mut()
            .unwrap()
            .push(json!("introspection_query"));
        if stdout_of(&result).contains("data") {
            push_vuln(
                &mut results,
                "introspection_enabled",
                "MEDIUM",
                "GraphQL introspection is enabled",
            );
        }
    }
    let depth = match repeat_count(&query_depth) {
        Ok(count) => count,
        Err(kind) => {
            return Ok(server_error(format!(
                "can't multiply sequence by non-int of type '{kind}'"
            )));
        }
    };
    let deep = deep_query(depth);
    let command = format!(
        "curl -s -X POST -H 'Content-Type: application/json' -d '{{\"query\":\"{deep}\"}}' {endpoint_str}"
    );
    let depth_result = run::command(app, &command, false).await?;
    results["tests_performed"]
        .as_array_mut()
        .unwrap()
        .push(json!("query_depth_analysis"));
    if !stdout_of(&depth_result).to_lowercase().contains("error") {
        push_vuln(
            &mut results,
            "no_query_depth_limit",
            "HIGH",
            &format!(
                "No query depth limiting detected (tested depth: {})",
                py_str(&query_depth)
            ),
        );
    }
    let batch = batch_query();
    let command =
        format!("curl -s -X POST -H 'Content-Type: application/json' -d '{batch}' {endpoint_str}");
    let batch_result = run::command(app, &command, false).await?;
    results["tests_performed"]
        .as_array_mut()
        .unwrap()
        .push(json!("batch_query_testing"));
    if stdout_of(&batch_result).contains("data")
        && batch_result.get("success").is_some_and(py_truthy)
    {
        push_vuln(
            &mut results,
            "batch_queries_allowed",
            "MEDIUM",
            "Batch queries are allowed without rate limiting",
        );
    }
    if !results["vulnerabilities"].as_array().unwrap().is_empty() {
        results["recommendations"] = json!([
            "Disable introspection in production",
            "Implement query depth limiting",
            "Add rate limiting for batch queries",
            "Implement query complexity analysis",
            "Add authentication for sensitive operations"
        ]);
    }
    Ok((
        200,
        json!({"success": true, "graphql_scan_results": results}),
    ))
}

pub async fn jwt_analyzer(app: &crate::App, body: &Value) -> Result<(u16, Value), ApiError> {
    let token = match required(body, "jwt_token", "JWT token parameter is required") {
        Ok(value) => value,
        Err(error) => return Ok((400, error)),
    };
    let target_url = body.get("target_url").cloned().unwrap_or(json!(""));
    let token_str = match token.as_str() {
        Some(text) => text.to_string(),
        None => {
            return Ok(server_error(format!(
                "object of type '{}' has no len()",
                type_name(&token)
            )));
        }
    };
    let mut results = json!({
        "token": truncate_token(&token_str),
        "vulnerabilities": [],
        "token_info": {},
        "attack_vectors": []
    });
    jwt_inspect(&token_str, &mut results);
    if py_truthy(&target_url) {
        let parts: Vec<&str> = token_str.split('.').collect();
        if parts.len() >= 2 {
            let none_header = b64_encode(br#"{"alg":"none","typ":"JWT"}"#)
                .trim_end_matches('=')
                .to_string();
            let none_token = format!("{none_header}.{}.", parts[1]);
            let command = format!(
                "curl -s -H 'Authorization: Bearer {none_token}' '{}'",
                py_str(&target_url)
            );
            let none_result = run::command(app, &command, false).await?;
            let stdout = stdout_of(&none_result);
            if stdout.contains("200") || stdout.to_lowercase().contains("success") {
                push_vuln(
                    &mut results,
                    "none_algorithm_accepted",
                    "CRITICAL",
                    "Server accepts tokens with 'none' algorithm",
                );
            }
        }
    }
    Ok((
        200,
        json!({"success": true, "jwt_analysis_results": results}),
    ))
}

pub async fn api_schema_analyzer(app: &crate::App, body: &Value) -> Result<(u16, Value), ApiError> {
    let schema_url = match required(body, "schema_url", "Schema URL parameter is required") {
        Ok(value) => value,
        Err(error) => return Ok((400, error)),
    };
    let schema_type = body.get("schema_type").cloned().unwrap_or(json!("openapi"));
    let command = format!("curl -s '{}'", py_str(&schema_url));
    let result = run::command(app, &command, true).await?;
    if !result.get("success").is_some_and(py_truthy) {
        return Ok((400, json!({"error": "Failed to fetch API schema"})));
    }
    let mut analysis = json!({
        "schema_url": schema_url,
        "schema_type": schema_type,
        "endpoints_found": [],
        "security_issues": [],
        "recommendations": []
    });
    if let Err(message) = schema_analyze(&schema_type, stdout_of(&result), &mut analysis) {
        return Ok(server_error(message));
    }
    Ok((
        200,
        json!({"success": true, "schema_analysis_results": analysis}),
    ))
}

fn required(body: &Value, key: &str, message: &str) -> Result<Value, Value> {
    let value = body.get(key).cloned().unwrap_or(json!(""));
    if py_truthy(&value) {
        Ok(value)
    } else {
        Err(json!({"error": message}))
    }
}

fn server_error(message: String) -> (u16, Value) {
    (500, json!({"error": format!("Server error: {message}")}))
}

fn stdout_of(result: &Value) -> &str {
    result.get("stdout").and_then(Value::as_str).unwrap_or("")
}

pub(super) fn push_vuln(results: &mut Value, kind: &str, severity: &str, description: &str) {
    results["vulnerabilities"]
        .as_array_mut()
        .unwrap()
        .push(json!({"type": kind, "severity": severity, "description": description}));
}

pub(super) fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(n) => {
            if n.is_f64() {
                "float"
            } else {
                "int"
            }
        }
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

fn repeat_count(v: &Value) -> Result<usize, &'static str> {
    match v {
        Value::Bool(b) => Ok(usize::from(*b)),
        Value::Number(n) => n
            .as_i64()
            .map(|i| i.max(0) as usize)
            .or_else(|| n.as_u64().map(|u| u as usize))
            .ok_or("float"),
        Value::Null => Err("NoneType"),
        Value::String(_) => Err("str"),
        Value::Array(_) => Err("list"),
        Value::Object(_) => Err("dict"),
    }
}

#[cfg(test)]
#[path = "inspect_tests.rs"]
mod tests;
