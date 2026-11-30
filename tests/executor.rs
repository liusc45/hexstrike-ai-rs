use std::{
    io,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use hexstrike::{
    executor::{self, Spawn, signal_group},
    process::Control,
};
fn exec(args: &[&str]) -> Spawn {
    Spawn::exec(&args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>())
}

fn run_plain(
    spawn: Spawn,
    limit: Duration,
) -> impl std::future::Future<Output = hexstrike::executor::ExecOutput> {
    executor::run(spawn, limit, |_, _| {}, |_| {})
}

fn marker(name: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("hexstrike-{name}-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}

#[tokio::test]
async fn captures_stdout_stderr_and_exit_code() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let tracker = seen.clone();
    let reaped = Arc::new(Mutex::new(Vec::new()));
    let tracker2 = reaped.clone();
    let out = executor::run(
        exec(&["/bin/sh", "-c", "echo out; echo err >&2; exit 3"]),
        Duration::from_secs(5),
        move |pid, _| tracker.lock().unwrap().push(pid),
        move |pid| tracker2.lock().unwrap().push(pid),
    )
    .await;
    assert_eq!(out.stdout, "out\n");
    assert_eq!(out.stderr, "err\n");
    assert_eq!(out.return_code, 3);
    assert!(!out.timed_out);
    assert!(out.spawn_error.is_none());
    assert_eq!(seen.lock().unwrap().as_slice(), out.pid.as_slice());
    assert_eq!(reaped.lock().unwrap().as_slice(), out.pid.as_slice());
}

#[tokio::test]
async fn signal_deaths_become_negative_exit_codes() {
    let out = run_plain(
        exec(&["/bin/sh", "-c", "kill -TERM $$"]),
        Duration::from_secs(5),
    )
    .await;
    assert_eq!(out.return_code, -15);
}

#[tokio::test]
async fn timeout_kills_the_whole_group_and_stops_the_clock() {
    let out = run_plain(
        exec(&["/bin/sh", "-c", "trap '' TERM; sleep 30 & sleep 30"]),
        Duration::from_millis(300),
    )
    .await;
    assert!(out.timed_out);
    assert_eq!(out.return_code, -1);
    assert!(
        out.execution_time < 7.0,
        "execution_time was {}s",
        out.execution_time
    );
}

#[tokio::test]
async fn a_leader_that_exits_on_term_is_not_held_for_the_whole_grace() {
    let started = Instant::now();
    let out = run_plain(
        exec(&["/bin/sh", "-c", "sleep 30"]),
        Duration::from_millis(200),
    )
    .await;
    assert!(out.timed_out);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "the grace sleep ran to the end: {:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn a_leader_that_exits_on_term_does_not_shield_its_descendants() {
    let path = marker("descendant");
    let started = Instant::now();
    let out = run_plain(
        Spawn::shell(&format!(
            "(trap '' TERM; sleep 8; touch {}) & sleep 30",
            path.display()
        )),
        Duration::from_millis(300),
    )
    .await;
    assert!(out.timed_out);
    std::thread::sleep(Duration::from_secs(9).saturating_sub(started.elapsed()));
    assert!(
        !path.exists(),
        "a descendant outlived the timed-out command"
    );
}

#[tokio::test]
async fn manual_termination_kills_term_resistant_descendants() {
    let path = marker("manual");
    let target = path.clone();
    let control = Arc::new(Mutex::new(None));
    let slot = control.clone();
    let job = tokio::spawn(async move {
        executor::run(
            Spawn::shell(&format!(
                "(trap '' TERM; sleep 3; touch {}) & sleep 30",
                target.display()
            )),
            Duration::from_secs(60),
            move |_, control| *slot.lock().unwrap() = Some(control),
            |_| {},
        )
        .await
    });
    tokio::time::sleep(Duration::from_millis(500)).await;
    let sender = control
        .lock()
        .unwrap()
        .clone()
        .expect("the job has started");
    sender.send_replace(Control::Terminate);
    let out = job.await.unwrap();
    assert!(!out.timed_out);
    assert_ne!(out.return_code, 0);
    std::thread::sleep(Duration::from_secs(4));
    assert!(
        !path.exists(),
        "manual termination left a descendant behind"
    );
}

#[tokio::test]
async fn cancelling_the_caller_kills_the_group() {
    let path = marker("cancel");
    let target = path.clone();
    let task = tokio::spawn(async move {
        run_plain(
            Spawn::shell(&format!("(sleep 3; touch {}) & wait", target.display())),
            Duration::from_secs(60),
        )
        .await
    });
    tokio::time::sleep(Duration::from_millis(500)).await;
    task.abort();
    let _ = task.await;
    std::thread::sleep(Duration::from_secs(4));
    assert!(
        !path.exists(),
        "the command kept running after its caller was cancelled"
    );
}

#[tokio::test]
async fn a_reaped_child_is_reported_before_the_output_is_drained() {
    let reaped = Arc::new(Mutex::new(Vec::new()));
    let tracker = reaped.clone();
    let out = executor::run(
        exec(&["/bin/sh", "-c", "echo done; sleep 30 & exit 0"]),
        Duration::from_secs(30),
        |_, _| {},
        move |pid| tracker.lock().unwrap().push((pid, Instant::now())),
    )
    .await;
    assert_eq!(out.return_code, 0);
    assert!(out.incomplete);
    let (pid, at) = reaped.lock().unwrap()[0];
    assert_eq!(Some(pid), out.pid);
    assert!(
        at.elapsed() >= Duration::from_secs(1),
        "the registry entry outlived the child"
    );
}

#[tokio::test]
async fn missing_binary_is_a_spawn_error() {
    let out = run_plain(
        exec(&["/nonexistent/hexstrike-test-binary"]),
        Duration::from_secs(1),
    )
    .await;
    assert_eq!(out.return_code, -1);
    assert!(out.spawn_error.is_some());
    assert_eq!(out.pid, None);
}

#[tokio::test]
async fn huge_output_is_capped() {
    let out = run_plain(
        exec(&["/usr/bin/head", "-c", "3000000", "/dev/zero"]),
        Duration::from_secs(10),
    )
    .await;
    assert_eq!(out.return_code, 0);
    assert!(out.truncated);
    assert_eq!(out.total_bytes, 3_000_000);
    assert!(out.stdout.contains("bytes elided"));
}

#[tokio::test]
async fn a_configured_search_path_reaches_shell_children() {
    use std::os::unix::fs::PermissionsExt;

    let dir = std::env::temp_dir().join(format!("hexstrike-path-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let bin = dir.join("hexstrike-only-on-search-path");
    std::fs::write(&bin, b"#!/bin/sh\necho found\n").unwrap();
    let mut permissions = std::fs::metadata(&bin).unwrap().permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&bin, permissions).unwrap();

    let script = "hexstrike-only-on-search-path";
    let inherited = run_plain(Spawn::shell(script), Duration::from_secs(5)).await;
    assert_eq!(inherited.return_code, 127);
    let dirs = [dir.clone()];
    let configured = run_plain(
        Spawn::shell(script).with_path(Some(&dirs)),
        Duration::from_secs(5),
    )
    .await;
    assert_eq!(configured.stdout, "found\n");
    assert_eq!(configured.return_code, 0);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn stdin_is_closed() {
    let out = run_plain(
        exec(&["/bin/sh", "-c", "read line; echo rc=$?"]),
        Duration::from_secs(5),
    )
    .await;
    assert_eq!(out.stdout, "rc=1\n");
}

#[test]
fn the_servers_own_group_is_never_signalled() {
    for pid in [0, u32::MAX, u32::MAX - 1] {
        assert_eq!(
            signal_group(pid, libc::SIGTERM).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
}
