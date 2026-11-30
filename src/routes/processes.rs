use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use serde_json::{Value, json};

use crate::{Shared, envelope::timestamp_now};

pub async fn list(State(app): State<Shared>) -> Json<Value> {
    let (active, total) = app.processes.list();
    Json(json!({"success": true, "active_processes": active, "total_count": total}))
}

pub async fn dashboard(State(app): State<Shared>) -> Json<Value> {
    let (active, total) = app.processes.list();
    let processes: Vec<Value> = active
        .as_object()
        .map(|active| {
            active
                .values()
                .map(|proc| {
                    json!({
                        "pid": proc["pid"],
                        "command": truncate(proc["command"].as_str().unwrap_or_default(), 60),
                        "status": proc["status"],
                        "runtime": proc["runtime_formatted"],
                        "progress_bar": "",
                        "progress_percent": proc["progress"].as_f64().map_or_else(
                            || "0.0%".to_string(),
                            |progress| format!("{:.1}%", progress * 100.0),
                        ),
                        "eta": proc["eta_formatted"],
                        "bytes_processed": proc["bytes_processed"],
                        "last_output": "",
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let load = app.telemetry.metrics().await;
    Json(json!({
        "timestamp": timestamp_now(),
        "total_processes": total,
        "processes": processes,
        "system_load": {
            "cpu_percent": load["cpu_percent"],
            "memory_percent": load["memory_percent"],
        },
    }))
}

pub async fn status(State(app): State<Shared>, Path(pid): Path<u32>) -> (StatusCode, Json<Value>) {
    match app.processes.status(pid) {
        Some(proc) => (
            StatusCode::OK,
            Json(json!({"success": true, "process": proc})),
        ),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({"success": false, "error": format!("Process {pid} not found")})),
        ),
    }
}

pub async fn terminate(app: State<Shared>, Path(pid): Path<u32>) -> (StatusCode, Json<Value>) {
    act(app, pid, "terminate").await
}

pub async fn pause(app: State<Shared>, Path(pid): Path<u32>) -> (StatusCode, Json<Value>) {
    act(app, pid, "pause").await
}

pub async fn resume(app: State<Shared>, Path(pid): Path<u32>) -> (StatusCode, Json<Value>) {
    act(app, pid, "resume").await
}

async fn act(app: State<Shared>, pid: u32, verb: &'static str) -> (StatusCode, Json<Value>) {
    let done = match verb {
        "pause" => app.processes.pause(pid),
        "resume" => app.processes.resume(pid),
        _ => app.processes.terminate(pid).await,
    };
    if done {
        (
            StatusCode::OK,
            Json(
                json!({"success": true, "message": format!("Process {pid} {verb}d successfully")}),
            ),
        )
    } else {
        (
            StatusCode::NOT_FOUND,
            Json(
                json!({"success": false, "error": format!("Failed to {verb} process {pid} or process not found")}),
            ),
        )
    }
}

fn truncate(command: &str, max: usize) -> String {
    if command.chars().count() > max {
        let mut cut: String = command.chars().take(max).collect();
        cut.push_str("...");
        cut
    } else {
        command.to_string()
    }
}
