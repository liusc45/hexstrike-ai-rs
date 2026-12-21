mod metrics;
mod scaling;

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use axum::http::{Method, StatusCode};
use serde_json::{Map, Value, json};

use crate::{App, envelope::timestamp_now, error::ApiError, pyfmt::py_truthy, util::lock};

pub(super) type Answer = Result<(u16, Value), ApiError>;
pub(super) const MIN: i64 = 4;
pub(super) const MAX: i64 = 32;
const CACHE_SIZE: u64 = 2000;

pub(super) struct Settings {
    pub(super) workers: i64,
    pub(super) enabled: Value,
    pub(super) thresholds: Map<String, Value>,
    pub(super) mixed_key: Option<&'static str>,
}

impl Settings {
    pub(super) fn check_threshold_keys(&self) -> Result<(), ApiError> {
        if let Some(kind) = self.mixed_key {
            return Err(internal(&format!(
                "'<' not supported between instances of '{kind}' and 'str'"
            )));
        }
        Ok(())
    }
}

pub struct Pool {
    pub(super) settings: Mutex<Settings>,
    pub(super) history: Mutex<VecDeque<(f64, f64)>>,
    cleared_counts: Mutex<(u64, u64)>,
    active_tasks: AtomicU64,
    tasks_completed: AtomicU64,
    tasks_failed: AtomicU64,
    total_task_time_ms: AtomicU64,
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
            active_tasks: AtomicU64::new(0),
            tasks_completed: AtomicU64::new(0),
            tasks_failed: AtomicU64::new(0),
            total_task_time_ms: AtomicU64::new(0),
        }
    }
}

impl Pool {
    pub fn record_start(&self) {
        self.active_tasks.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_finish(&self, success: bool, seconds: f64) {
        let _ = self
            .active_tasks
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |v| {
                Some(v.saturating_sub(1))
            });
        if success {
            self.tasks_completed.fetch_add(1, Ordering::Relaxed);
        } else {
            self.tasks_failed.fetch_add(1, Ordering::Relaxed);
        }
        let ms = (seconds.max(0.0) * 1000.0).round() as u64;
        self.total_task_time_ms.fetch_add(ms, Ordering::Relaxed);
    }

    pub(super) fn task_metrics(&self) -> (u64, u64, u64, f64) {
        let active = self.active_tasks.load(Ordering::Relaxed);
        let completed = self.tasks_completed.load(Ordering::Relaxed);
        let failed = self.tasks_failed.load(Ordering::Relaxed);
        let total = completed + failed;
        let avg = if total > 0 {
            self.total_task_time_ms.load(Ordering::Relaxed) as f64 / 1000.0 / total as f64
        } else {
            0.0
        };
        (active, completed, failed, avg)
    }
}

/// Returns the HTTP method expected by the original Python route for `/api/process/{rest}`.
pub fn expected_method(rest: &str) -> Option<Method> {
    match rest {
        "pool-stats"
        | "cache-stats"
        | "resource-usage"
        | "performance-dashboard"
        | "health-check" => Some(Method::GET),
        "clear-cache" | "auto-scaling" | "scale-pool" | "execute-async" => Some(Method::POST),
        _ if rest.starts_with("get-task-result/") => Some(Method::GET),
        _ if is_terminate_route(rest) => Some(Method::POST),
        _ => None,
    }
}

fn is_terminate_route(rest: &str) -> bool {
    rest.strip_prefix("terminate-gracefully/")
        .is_some_and(|digits| {
            !digits.is_empty()
                && digits.bytes().all(|b| b.is_ascii_digit())
                && digits.parse::<u64>().is_ok()
        })
}

pub async fn handle(state: &Pool, app: &App, rest: &str, _query: &str, body: &Value) -> Answer {
    match rest {
        "pool-stats" => metrics::pool_stats(state, app).await,
        "cache-stats" => cache_stats(state, app).await,
        "clear-cache" => clear_cache(state, app).await,
        "resource-usage" => metrics::resource_usage(state, app).await,
        "performance-dashboard" => metrics::performance_dashboard(state, app).await,
        "auto-scaling" => scaling::auto_scaling(state, body).await,
        "scale-pool" => scaling::scale_pool(state, body).await,
        "health-check" => metrics::health_check(state, app).await,
        _ => {
            if let Some(digits) = rest.strip_prefix("terminate-gracefully/")
                && !digits.is_empty()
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

pub(super) fn success(mut response: Value) -> Answer {
    response["timestamp"] = json!(timestamp_now());
    response["success"] = json!(true);
    Ok((200, response))
}

pub(super) fn internal(text: &str) -> ApiError {
    let mut error = ApiError::internal(text);
    if let Some(body) = error.body.as_object_mut() {
        body.remove("success");
    }
    error
}

pub(super) fn type_name(value: &Value) -> &'static str {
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

pub(super) fn params(body: &Value) -> Result<&Map<String, Value>, ApiError> {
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

pub(super) fn cache_snapshot(state: &Pool, app: &App) -> Value {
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
