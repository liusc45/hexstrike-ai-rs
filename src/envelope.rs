use std::borrow::Cow;
use std::time::SystemTime;

use serde_json::{Value, json};

use crate::executor::ExecOutput;

pub fn timestamp_now() -> String {
    iso(SystemTime::now())
}

pub fn iso(time: SystemTime) -> String {
    jiff::ZonedDateTime::try_from(time)
        .map(|zoned| zoned.strftime("%Y-%m-%dT%H:%M:%S%.6f").to_string())
        .unwrap_or_else(|_| {
            jiff::Timestamp::try_from(time)
                .map(|stamp| stamp.strftime("%Y-%m-%dT%H:%M:%S%.6f").to_string())
                .unwrap_or_default()
        })
}

pub fn from_output(out: &ExecOutput) -> Value {
    let has_output = !out.stdout.is_empty() || !out.stderr.is_empty();
    let stderr = match out.spawn_error.as_deref() {
        Some(error) => Cow::Owned(format!("Error executing command: {error}\n{}", out.stderr)),
        None => Cow::Borrowed(&out.stderr),
    };
    let mut value = json!({
        "stdout": out.stdout,
        "stderr": stderr,
        "return_code": out.return_code,
        "success": (out.timed_out && has_output) || (out.return_code == 0 && out.spawn_error.is_none()),
        "timed_out": out.timed_out,
        "partial_results": out.timed_out && has_output,
        "execution_time": out.execution_time,
        "timestamp": iso(out.timestamp),
    });
    if out.truncated {
        value["output_truncated"] = json!(true);
    }
    if out.incomplete {
        value["output_incomplete"] = json!(true);
    }
    value
}

pub fn recovery(success: bool, stderr: &str) -> Value {
    if success {
        return json!({"attempts_made": 1, "recovery_applied": false, "recovery_history": []});
    }
    let error: String = stderr.chars().take(300).collect();
    json!({
        "attempts_made": 1,
        "recovery_applied": false,
        "recovery_history": [{
            "attempt": 1,
            "error": error,
            "recovery_action": "abort_operation",
            "timestamp": timestamp_now(),
        }],
        "final_action": "operation_aborted",
    })
}

pub fn with_recovery(mut value: Value, wanted: bool) -> Value {
    if wanted {
        let success = value
            .get("success")
            .is_some_and(|v| v == &Value::Bool(true));
        let stderr = value["stderr"].as_str().unwrap_or_default().to_string();
        value["recovery_info"] = recovery(success, &stderr);
    }
    value
}

pub fn unavailable(program: &str) -> Value {
    json!({
        "stdout": "",
        "stderr": format!("sh: {program}: command not found\n"),
        "return_code": 127,
        "success": false,
        "timed_out": false,
        "partial_results": false,
        "execution_time": 0.0,
        "timestamp": timestamp_now(),
        "error_code": "tool_unavailable",
        "tool": program,
    })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn timestamps_look_like_python_isoformat_in_local_time() {
        let time = SystemTime::UNIX_EPOCH + Duration::from_micros(1_700_000_000_123_456);
        let rendered = iso(time);
        let zoned = jiff::ZonedDateTime::try_from(time).unwrap();
        assert_eq!(
            rendered,
            zoned.strftime("%Y-%m-%dT%H:%M:%S%.6f").to_string()
        );
        assert_eq!(rendered.len(), 26);
        assert_eq!(rendered.as_bytes()[10], b'T');
        assert!(rendered.ends_with(".123456"), "{rendered}");
        let utc = jiff::Timestamp::try_from(time)
            .unwrap()
            .strftime("%Y-%m-%dT%H:%M:%S%.6f")
            .to_string();
        if zoned.offset() == jiff::tz::Offset::UTC {
            assert_eq!(rendered, utc);
        } else {
            assert_ne!(rendered, utc);
        }
    }

    #[test]
    fn zoned_format_applies_offset_independently_of_host_tz() {
        let time = SystemTime::UNIX_EPOCH + Duration::from_micros(1_700_000_000_123_456);
        let stamp = jiff::Timestamp::try_from(time).unwrap();
        let tz = jiff::tz::TimeZone::fixed(jiff::tz::offset(2));
        let shifted = stamp
            .to_zoned_datetime(tz)
            .strftime("%Y-%m-%dT%H:%M:%S%.6f")
            .to_string();
        let utc = stamp.strftime("%Y-%m-%dT%H:%M:%S%.6f").to_string();
        assert_ne!(shifted, utc);
        assert_eq!(shifted.len(), 26);
        assert!(shifted.ends_with(".123456"), "{shifted}");
    }
}
