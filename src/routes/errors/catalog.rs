use serde::Serialize;
use serde_json::{Value, json};

use super::ErrorType;

pub fn classify(message: &str) -> ErrorType {
    let message = message.to_lowercase().replace('ſ', "s").replace('ı', "i");
    const PATTERNS: &[(ErrorType, &[&str])] = &[
        (
            ErrorType::Timeout,
            &[
                "timeout",
                "timed out",
                "connection timeout",
                "read timeout",
                "operation timed out",
                "command timeout",
            ],
        ),
        (
            ErrorType::PermissionDenied,
            &[
                "permission denied",
                "access denied",
                "forbidden",
                "not authorized",
                "sudo required",
                "root required",
                "insufficient privileges",
            ],
        ),
        (
            ErrorType::NetworkUnreachable,
            &[
                "network unreachable",
                "host unreachable",
                "no route to host",
                "connection refused",
                "connection reset",
                "network error",
            ],
        ),
        (
            ErrorType::RateLimited,
            &[
                "rate limit",
                "too many requests",
                "throttled",
                "429",
                "request limit exceeded",
                "quota exceeded",
            ],
        ),
        (
            ErrorType::ToolNotFound,
            &[
                "command not found",
                "no such file or directory",
                "not found",
                "executable not found",
                "binary not found",
            ],
        ),
        (
            ErrorType::InvalidParameters,
            &[
                "invalid argument",
                "invalid option",
                "unknown option",
                "bad parameter",
                "invalid parameter",
                "syntax error",
            ],
        ),
        (
            ErrorType::ResourceExhausted,
            &[
                "out of memory",
                "memory error",
                "disk full",
                "no space left",
                "resource temporarily unavailable",
                "too many open files",
            ],
        ),
        (
            ErrorType::AuthenticationFailed,
            &[
                "authentication failed",
                "login failed",
                "invalid credentials",
                "unauthorized",
                "invalid token",
                "expired token",
            ],
        ),
        (
            ErrorType::TargetUnreachable,
            &[
                "target unreachable",
                "target not responding",
                "target down",
                "host not found",
                "dns resolution failed",
            ],
        ),
        (
            ErrorType::ParsingError,
            &[
                "parse error",
                "parsing failed",
                "invalid format",
                "malformed",
                "json decode error",
                "xml parse error",
                "invalid json",
            ],
        ),
    ];
    PATTERNS
        .iter()
        .find(|(_, patterns)| patterns.iter().any(|pattern| message.contains(pattern)))
        .map_or(ErrorType::Unknown, |(kind, _)| *kind)
}

pub fn is_retryable(kind: ErrorType) -> bool {
    matches!(
        kind,
        ErrorType::Timeout
            | ErrorType::NetworkUnreachable
            | ErrorType::RateLimited
            | ErrorType::ResourceExhausted
    )
}

#[derive(Serialize)]
pub(super) struct Strategy {
    action: &'static str,
    parameters: Value,
    success_probability: f64,
    estimated_time: u32,
}

fn strategy(
    action: &'static str,
    parameters: Value,
    success_probability: f64,
    estimated_time: u32,
) -> Strategy {
    Strategy {
        action,
        parameters,
        success_probability,
        estimated_time,
    }
}

pub(super) fn strategies(kind: ErrorType) -> Vec<Strategy> {
    match kind {
        ErrorType::Timeout => vec![
            strategy(
                "retry_with_backoff",
                json!({"initial_delay": 5, "max_delay": 60}),
                0.7,
                30,
            ),
            strategy(
                "retry_with_reduced_scope",
                json!({"reduce_threads": true, "reduce_timeout": true}),
                0.8,
                45,
            ),
            strategy(
                "switch_to_alternative_tool",
                json!({"prefer_faster_tools": true}),
                0.6,
                60,
            ),
        ],
        ErrorType::PermissionDenied => vec![
            strategy(
                "escalate_to_human",
                json!({"message": "Privilege escalation required", "urgency": "medium"}),
                0.9,
                300,
            ),
            strategy(
                "switch_to_alternative_tool",
                json!({"require_no_privileges": true}),
                0.5,
                30,
            ),
        ],
        ErrorType::NetworkUnreachable => vec![
            strategy(
                "retry_with_backoff",
                json!({"initial_delay": 10, "max_delay": 120}),
                0.6,
                60,
            ),
            strategy(
                "switch_to_alternative_tool",
                json!({"prefer_offline_tools": true}),
                0.4,
                30,
            ),
        ],
        ErrorType::RateLimited => vec![
            strategy(
                "retry_with_backoff",
                json!({"initial_delay": 30, "max_delay": 300}),
                0.9,
                180,
            ),
            strategy(
                "adjust_parameters",
                json!({"reduce_rate": true, "increase_delays": true}),
                0.8,
                120,
            ),
        ],
        ErrorType::ToolNotFound => vec![
            strategy(
                "switch_to_alternative_tool",
                json!({"find_equivalent": true}),
                0.7,
                15,
            ),
            strategy(
                "escalate_to_human",
                json!({"message": "Tool installation required", "urgency": "low"}),
                0.9,
                600,
            ),
        ],
        ErrorType::InvalidParameters => vec![
            strategy(
                "adjust_parameters",
                json!({"use_defaults": true, "remove_invalid": true}),
                0.8,
                10,
            ),
            strategy(
                "switch_to_alternative_tool",
                json!({"simpler_interface": true}),
                0.6,
                30,
            ),
        ],
        ErrorType::ResourceExhausted => vec![
            strategy(
                "retry_with_reduced_scope",
                json!({"reduce_memory": true, "reduce_threads": true}),
                0.7,
                60,
            ),
            strategy(
                "retry_with_backoff",
                json!({"initial_delay": 60, "max_delay": 300}),
                0.5,
                180,
            ),
        ],
        ErrorType::AuthenticationFailed => vec![
            strategy(
                "escalate_to_human",
                json!({"message": "Authentication credentials required", "urgency": "high"}),
                0.9,
                300,
            ),
            strategy(
                "switch_to_alternative_tool",
                json!({"no_auth_required": true}),
                0.4,
                30,
            ),
        ],
        ErrorType::TargetUnreachable => vec![
            strategy(
                "retry_with_backoff",
                json!({"initial_delay": 15, "max_delay": 180}),
                0.6,
                90,
            ),
            strategy(
                "graceful_degradation",
                json!({"skip_target": true, "continue_with_others": true}),
                1.0,
                5,
            ),
        ],
        ErrorType::ParsingError => vec![
            strategy(
                "adjust_parameters",
                json!({"change_output_format": true, "add_parsing_flags": true}),
                0.7,
                20,
            ),
            strategy(
                "switch_to_alternative_tool",
                json!({"better_output_format": true}),
                0.6,
                30,
            ),
        ],
        ErrorType::Unknown => vec![
            strategy(
                "retry_with_backoff",
                json!({"initial_delay": 5, "max_delay": 30}),
                0.3,
                45,
            ),
            strategy(
                "escalate_to_human",
                json!({"message": "Unknown error encountered", "urgency": "medium"}),
                0.9,
                300,
            ),
        ],
    }
}
