use std::{
    collections::VecDeque,
    path::Path,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

use axum::http::StatusCode;
use serde_json::{Map, Value, json};
use sysinfo::{Disks, System};

use crate::{
    App,
    envelope::timestamp_now,
    error::ApiError,
    pyfmt::{py_str, py_truthy},
    util::lock,
};

type Answer = Result<(u16, Value), ApiError>;
const MIN: i64 = 4;
const MAX: i64 = 32;
const CACHE_SIZE: u64 = 2000;

struct Settings {
    workers: i64,
    enabled: Value,
    thresholds: Map<String, Value>,
    mixed_key: Option<&'static str>,
}

pub struct Pool {
    settings: Mutex<Settings>,
    history: Mutex<VecDeque<(f64, f64)>>,
    cleared_counts: Mutex<(u64, u64)>,
}

impl Default for Pool {
    fn default() -> Self {
        Self {
            settings: Mutex::new(Settings {
                mixed_key: None,
                workers: MIN,
                enabled: Value::Bool(true),
                thresholds: [
                    ("cpu_high", 85.0),
                    ("memory_high", 90.0),
                    ("disk_high", 95.0),
                    ("load_high", 0.8),
                ]
                .into_iter()
                .map(|(key, value)| (key.into(), json!(value)))
                .collect(),
            }),
            history: Mutex::default(),
            cleared_counts: Mutex::default(),
        }
    }
}

pub async fn handle(state: &Pool, app: &App, rest: &str, _query: &str, body: &Value) -> Answer {
    match rest {
        "pool-stats" => pool_stats(state, app).await,
        "cache-stats" => cache_stats(state, app).await,
        "clear-cache" => clear_cache(state, app).await,
        "resource-usage" => resource_usage(state, app).await,
        "performance-dashboard" => performance_dashboard(state, app).await,
        "auto-scaling" => auto_scaling(state, body).await,
        "scale-pool" => scale_pool(state, body).await,
        "health-check" => health_check(state, app).await,
        _ => {
            if let Some(digits) = rest.strip_prefix("terminate-gracefully/")
                && digits.bytes().all(|b| b.is_ascii_digit())
                && let Ok(pid) = digits.parse::<u64>()
            {
                return terminate(app, pid, body).await;
            }
            if rest == "execute-async" || rest.starts_with("get-task-result/") {
                return Err(ApiError::not_implemented(&format!("/api/process/{rest}")));
            }
            Err(ApiError::new(
                StatusCode::NOT_FOUND,
                &format!("No route for /api/process/{rest}"),
            ))
        }
    }
}

fn success(mut response: Value) -> Answer {
    response["timestamp"] = json!(timestamp_now());
    response["success"] = json!(true);
    Ok((200, response))
}

fn internal(text: &str) -> ApiError {
    let mut error = ApiError::internal(text);
    if let Some(body) = error.body.as_object_mut() {
        body.remove("success");
    }
    error
}

fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_f64() => "float",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

fn params(body: &Value) -> Result<&Map<String, Value>, ApiError> {
    if body.is_null() {
        return Err(internal(
            "400 Bad Request: The browser (or proxy) sent a request that this server could not understand.",
        ));
    }
    body.as_object().ok_or_else(|| {
        internal(&format!(
            "'{}' object has no attribute 'get'",
            type_name(body)
        ))
    })
}

fn cache_snapshot(state: &Pool, app: &App) -> Value {
    let saved = lock(&state.cleared_counts);
    let stats = app.cache.stats();
    let hits = saved.0 + stats["hits"].as_u64().unwrap_or_default();
    let misses = saved.1 + stats["misses"].as_u64().unwrap_or_default();
    json!({
        "size": stats["size"], "max_size": CACHE_SIZE, "hit_count": hits, "miss_count": misses,
        "hit_rate": hits as f64 / (hits + misses).max(1) as f64 * 100.0,
        "utilization": stats["size"].as_u64().unwrap_or_default() as f64 / CACHE_SIZE as f64 * 100.0,
    })
}

async fn cache_stats(state: &Pool, app: &App) -> Answer {
    success(json!({"cache_stats":cache_snapshot(state, app)}))
}

async fn clear_cache(state: &Pool, app: &App) -> Answer {
    let mut saved = lock(&state.cleared_counts);
    let stats = app.cache.stats();
    saved.0 += stats["hits"].as_u64().unwrap_or_default();
    saved.1 += stats["misses"].as_u64().unwrap_or_default();
    app.cache.clear();
    success(json!({"message":"Cache cleared successfully"}))
}

fn free_space() -> (f64, f64) {
    let available = System::new().map_or(0, |mut system| {
        system.refresh_memory();
        system.available_memory()
    });
    let free = Disks::new_with_refreshed_list()
        .ok()
        .and_then(|disks| {
            disks
                .iter()
                .find(|disk| disk.mount_point() == Path::new("/"))
                .map(|disk| disk.available_space())
        })
        .unwrap_or_default();
    (available as f64 / 1073741824.0, free as f64 / 1073741824.0)
}

async fn sample(state: &Pool, app: &App) -> (Value, Value) {
    let (load, space) = tokio::join!(
        app.telemetry.metrics(),
        tokio::task::spawn_blocking(free_space)
    );
    let (available, free) = space.unwrap_or_default();
    let cpu = load["cpu_percent"].as_f64().unwrap_or_default();
    let memory = load["memory_percent"].as_f64().unwrap_or_default();
    let usage = json!({
        "cpu_percent": cpu, "memory_percent": memory, "disk_percent": load["disk_usage"].as_f64().unwrap_or_default(),
        "memory_available_gb": available, "disk_free_gb": free,
        "network_bytes_sent": load["network_io"]["bytes_sent"].as_u64().unwrap_or_default(),
        "network_bytes_recv": load["network_io"]["bytes_recv"].as_u64().unwrap_or_default(),
        "timestamp": SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64(),
    });
    let mut history = lock(&state.history);
    if history.len() == 100 {
        history.pop_front();
    }
    history.push_back((cpu, memory));
    let trends = if history.len() < 2 {
        json!({})
    } else {
        let count = history.len().min(10) as f64;
        let (cpu_sum, memory_sum) = history
            .iter()
            .rev()
            .take(10)
            .fold((0.0, 0.0), |(c, m), (cpu, mem)| (c + cpu, m + mem));
        json!({"cpu_avg_10":cpu_sum/count, "memory_avg_10":memory_sum/count,
               "measurements":history.len(), "trend_period_minutes":count/4.0})
    };
    (usage, trends)
}

async fn resource_usage(state: &Pool, app: &App) -> Answer {
    let (usage, trends) = sample(state, app).await;
    success(json!({"current_usage":usage,"usage_trends":trends}))
}

impl Settings {
    fn check_threshold_keys(&self) -> Result<(), ApiError> {
        if let Some(kind) = self.mixed_key {
            return Err(internal(&format!(
                "'<' not supported between instances of '{kind}' and 'str'"
            )));
        }
        Ok(())
    }
}

async fn comprehensive(
    state: &Pool,
    app: &App,
    include_thresholds: bool,
) -> Result<Value, ApiError> {
    let (usage, _) = sample(state, app).await;
    let settings = lock(&state.settings);
    if include_thresholds {
        settings.check_threshold_keys()?;
    }
    Ok(json!({
        "process_pool": {
            "active_workers":settings.workers, "min_workers":MIN, "max_workers":MAX,
            "queue_size":0, "active_tasks":0,
            "performance_metrics":{"tasks_completed":0,"tasks_failed":0,"avg_task_time":0.0,
                "cpu_usage":usage["cpu_percent"], "memory_usage":usage["memory_percent"]},
        },
        "cache":cache_snapshot(state, app), "resource_usage":usage, "active_processes":app.processes.list().1,
        "performance_dashboard":{"executions":0}, "auto_scaling_enabled":settings.enabled,
        "resource_thresholds":settings.thresholds,
    }))
}

async fn pool_stats(state: &Pool, app: &App) -> Answer {
    success(json!({"stats":comprehensive(state, app, true).await?}))
}

fn level(value: &Value, warn: f64, critical: f64) -> &'static str {
    let value = value.as_f64().unwrap_or_default();
    if value < warn {
        "healthy"
    } else if value < critical {
        "warning"
    } else {
        "critical"
    }
}

