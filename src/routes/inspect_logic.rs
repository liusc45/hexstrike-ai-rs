use serde_json::{Value, json};

use super::inspect::{push_vuln, type_name};
use crate::pyfmt::py_truthy;

pub(super) fn clean_introspection_query() -> String {
    let raw = "\n            {\n                __schema {\n                    types {\n                        name\n                        fields {\n                            name\n                            type {\n                                name\n                            }\n                        }\n                    }\n                }\n            }\n            ";
    raw.replace('\n', " ").replace("  ", " ").trim().to_string()
}

pub(super) fn deep_query(depth: usize) -> String {
    format!("{}field{}", "{ ".repeat(depth), " }".repeat(depth))
}

pub(super) fn batch_query() -> String {
    format!("[{}]", [r#"{"query":"{field}"}"#].repeat(10).join(","))
}

pub(super) fn truncate_token(token: &str) -> String {
    let chars: Vec<char> = token.chars().collect();
    if chars.len() > 50 {
        format!("{}...", chars[..50].iter().collect::<String>())
    } else {
        token.to_string()
    }
}

pub(super) fn b64_encode(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let n = ((chunk[0] as u32) << 16)
            | ((chunk.get(1).copied().unwrap_or(0) as u32) << 8)
            | chunk.get(2).copied().unwrap_or(0) as u32;
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

pub(super) fn b64_decode(text: &str) -> Result<Vec<u8>, String> {
    let mut sextets = Vec::new();
    for c in text.chars() {
        if c == '=' {
            break;
        }
        let v = match c {
            'A'..='Z' => c as u32 - 65,
            'a'..='z' => c as u32 - 71,
            '0'..='9' => c as u32 + 4,
            '+' => 62,
            '/' => 63,
            _ => continue,
        };
        sextets.push(v);
    }
    if sextets.len() % 4 == 1 {
        return Err(format!(
            "Invalid base64-encoded string: number of data characters ({}) cannot be 1 more than a multiple of 4",
            sextets.len()
        ));
    }
    let mut out = Vec::new();
    for chunk in sextets.chunks(4) {
        let mut n = 0u32;
        for &v in chunk {
            n = (n << 6) | v;
        }
        n <<= 6 * (4 - chunk.len() as u32);
        out.push((n >> 16) as u8);
        if chunk.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(n as u8);
        }
    }
    Ok(out)
}

pub(super) fn py_json_loads(bytes: &[u8]) -> Result<Value, String> {
    let text = std::str::from_utf8(bytes).map_err(|e| {
        let pos = e.valid_up_to();
        format!(
            "'utf-8' codec can't decode byte 0x{:02x} in position {pos}: invalid start byte",
            bytes[pos]
        )
    })?;
    serde_json::from_str(text).map_err(|e| {
        let line = e.line();
        let column = e.column().max(1);
        let mut char_pos = column - 1;
        for prev in text.split('\n').take(line - 1) {
            char_pos += prev.chars().count() + 1;
        }
        let kind = if e.classify() == serde_json::error::Category::Data {
            "Extra data"
        } else {
            "Expecting value"
        };
        format!("{kind}: line {line} column {column} (char {char_pos})")
    })
}

pub(super) fn jwt_inspect(token: &str, results: &mut Value) {
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() < 2 {
        return;
    }
    let header_b64 = format!(
        "{}{}",
        parts[0],
        "=".repeat(4 - parts[0].chars().count() % 4)
    );
    let payload_b64 = format!(
        "{}{}",
        parts[1],
        "=".repeat(4 - parts[1].chars().count() % 4)
    );
    let decoded = (|| {
        let header = py_json_loads(&b64_decode(&header_b64)?)?;
        let payload = py_json_loads(&b64_decode(&payload_b64)?)?;
        Ok::<_, String>((header, payload))
    })();
    let (header, payload) = match decoded {
        Ok(pair) => pair,
        Err(error) => {
            push_vuln(
                results,
                "malformed_token",
                "HIGH",
                &format!("Token decoding failed: {error}"),
            );
            return;
        }
    };
    let Some(header_map) = header.as_object() else {
        push_vuln(
            results,
            "malformed_token",
            "HIGH",
            &format!(
                "Token decoding failed: '{}' object has no attribute 'get'",
                type_name(&header)
            ),
        );
        return;
    };
    results["token_info"] = json!({
        "header": header,
        "payload": payload,
        "algorithm": header_map.get("alg").cloned().unwrap_or(json!("unknown"))
    });
    let alg_raw = header_map.get("alg").cloned().unwrap_or(json!(""));
    let Ok(algorithm) = lower(&alg_raw) else {
        push_vuln(
            results,
            "malformed_token",
            "HIGH",
            &format!(
                "Token decoding failed: '{}' object has no attribute 'lower'",
                type_name(&alg_raw)
            ),
        );
        return;
    };
    if algorithm == "none" {
        push_vuln(
            results,
            "none_algorithm",
            "CRITICAL",
            "JWT uses 'none' algorithm - no signature verification",
        );
    }
    if matches!(algorithm.as_str(), "hs256" | "hs384" | "hs512") {
        results["attack_vectors"]
            .as_array_mut()
            .unwrap()
            .push(json!("hmac_key_confusion"));
        push_vuln(
            results,
            "hmac_algorithm",
            "MEDIUM",
            "HMAC algorithm detected - vulnerable to key confusion attacks",
        );
    }
    let Some(payload_map) = payload.as_object() else {
        push_vuln(
            results,
            "malformed_token",
            "HIGH",
            &format!(
                "Token decoding failed: '{}' object has no attribute 'get'",
                type_name(&payload)
            ),
        );
        return;
    };
    if !py_truthy(payload_map.get("exp").unwrap_or(&Value::Null)) {
        push_vuln(
            results,
            "no_expiration",
            "HIGH",
            "JWT token has no expiration time",
        );
    }
}

pub(super) fn lower(v: &Value) -> Result<String, String> {
    v.as_str()
        .map(str::to_lowercase)
        .ok_or_else(|| format!("'{}' object has no attribute 'lower'", type_name(v)))
}

pub(super) fn as_dict<'a>(
    v: &'a Value,
    method: &str,
) -> Result<&'a serde_json::Map<String, Value>, String> {
    v.as_object()
        .ok_or_else(|| format!("'{}' object has no attribute '{method}'", type_name(v)))
}

