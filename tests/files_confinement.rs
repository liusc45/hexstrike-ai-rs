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

#[tokio::test]
async fn file_operations_refuse_outside_symlinks() {
    let app = test_app();
    let base = &app.config.files_dir;
    let outside = base.with_extension("outside");
    std::fs::create_dir(&outside).unwrap();
    let sentinel = outside.join("sentinel");
    std::fs::write(&sentinel, "untouched").unwrap();
    symlink(&sentinel, base.join("file")).unwrap();
    symlink(&outside, base.join("dir")).unwrap();

    for name in ["file", "dir/sentinel"] {
        for (route, append) in [
            ("/api/files/create", false),
            ("/api/files/modify", false),
            ("/api/files/modify", true),
            ("/api/files/delete", false),
        ] {
            let response = call(
                app.clone(),
                "POST",
                route,
                Some(json!({"filename": name, "content": "changed", "append": append})),
            )
            .await;
            assert_eq!(response, (StatusCode::OK, denied()), "{route} {name}");
            assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "untouched");
        }
    }
    for path in [
        "/api/files/list?directory=dir",
        "/api/files/list?directory=dir/nested",
    ] {
        assert_eq!(
            call(app.clone(), "GET", path, None).await,
            (StatusCode::OK, denied())
        );
    }
    assert_eq!(
        call(
            app.clone(),
            "POST",
            "/api/files/delete",
            Some(json!({"filename": "dir"}))
        )
        .await,
        (StatusCode::OK, denied())
    );
    let (_, listing) = call(app.clone(), "GET", "/api/files/list", None).await;
    let entries = listing["files"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    for entry in entries {
        let name = entry["name"].as_str().unwrap();
        assert_eq!(entry["type"], "file");
        assert_eq!(
            entry["size"],
            std::fs::symlink_metadata(base.join(name)).unwrap().len()
        );
    }
    assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "untouched");
    std::fs::remove_dir_all(outside).unwrap();
}

#[tokio::test]
async fn recursive_delete_unlinks_nested_symlinks() {
    let app = test_app();
    let base = &app.config.files_dir;
    let outside = base.with_extension("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("sentinel"), "untouched").unwrap();
    std::fs::create_dir_all(base.join("tree/branch")).unwrap();
    symlink(&outside, base.join("tree/branch/link")).unwrap();
    let response = call(
        app.clone(),
        "DELETE",
        "/api/files/delete",
        Some(json!({"filename": "tree"})),
    )
    .await;
    assert_eq!(response, (StatusCode::OK, json!({"success": true})));
    assert!(!base.join("tree").exists());
    assert_eq!(
        std::fs::read_to_string(outside.join("sentinel")).unwrap(),
        "untouched"
    );
    std::fs::remove_dir_all(outside).unwrap();
}

#[tokio::test]
async fn replacing_the_open_root_cannot_redirect_a_write() {
    let app = test_app();
    let base = &app.config.files_dir;
    let original = base.with_extension("original");
    let outside = base.with_extension("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::rename(base, &original).unwrap();
    symlink(&outside, base).unwrap();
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
        std::fs::read_to_string(original.join("notes/a.txt")).unwrap(),
        "hello"
    );
    assert!(std::fs::read_dir(&outside).unwrap().next().is_none());
    std::fs::remove_file(base).unwrap();
    std::fs::rename(original, base).unwrap();
    std::fs::remove_dir(outside).unwrap();
}