async fn performance_dashboard(state: &Pool, app: &App) -> Answer {
    let stats = comprehensive(state, app, false).await?;
    let usage = &stats["resource_usage"];
    success(json!({"dashboard":{
        "performance_summary":stats["performance_dashboard"], "process_pool":stats["process_pool"],
        "resource_usage":usage, "cache_stats":stats["cache"], "auto_scaling_status":stats["auto_scaling_enabled"],
        "system_health":{
            "cpu_status":level(&usage["cpu_percent"],80.0,95.0),
            "memory_status":level(&usage["memory_percent"],85.0,95.0),
            "disk_status":level(&usage["disk_percent"],90.0,98.0),
        }
    }}))
}

fn health_report(stats: Value) -> Value {
    let mut score: i32 = 100;
    let mut issues = Vec::new();
    let mut advice = Vec::new();
    for (key, label, high, critical, high_cost, critical_cost, suggestion) in [
        (
            "cpu_percent",
            "CPU",
            80.0,
            95.0,
            15,
            30,
            "Consider reducing concurrent processes or upgrading CPU",
        ),
        (
            "memory_percent",
            "memory",
            85.0,
            95.0,
            10,
            25,
            "Clear caches or increase available memory",
        ),
        ("disk_percent", "disk", 90.0, 98.0, 5, 20, ""),
    ] {
        let percent = stats["resource_usage"][key].as_f64().unwrap_or_default();
        if percent > critical {
            score -= critical_cost;
            issues.push(format!("Critical {label} usage"));
        } else if percent > high {
            score -= high_cost;
            issues.push(format!("High {label} usage"));
            if !suggestion.is_empty() {
                advice.push(suggestion);
            }
        }
    }
    if stats["process_pool"]["queue_size"]
        .as_u64()
        .unwrap_or_default()
        > 50
    {
        score -= 15;
        issues.push("High task queue backlog".into());
        advice.push("Scale up process pool or optimize task processing");
    }
    if stats["cache"]["hit_rate"].as_f64().unwrap_or_default() < 30.0 {
        score -= 10;
        issues.push("Low cache hit rate".into());
        advice.push("Review cache TTL settings or increase cache size");
    }
    let status = match score {
        90.. => "excellent",
        75.. => "good",
        50.. => "fair",
        25.. => "poor",
        _ => "critical",
    };
    json!({"overall_status":status,"health_score":score.max(0),"issues":issues,"recommendations":advice,"system_stats":stats})
}

