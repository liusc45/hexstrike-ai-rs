use serde_json::{Value, json};

use super::{Answer, MAX, MIN, Pool, Settings, internal, params, success, type_name};
use crate::{
    error::ApiError,
    pyfmt::{py_str, py_truthy},
    util::lock,
};

fn sequence(value: &Value) -> Option<Vec<Value>> {
    match value {
        Value::Array(items) => Some(items.clone()),
        Value::String(s) => Some(s.chars().map(|c| json!(c)).collect()),
        Value::Object(map) => Some(map.keys().map(|s| json!(s)).collect()),
        _ => None,
    }
}

fn update_thresholds(settings: &mut Settings, update: &Value) -> Result<(), ApiError> {
    if let Some(map) = update.as_object() {
        settings.thresholds.extend(map.clone());
        return Ok(());
    }
    let items = sequence(update)
        .ok_or_else(|| internal(&format!("'{}' object is not iterable", type_name(update))))?;
    for (index, pair) in items.iter().enumerate() {
        let parts = sequence(pair).ok_or_else(|| {
            internal(&format!(
                "cannot convert dictionary update sequence element #{index} to a sequence"
            ))
        })?;
        let [key, value] = parts.as_slice() else {
            return Err(internal(&format!(
                "dictionary update sequence element #{index} has length {}; 2 is required",
                parts.len()
            )));
        };
        if key.is_array() || key.is_object() {
            return Err(internal(&format!("unhashable type: '{}'", type_name(key))));
        }
        if !key.is_string() {
            settings.mixed_key.get_or_insert(type_name(key));
            continue;
        }
        settings.thresholds.insert(py_str(key), value.clone());
    }
    Ok(())
}

pub(super) async fn auto_scaling(state: &Pool, body: &Value) -> Answer {
    let params = params(body)?;
    let mut settings = lock(&state.settings);
    settings.enabled = params.get("enabled").cloned().unwrap_or(Value::Bool(true));
    if let Some(update) = params.get("thresholds").filter(|v| py_truthy(v)) {
        update_thresholds(&mut settings, update)?;
    }
    settings.check_threshold_keys()?;
    success(
        json!({"auto_scaling_enabled":settings.enabled,"resource_thresholds":settings.thresholds}),
    )
}

pub(super) async fn scale_pool(state: &Pool, body: &Value) -> Answer {
    let params = params(body)?;
    let Some(action @ ("up" | "down")) = params.get("action").and_then(Value::as_str) else {
        return Ok((400, json!({"error":"Action must be 'up' or 'down'"})));
    };
    let one = json!(1);
    let count = params.get("count").unwrap_or(&one);
    let up = action == "up";
    let amount = count
        .as_f64()
        .or_else(|| count.as_bool().map(|b| f64::from(u8::from(b))))
        .ok_or_else(|| {
            internal(&format!(
                "unsupported operand type(s) for {}: 'int' and '{}'",
                if up { "+" } else { "-" },
                type_name(count)
            ))
        })?;
    let mut settings = lock(&state.settings);
    let previous = settings.workers;
    if up && previous as f64 + amount > MAX as f64 {
        return Ok((
            400,
            json!({"error":format!("Cannot scale up: would exceed max workers ({MAX})")}),
        ));
    }
    if !up && previous as f64 - amount < MIN as f64 {
        return Ok((
            400,
            json!({"error":format!("Cannot scale down: would go below min workers ({MIN})")}),
        ));
    }
    let n = count
        .as_i64()
        .or_else(|| count.as_bool().map(i64::from))
        .ok_or_else(|| internal("'float' object cannot be interpreted as an integer"))?;
    let current = i128::from(previous) + if up { i128::from(n) } else { -i128::from(n) };
    if n > 0 {
        settings.workers = current as i64;
    }
    success(
        json!({"message":format!("Scaled {action} by {} workers",py_str(count)),
        "previous_workers":previous,"current_workers":current}),
    )
}
