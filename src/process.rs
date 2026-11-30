use std::{
    collections::BTreeMap,
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde_json::{Map, Value, json};
use tokio::sync::watch;

use crate::{executor::signal_group, util::lock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Run,
    Terminate,
}

#[derive(Clone)]
struct Proc {
    command: String,
    start_epoch: f64,
    start: Instant,
    limit: Duration,
    status: &'static str,
    control: watch::Sender<Control>,
}

#[derive(Default)]
pub struct Registry {
    inner: Mutex<BTreeMap<u32, Proc>>,
}

impl Registry {
    pub fn register(
        &self,
        pid: u32,
        command: &str,
        limit: Duration,
        control: watch::Sender<Control>,
    ) {
        lock(&self.inner).insert(
            pid,
            Proc {
                command: command.to_string(),
                start_epoch: epoch_now(),
                start: Instant::now(),
                limit,
                status: "running",
                control,
            },
        );
    }

    pub fn finish(&self, pid: u32) {
        lock(&self.inner).remove(&pid);
    }

    pub fn list(&self) -> (Value, usize) {
        let inner = lock(&self.inner);
        let processes: Map<String, Value> = inner
            .iter()
            .map(|(pid, proc)| (pid.to_string(), info(proc, *pid)))
            .collect();
        let total = processes.len();
        (Value::Object(processes), total)
    }

    pub fn status(&self, pid: u32) -> Option<Value> {
        lock(&self.inner).get(&pid).map(|proc| info(proc, pid))
    }

    pub async fn terminate(&self, pid: u32) -> bool {
        let Some(control) = lock(&self.inner).get(&pid).map(|proc| proc.control.clone()) else {
            return false;
        };
        control.send_replace(Control::Terminate);
        self.set_status(pid, "terminated");
        tokio::time::sleep(Duration::from_secs(1)).await;
        true
    }

    pub fn pause(&self, pid: u32) -> bool {
        self.signal(pid, libc::SIGSTOP, "paused")
    }

    pub fn resume(&self, pid: u32) -> bool {
        self.signal(pid, libc::SIGCONT, "running")
    }

    fn set_status(&self, pid: u32, status: &'static str) {
        if let Some(proc) = lock(&self.inner).get_mut(&pid) {
            proc.status = status;
        }
    }

    fn signal(&self, pid: u32, signal: libc::c_int, status: &'static str) -> bool {
        if !lock(&self.inner).contains_key(&pid) || signal_group(pid, signal).is_err() {
            return false;
        }
        self.set_status(pid, status);
        true
    }
}

fn info(proc: &Proc, pid: u32) -> Value {
    let runtime = proc.start.elapsed().as_secs_f64();
    let progress = (runtime / proc.limit.as_secs_f64().max(1.0)).min(0.999);
    let eta = if progress > 0.0 {
        runtime / progress * (1.0 - progress)
    } else {
        0.0
    };
    json!({
        "pid": pid,
        "command": proc.command,
        "start_time": proc.start_epoch,
        "status": proc.status,
        "progress": progress,
        "last_output": "",
        "bytes_processed": 0,
        "runtime": runtime,
        "eta": eta,
        "runtime_formatted": format!("{runtime:.1}s"),
        "eta_formatted": format!("{eta:.1}s"),
    })
}

fn epoch_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_secs_f64())
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_tracks_processes() {
        let registry = Registry::default();
        assert!(!registry.pause(999_999));
        let (control, _) = watch::channel(Control::Run);
        registry.register(999_999, "sleep 1", Duration::from_secs(5), control);
        let listed = registry.status(999_999).unwrap();
        assert_eq!(listed["command"], "sleep 1");
        assert_eq!(listed["status"], "running");
        assert_eq!(registry.list().1, 1);
        assert!(
            !registry.pause(999_999),
            "no process group 999999 exists, so the signal must fail"
        );
        assert_eq!(registry.status(999_999).unwrap()["status"], "running");
        registry.finish(999_999);
        assert!(registry.status(999_999).is_none());
    }

    #[tokio::test]
    async fn terminate_reaches_the_owner_of_the_process() {
        let registry = Registry::default();
        assert!(!registry.terminate(999_998).await);
        let (control, mut changes) = watch::channel(Control::Run);
        registry.register(999_998, "sleep 1", Duration::from_secs(5), control);
        assert!(registry.terminate(999_998).await);
        assert_eq!(*changes.borrow_and_update(), Control::Terminate);
        assert_eq!(registry.status(999_998).unwrap()["status"], "terminated");
    }
}