async fn health_check(state: &Pool, app: &App) -> Answer {
    success(json!({"health_report":health_report(comprehensive(state, app, true).await?)}))
}

async fn terminate(app: &App, pid: u64, body: &Value) -> Answer {
    if body.is_null() || py_truthy(body) {
        params(body)?;
    }
    if let Ok(pid) = u32::try_from(pid)
        && app.processes.terminate(pid).await
        && matches!(
            body.get("timeout"),
            None | Some(Value::Null | Value::Number(_) | Value::Bool(_))
        )
    {
        return success(
            json!({"message":format!("Process {pid} terminated successfully"), "pid":pid}),
        );
    }
    Ok((
        400,
        json!({"success":false,"error":format!("Failed to terminate process {pid}"),"pid":pid,"timestamp":timestamp_now()}),
    ))
}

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

async fn auto_scaling(state: &Pool, body: &Value) -> Answer {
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

async fn scale_pool(state: &Pool, body: &Value) -> Answer {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn health_thresholds_follow_python_comparisons() {
        for (cpu, memory, disk, queue, hit_rate, score, status, issues, recommendations) in [
            (80, 85, 90, 50, 30, 100, "excellent", 0, 0),
            (95, 85, 90, 50, 0, 75, "good", 2, 2),
            (95, 95, 98, 51, 30, 55, "fair", 4, 3),
            (96, 96, 99, 50, 30, 25, "poor", 3, 0),
            (96, 96, 99, 51, 0, 0, "critical", 5, 2),
        ] {
            let report = health_report(json!({
                "resource_usage": {"cpu_percent": cpu, "memory_percent": memory, "disk_percent": disk},
                "process_pool": {"queue_size": queue}, "cache": {"hit_rate": hit_rate}
            }));
            assert_eq!(report["health_score"], score);
            assert_eq!(report["overall_status"], status);
            assert_eq!(report["issues"].as_array().unwrap().len(), issues);
            assert_eq!(
                report["recommendations"].as_array().unwrap().len(),
                recommendations
            );
        }
        assert_eq!(level(&json!(80), 80.0, 95.0), "warning");
        assert_eq!(level(&json!(95), 80.0, 95.0), "critical");
    }
}
