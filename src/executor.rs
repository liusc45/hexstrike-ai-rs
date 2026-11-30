use std::{
    ffi::OsString,
    io,
    ops::{Deref, DerefMut},
    path::PathBuf,
    process::{ExitStatus, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};

use tokio::{
    io::{AsyncRead, AsyncReadExt},
    sync::watch,
    task::JoinHandle,
    time::timeout,
};

use crate::{capped::Capped, process::Control, util::lock};

const TERM_GRACE: Duration = Duration::from_secs(5);
const KILL_GRACE: Duration = Duration::from_secs(1);
const REAP_GRACE: Duration = Duration::from_secs(5);
const DRAIN_GRACE: Duration = Duration::from_secs(1);

#[derive(Clone, Debug)]
pub struct Spawn {
    pub program: String,
    pub argv: Vec<String>,
    path: Option<OsString>,
}

impl Spawn {
    pub fn shell(command: &str) -> Self {
        Self {
            program: "/bin/sh".into(),
            argv: vec!["-c".into(), command.into()],
            path: None,
        }
    }

    pub fn exec(argv: &[String]) -> Self {
        Self {
            program: argv.first().expect("non-empty argv").clone(),
            argv: argv.get(1..).unwrap_or_default().to_vec(),
            path: None,
        }
    }

    pub fn with_path(mut self, dirs: Option<&[PathBuf]>) -> Self {
        self.path = dirs.and_then(|dirs| std::env::join_paths(dirs).ok());
        self
    }
}

#[derive(Debug)]
pub struct ExecOutput {
    pub pid: Option<u32>,
    pub stdout: String,
    pub stderr: String,
    pub return_code: i32,
    pub timed_out: bool,
    pub truncated: bool,
    pub incomplete: bool,
    pub total_bytes: usize,
    pub spawn_error: Option<String>,
    pub execution_time: f64,
    pub timestamp: SystemTime,
}

enum Outcome {
    Exited(Option<ExitStatus>),
    Interrupted { grace: Duration, timed_out: bool },
}

struct Job<R: FnOnce(u32)> {
    pid: u32,
    on_reaped: Option<R>,
    armed: bool,
}

impl<R: FnOnce(u32)> Drop for Job<R> {
    fn drop(&mut self) {
        if self.armed {
            let _ = signal_group(self.pid, libc::SIGKILL);
        }
        if let Some(on_reaped) = self.on_reaped.take() {
            on_reaped(self.pid);
        }
    }
}

struct AbortOnDrop(JoinHandle<io::Result<()>>);

impl Deref for AbortOnDrop {
    type Target = JoinHandle<io::Result<()>>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for AbortOnDrop {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub fn signal_group(pid: u32, signal: libc::c_int) -> io::Result<()> {
    let Ok(pgid) = i32::try_from(pid) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "process group id out of range",
        ));
    };
    if pgid <= 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a signalable process group",
        ));
    }
    if unsafe { libc::killpg(pgid, signal) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub async fn run<S, R>(spawn: Spawn, limit: Duration, on_start: S, on_reaped: R) -> ExecOutput
where
    S: FnOnce(u32, watch::Sender<Control>) + Send,
    R: FnOnce(u32) + Send,
{
    let started = Instant::now();
    let timestamp = SystemTime::now();

    let mut command = tokio::process::Command::new(&spawn.program);
    command
        .args(&spawn.argv)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .process_group(0);
    if let Some(path) = &spawn.path {
        command.env("PATH", path);
    }

    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return ExecOutput {
                pid: None,
                stdout: String::new(),
                stderr: String::new(),
                return_code: -1,
                timed_out: false,
                truncated: false,
                incomplete: false,
                total_bytes: 0,
                spawn_error: Some(error.to_string()),
                execution_time: started.elapsed().as_secs_f64(),
                timestamp,
            };
        }
    };

    let pid = child.id().expect("a spawned child has a pid");
    let (control, mut receiver) = watch::channel(Control::Run);
    let mut job = Job {
        pid,
        on_reaped: Some(on_reaped),
        armed: true,
    };
    on_start(pid, control);

    let stdout = Arc::new(Mutex::new(Capped::default()));
    let stderr = Arc::new(Mutex::new(Capped::default()));
    let mut stdout_task = AbortOnDrop(tokio::spawn(drain(
        child.stdout.take().expect("stdout is piped"),
        stdout.clone(),
    )));
    let mut stderr_task = AbortOnDrop(tokio::spawn(drain(
        child.stderr.take().expect("stderr is piped"),
        stderr.clone(),
    )));

    let timer = tokio::time::sleep(limit);
    tokio::pin!(timer);
    let mut control_open = true;
    let outcome = loop {
        tokio::select! {
            status = child.wait() => break Outcome::Exited(status.ok()),
            _ = &mut timer => break Outcome::Interrupted { grace: TERM_GRACE, timed_out: true },
            changed = receiver.changed(), if control_open => match changed {
                Ok(()) if *receiver.borrow_and_update() == Control::Terminate => {
                    break Outcome::Interrupted { grace: KILL_GRACE, timed_out: false };
                }
                Ok(()) => {}
                Err(_) => control_open = false,
            },
        }
    };
    let ended = Instant::now();

    let (return_code, timed_out) = match outcome {
        Outcome::Exited(status) => (status.map_or(-1, |status| exit_code(&status)), false),
        Outcome::Interrupted { grace, timed_out } => {
            // The leader stays unreaped until the group is dead, so its pgid cannot be reused.
            let _ = signal_group(pid, libc::SIGTERM);
            tokio::time::sleep(grace).await;
            let _ = signal_group(pid, libc::SIGKILL);
            let status = timeout(REAP_GRACE, child.wait())
                .await
                .ok()
                .and_then(Result::ok);
            (
                if timed_out {
                    -1
                } else {
                    status.map_or(-1, |status| exit_code(&status))
                },
                timed_out,
            )
        }
    };
    job.armed = false;
    drop(job);

    let drains = async {
        let _ = tokio::join!(&mut *stdout_task, &mut *stderr_task);
    };
    let incomplete = timeout(DRAIN_GRACE, drains).await.is_err();

    let (stdout, stderr) = (lock(&stdout), lock(&stderr));
    let (out_bytes, err_bytes) = (stdout.total(), stderr.total());
    ExecOutput {
        pid: Some(pid),
        stdout: stdout.to_string_lossy(),
        stderr: stderr.to_string_lossy(),
        return_code,
        timed_out,
        truncated: stdout.truncated() || stderr.truncated(),
        incomplete,
        total_bytes: out_bytes + err_bytes,
        spawn_error: None,
        execution_time: ended.duration_since(started).as_secs_f64(),
        timestamp,
    }
}

async fn drain<R: AsyncRead + Unpin>(mut reader: R, sink: Arc<Mutex<Capped>>) -> io::Result<()> {
    let mut buffer = [0u8; 65536];
    loop {
        let read = reader.read(&mut buffer).await?;
        if read == 0 {
            return Ok(());
        }
        lock(&sink).push(&buffer[..read]);
    }
}

fn exit_code(status: &ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    status
        .code()
        .unwrap_or_else(|| status.signal().map_or(-1, |signal| -signal))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exec(args: &[&str]) -> Spawn {
        Spawn::exec(&args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>())
    }

    fn run_plain(spawn: Spawn, limit: Duration) -> impl std::future::Future<Output = ExecOutput> {
        run(spawn, limit, |_, _| {}, |_| {})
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
        let out = run(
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
            run(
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
        let out = run(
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
            at.elapsed() >= DRAIN_GRACE,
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
}
