mod common;

use std::os::unix::fs::symlink;

use axum::http::StatusCode;
use common::{call, test_app};
use serde_json::json;

fn denied() -> serde_json::Value {
    json!({"success": false, "error": "Path escapes the files directory"})
}

#[tokio::test]
async fn dangling_symlink_cannot_create_a_file_outside() {
    let app = test_app();
    let outside = std::env::temp_dir().join(format!(
        "hexstrike-dangling-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_file(&outside);
    assert!(!outside.exists());
    symlink(&outside, app.config.files_dir.join("evil")).unwrap();
    let (status, value) = call(
        app,
        "POST",
        "/api/files/create",
        Some(json!({"filename": "evil", "content": "x"})),
    )
    .await;
    assert_eq!((status, value), (StatusCode::OK, denied()));
    assert!(!outside.exists(), "write followed the dangling symlink");
}

#[tokio::test]
async fn symlink_to_an_outside_directory_cannot_be_used_as_a_parent() {
    let app = test_app();
    let outside = std::env::temp_dir().join(format!(
        "hexstrike-outside-dir-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&outside);
    std::fs::create_dir(&outside).unwrap();
    symlink(&outside, app.config.files_dir.join("out")).unwrap();
    let (status, value) = call(
        app,
        "POST",
        "/api/files/create",
        Some(json!({"filename": "out/pwn.txt", "content": "x"})),
    )
    .await;
    assert_eq!((status, value), (StatusCode::OK, denied()));
    assert!(std::fs::read_dir(&outside).unwrap().next().is_none());
    std::fs::remove_dir_all(&outside).unwrap();
}

#[tokio::test]
async fn parent_segments_cannot_escape_the_files_directory() {
    let app = test_app();
    let (status, value) = call(
        app,
        "POST",
        "/api/files/create",
        Some(json!({"filename": "a/../../escape.txt", "content": "x"})),
    )
    .await;
    assert_eq!((status, value), (StatusCode::OK, denied()));
}

#[tokio::test]
async fn nested_create_stays_inside_the_files_directory() {
    let app = test_app();
    let (status, value) = call(
        app.clone(),
        "POST",
        "/api/files/create",
        Some(json!({"filename": "notes/a.txt", "content": "hello"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(value["success"], true);
    assert_eq!(
        std::fs::read_to_string(app.config.files_dir.join("notes/a.txt")).unwrap(),
        "hello"
    );
}
