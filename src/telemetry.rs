use std::{
    path::Path,
    sync::Mutex,
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use sysinfo::{Disks, Networks, System};

use crate::util::lock;

#[derive(Default)]
struct Counters {
    executed: u64,
    ok: u64,
    failed: u64,
    total_time: f64,
}

pub struct Telemetry {
    counters: Mutex<Counters>,
    start: Instant,
}

impl Default for Telemetry {
    fn default() -> Self {
        Self {
            counters: Mutex::default(),
            start: Instant::now(),
        }
    }
}

impl Telemetry {
    pub fn record(&self, success: bool, seconds: f64) {
        let mut counters = lock(&self.counters);
        counters.executed += 1;
        if success {
            counters.ok += 1;
        } else {
            counters.failed += 1;
        }
        counters.total_time += seconds;
    }

    pub async fn metrics(&self) -> Value {
        tokio::task::spawn_blocking(system_metrics)
            .await
            .unwrap_or_else(|_| json!({}))
    }

    pub async fn stats(&self) -> Value {
        let (executed, ok, total_time) = {
            let counters = lock(&self.counters);
            (counters.executed, counters.ok, counters.total_time)
        };
        let rate = if executed > 0 {
            ok as f64 / executed as f64 * 100.0
        } else {
            0.0
        };
        let average = if executed > 0 {
            total_time / executed as f64
        } else {
            0.0
        };
        json!({
            "uptime_seconds": self.start.elapsed().as_secs_f64(),
            "commands_executed": executed,
            "success_rate": format!("{rate:.1}%"),
            "average_execution_time": format!("{average:.2}s"),
            "system_metrics": self.metrics().await,
        })
    }
}

fn system_metrics() -> Value {
    let (Ok(mut system), Ok(disks), Ok(networks)) = (
        System::new(),
        Disks::new_with_refreshed_list(),
        Networks::new_with_refreshed_list(),
    ) else {
        return json!({});
    };
    system.refresh_cpu_usage();
    std::thread::sleep(Duration::from_millis(250));
    system.refresh_cpu_usage();
    system.refresh_memory();
    let root = disks
        .iter()
        .find(|disk| disk.mount_point() == Path::new("/"));
    let total_memory = system.total_memory();
    json!({
        "cpu_percent": round1(f64::from(system.global_cpu_usage())),
        "memory_percent": if total_memory > 0 {
            round1(system.used_memory() as f64 / total_memory as f64 * 100.0)
        } else {
            0.0
        },
        "disk_usage": root.map_or(0.0, |disk| {
            if disk.total_space() > 0 {
                round1((disk.total_space() - disk.available_space()) as f64 / disk.total_space() as f64 * 100.0)
            } else {
                0.0
            }
        }),
        "network_io": network_io(&networks),
    })
}

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

fn network_io(networks: &Networks) -> Value {
    let [
        mut bytes_in,
        mut bytes_out,
        mut packets_in,
        mut packets_out,
        mut errin,
        mut errout,
    ] = [0u64; 6];
    for data in networks.values() {
        bytes_in += data.total_received();
        bytes_out += data.total_transmitted();
        packets_in += data.total_packets_received();
        packets_out += data.total_packets_transmitted();
        errin += data.total_errors_on_received();
        errout += data.total_errors_on_transmitted();
    }
    json!({
        "bytes_recv": bytes_in,
        "bytes_sent": bytes_out,
        "packets_recv": packets_in,
        "packets_sent": packets_out,
        "errin": errin,
        "errout": errout,
        "dropin": 0,
        "dropout": 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counters_shape_matches_the_python_collector() {
        let telemetry = Telemetry::default();
        telemetry.record(true, 1.0);
        telemetry.record(false, 3.0);
        let counters = lock(&telemetry.counters);
        assert_eq!((counters.executed, counters.ok, counters.failed), (2, 1, 1));
        assert_eq!(counters.total_time, 4.0);
    }

    #[test]
    fn network_counters_come_from_the_interfaces() {
        let value = network_io(&Networks::new_with_refreshed_list().unwrap());
        for key in [
            "bytes_recv",
            "bytes_sent",
            "packets_recv",
            "packets_sent",
            "errin",
            "errout",
            "dropin",
            "dropout",
        ] {
            assert!(value[key].is_u64(), "{key} should be a counter");
        }
    }

    #[test]
    fn network_totals_match_a_fresh_snapshot() {
        let networks = Networks::new_with_refreshed_list().unwrap();
        let (mut bytes_in, mut bytes_out, mut packets_in, mut packets_out, mut errin, mut errout) =
            (0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
        for data in networks.values() {
            bytes_in += data.total_received();
            bytes_out += data.total_transmitted();
            packets_in += data.total_packets_received();
            packets_out += data.total_packets_transmitted();
            errin += data.total_errors_on_received();
            errout += data.total_errors_on_transmitted();
        }
        assert!(bytes_in + bytes_out > 0);
        let value = network_io(&networks);
        assert_eq!(value["bytes_recv"], bytes_in);
        assert_eq!(value["bytes_sent"], bytes_out);
        assert_eq!(value["packets_recv"], packets_in);
        assert_eq!(value["packets_sent"], packets_out);
        assert_eq!(value["errin"], errin);
        assert_eq!(value["errout"], errout);
    }

    #[test]
    fn system_metrics_are_collected() {
        let value = system_metrics();
        assert!(value["cpu_percent"].is_number());
        assert!(value["memory_percent"].is_number());
    }
}
