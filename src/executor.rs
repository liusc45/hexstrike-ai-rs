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
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    sync::watch,
    task::JoinHandle,
    time::timeout,
};

pub use crate::pgid::signal_group;
use crate::{capped::Capped, process::Control, util::lock};

const TERM_GRACE: Duration = Duration::from_secs(5);
const KILL_GRACE: Duration = Duration::from_secs(1);
const REAP_GRACE: Duration = Duration::from_secs(5);
const DRAIN_GRACE: Duration = Duration::from_secs(1);

#[derive(Clone, Debug)]
pub struct Spawn {
    pub program: String,
    pub argv: Vec<String>,
    pub stdin: Option<Vec<u8>>,
    pub current_dir: Option<PathBuf>,
    path: Option<OsString>,
}

impl Spawn {
    pub fn shell(command: &str) -> Self {
        Self {
            program: "/bin/sh".into(),
            argv: vec!["-c".into(), command.into()],
            stdin: None,
            current_dir: None,
            path: None,
        }
    }

    pub fn exec(argv: &[String]) -> Self {
        Self {
            program: argv.first().expect("non-empty argv").clone(),
            argv: argv.get(1..).unwrap_or_default().to_vec(),
            stdin: None,
            current_dir: None,
            path: None,
        }
    }

    pub fn with_stdin(mut self, data: Vec<u8>) -> Self {
        self.stdin = Some(data);
        self
    }

    pub fn with_current_dir(mut self, dir: PathBuf) -> Self {
        self.current_dir = Some(dir);
        self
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
        .stdin(if spawn.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .process_group(0);
    if let Some(dir) = &spawn.current_dir {
        command.current_dir(dir);
    }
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

    let _stdin_task = match (spawn.stdin, child.stdin.take()) {
        (Some(data), Some(mut pipe)) => Some(AbortOnDrop(tokio::spawn(async move {
            let result = match pipe.write_all(&data).await {
                Ok(()) => pipe.flush().await,
                Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
                Err(error) => Err(error),
            };
            drop(pipe);
            result
        }))),
        _ => None,
    };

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
            let _ = signal_group(pid, libc::SIGTERM);
            let early = timeout(grace, child.wait()).await.ok().and_then(Result::ok);
            let _ = signal_group(pid, libc::SIGKILL);
            let status = match early {
                Some(status) => Some(status),
                None => timeout(REAP_GRACE, child.wait())
                    .await
                    .ok()
                    .and_then(Result::ok),
            };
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