pub(super) fn py_iter(v: &Value) -> Result<Vec<Value>, String> {
    match v {
        Value::Array(a) => Ok(a.clone()),
        Value::Object(o) => Ok(o.keys().cloned().map(Value::String).collect()),
        Value::String(s) => Ok(s.chars().map(|c| Value::String(c.to_string())).collect()),
        _ => Err(format!("'{}' object is not iterable", type_name(v))),
    }
}

pub(super) fn schema_analyze(
    schema_type: &Value,
    content: &str,
    analysis: &mut Value,
) -> Result<(), String> {
    let schema_data: Value = match serde_json::from_str(content) {
        Ok(value) => value,
        Err(_) => {
            analysis["security_issues"].as_array_mut().unwrap().push(json!({"endpoint": "schema", "issue": "invalid_json", "severity": "HIGH", "description": "Schema is not valid JSON"}));
            return Ok(());
        }
    };
    let kind = lower(schema_type)?;
    if kind == "openapi" || kind == "swagger" {
        let empty_obj = json!({});
        let paths = as_dict(&schema_data, "get")?
            .get("paths")
            .unwrap_or(&empty_obj);
        for (path, methods) in as_dict(paths, "items")? {
            for (method, details) in as_dict(methods, "items")? {
                let Some(details) = details.as_object() else {
                    continue;
                };
                let empty_str = json!("");
                let empty_arr = json!([]);
                let parameters = details.get("parameters").unwrap_or(&empty_arr);
                let security = details.get("security").unwrap_or(&empty_arr);
                analysis["endpoints_found"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({
                        "path": path,
                        "method": method.to_uppercase(),
                        "summary": details.get("summary").unwrap_or(&empty_str),
                        "parameters": parameters,
                        "security": security
                    }));
                if !py_truthy(security) {
                    analysis["security_issues"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!({
                            "endpoint": format!("{} {}", method.to_uppercase(), path),
                            "issue": "no_authentication",
                            "severity": "MEDIUM",
                            "description": "Endpoint has no authentication requirements"
                        }));
                }
                for param in py_iter(parameters)? {
                    let name = as_dict(&param, "get")?.get("name").unwrap_or(&empty_str);
                    let param_name = lower(name)?;
                    if ["password", "token", "key", "secret"]
                        .iter()
                        .any(|s| param_name.contains(*s))
                    {
                        analysis["security_issues"]
                            .as_array_mut()
                            .unwrap()
                            .push(json!({
                                "endpoint": format!("{} {}", method.to_uppercase(), path),
                                "issue": "sensitive_parameter",
                                "severity": "HIGH",
                                "description": format!("Sensitive parameter detected: {param_name}")
                            }));
                    }
                }
            }
        }
    }
    if !analysis["security_issues"].as_array().unwrap().is_empty() {
        analysis["recommendations"] = json!([
            "Implement authentication for all endpoints",
            "Use HTTPS for all API communications",
            "Validate and sanitize all input parameters",
            "Implement rate limiting",
            "Add proper error handling",
            "Use secure headers (CORS, CSP, etc.)"
        ]);
    }
    Ok(())
}
