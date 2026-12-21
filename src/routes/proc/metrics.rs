use std::{
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use serde_json::{Value, json};
use sysinfo::{Disks, System};

use super::{Answer, MAX, MIN, Pool, cache_snapshot, success};
use crate::{App, error::ApiError, util::lock};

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

pub(super) async fn resource_usage(state: &Pool, app: &App) -> Answer {
    let (usage, trends) = sample(state, app).await;
    success(json!({"current_usage":usage,"usage_trends":trends}))
}

async fn comprehensive(
    state: &Pool,
    app: &App,
    include_thresholds: bool,
) -> Result<Value, ApiError> {
    let (usage, _) = sample(state, app).await;
    let (active_tasks, tasks_completed, tasks_failed, avg_task_time) = state.task_metrics();
    let executions = tasks_completed + tasks_failed;
    let settings = lock(&state.settings);
    if include_thresholds {
        settings.check_threshold_keys()?;
    }
    Ok(json!({
        "process_pool": {
            "active_workers":settings.workers, "min_workers":MIN, "max_workers":MAX,
            "queue_size":0, "active_tasks":active_tasks,
            "performance_metrics":{"tasks_completed":tasks_completed,"tasks_failed":tasks_failed,"avg_task_time":avg_task_time,
                "cpu_usage":usage["cpu_percent"], "memory_usage":usage["memory_percent"]},
        },
        "cache":cache_snapshot(state, app), "resource_usage":usage, "active_processes":app.processes.list().1,
        "performance_dashboard":{"executions":executions}, "auto_scaling_enabled":settings.enabled,
        "resource_thresholds":settings.thresholds,
    }))
}

pub(super) async fn pool_stats(state: &Pool, app: &App) -> Answer {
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

pub(super) async fn performance_dashboard(state: &Pool, app: &App) -> Answer {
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

pub(super) async fn health_check(state: &Pool, app: &App) -> Answer {
    success(json!({"health_report":health_report(comprehensive(state, app, true).await?)}))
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
