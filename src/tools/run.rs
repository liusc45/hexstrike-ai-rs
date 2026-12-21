use std::time::{Duration, SystemTime};

use serde_json::{Value, json};

use super::{
    direct::{self, DirectPlan},
    render::{Outcome, evaluate},
    spec::Spec,
};
use crate::{
    App, MAX_TIMEOUT, envelope,
    error::ApiError,
    executor::{self, Spawn},
    health::which,
    routes::errors::{ErrorType, classify, is_retryable},
    tokenize,
};

const MAX_RECOVERY_ATTEMPTS: usize = 3;

pub fn cache_key(command: &str, body: &Value) -> String {
    format!(
        "{command}:{{}}:{}",
        serde_json::to_string(body).unwrap_or_default()
    )
}

pub enum Launch {
    Run(Spawn),
    Missing(String),
}

pub async fn call(app: &App, spec: &Spec, body: &Value) -> Result<(u16, Value), ApiError> {
    if direct::is_direct(&spec.route) {
        let value = match direct::build(app, &spec.route, body)? {
            DirectPlan::Respond(status, response) => return Ok((status, response)),
            DirectPlan::Missing(program) => unavailable(app, &program),
            DirectPlan::Run {
                spawn,
                display,
                tool,
            } => {
                execute_for(
                    app,
                    &cache_key(&format!("{}:{display}", spec.route), body),
                    &display,
                    &tool,
                    spawn,
                    app.config.command_timeout,
                    true,
                )
                .await
            }
        };
        return Ok((200, value));
    }
    let (rendered, mut interp) =
        match evaluate(spec, body).map_err(|error| ApiError::internal(&error.0))? {
            Outcome::Respond((status, body)) => return Ok((status, body)),
            Outcome::Run(rendered, interp) => (rendered, interp),
        };
    shell_args(spec, body)?;
    let command = httpx_flag(&rendered.command);
    let launched = launch(app, &command)?;
    for dir in &rendered.mkdirs {
        std::fs::create_dir_all(dir).map_err(|error| ApiError::internal(&error.to_string()))?;
    }
    let tool_name = spec.tool.as_deref().unwrap_or(spec.route.as_str());
    let key = cache_key(&rendered.command, body);
    let timeout = timeout_for(app, rendered.timeout);
    let value = match launched {
        Launch::Run(spawn) if rendered.recovery => {
            execute_with_recovery(
                app,
                &key,
                &rendered.command,
                tool_name,
                spawn,
                timeout,
                rendered.cache,
            )
            .await
        }
        Launch::Run(spawn) => {
            execute_for(
                app,
                &key,
                &rendered.command,
                tool_name,
                spawn,
                timeout,
                rendered.cache,
            )
            .await
        }
        Launch::Missing(program) => {
            let value = unavailable(app, &program);
            envelope::with_recovery(value, rendered.recovery)
        }
    };
    match interp
        .post(&spec.post, value)
        .map_err(|error| ApiError::internal(&error.0))?
    {
        Ok(value) => Ok((200, value)),
        Err((status, body)) => Ok((status, body)),
    }
}

pub async fn command(app: &App, command: &str, use_cache: bool) -> Result<Value, ApiError> {
    match launch(app, command)? {
        Launch::Run(spawn) => Ok(execute(
            app,
            &cache_key(command, &Value::Null),
            command,
            spawn,
            timeout_for(app, None),
            use_cache,
        )
        .await),
        Launch::Missing(program) => Ok(unavailable(app, &program)),
    }
}

pub async fn shell(app: &App, command: &str, use_cache: bool) -> Value {
    let spawn = Spawn::shell(command).with_path(app.config.search_path.as_deref());
    execute(
        app,
        &cache_key(command, &Value::Null),
        command,
        spawn,
        timeout_for(app, None),
        use_cache,
    )
    .await
}

pub fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

pub fn unavailable(app: &App, program: &str) -> Value {
    app.telemetry.record(false, 0.0);
    app.pool.record_finish(false, 0.0);
    app.recovery
        .record_failure(program, ErrorType::ToolNotFound, SystemTime::now());
    envelope::unavailable(program)
}

pub async fn execute(
    app: &App,
    key: &str,
    command: &str,
    spawn: Spawn,
    timeout: Duration,
    use_cache: bool,
) -> Value {
    let tool = command.split_whitespace().next().unwrap_or("command");
    execute_for(app, key, command, tool, spawn, timeout, use_cache).await
}

async fn execute_for(
    app: &App,
    key: &str,
    command: &str,
    tool: &str,
    spawn: Spawn,
    timeout: Duration,
    use_cache: bool,
) -> Value {
    if use_cache && let Some(cached) = app.cache.get(key) {
        return cached;
    }
    app.pool.record_start();
    let registry = &app.processes;
    let out = executor::run(
        spawn,
        timeout,
        |pid, control| registry.register(pid, command, timeout, control),
        |pid| registry.finish(pid),
    )
    .await;
    let value = envelope::from_output(&out);
    let success = !out.timed_out && out.return_code == 0 && out.spawn_error.is_none();
    app.telemetry.record(success, out.execution_time);
    app.pool.record_finish(success, out.execution_time);
    if !success {
        let diag = if out.timed_out {
            "command timed out".to_string()
        } else if let Some(err) = &out.spawn_error {
            format!("{err} {}", out.stderr)
        } else {
            out.stderr.clone()
        };
        app.recovery
            .record_failure(tool, classify(&diag), out.timestamp);
    }
    if use_cache && value.get("success") == Some(&Value::Bool(true)) {
        app.cache.set(key.to_string(), value.clone());
    }
    value
}

async fn execute_with_recovery(
    app: &App,
    key: &str,
    command: &str,
    tool: &str,
    spawn: Spawn,
    timeout: Duration,
    use_cache: bool,
) -> Value {
    if use_cache && let Some(cached) = app.cache.get(key) {
        return envelope::with_recovery(cached, true);
    }
    let mut history = Vec::new();
    let mut attempt = 1usize;
    let mut last_value;
    loop {
        last_value = execute_for(app, key, command, tool, spawn.clone(), timeout, false).await;
        let succeeded = last_value
            .get("success")
            .is_some_and(|v| v == &Value::Bool(true));
        if succeeded {
            if use_cache {
                app.cache.set(key.to_string(), last_value.clone());
            }
            let applied = attempt > 1;
            last_value["recovery_info"] = json!({
                "attempts_made": attempt,
                "recovery_applied": applied,
                "recovery_history": history,
            });
            return last_value;
        }
        let stderr = last_value["stderr"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let error_snippet: String = stderr.chars().take(300).collect();
        let diag = if last_value["timed_out"] == Value::Bool(true) {
            "command timed out"
        } else {
            &stderr
        };
        let kind = classify(diag);
        if attempt < MAX_RECOVERY_ATTEMPTS && is_retryable(kind) {
            history.push(json!({
                "attempt": attempt,
                "error": error_snippet,
                "recovery_action": "retry_with_backoff",
                "timestamp": envelope::timestamp_now(),
            }));
            tokio::time::sleep(Duration::from_millis(50 * attempt as u64)).await;
            attempt += 1;
            continue;
        }
        history.push(json!({
            "attempt": attempt,
            "error": error_snippet,
            "recovery_action": "abort_operation",
            "timestamp": envelope::timestamp_now(),
        }));
        last_value["recovery_info"] = json!({
            "attempts_made": attempt,
            "recovery_applied": attempt > 1,
            "recovery_history": history,
            "final_action": "operation_aborted",
        });
        return last_value;
    }
}

fn timeout_for(app: &App, requested: Option<f64>) -> Duration {
    requested.map_or(app.config.command_timeout, |seconds| {
        Duration::from_secs_f64(seconds.clamp(1.0, MAX_TIMEOUT.as_secs_f64()))
    })
}

fn shell_args(spec: &Spec, body: &Value) -> Result<(), ApiError> {
    if !spec.shell {
        return Ok(());
    }
    for key in spec.params.keys() {
        let Some(value) = body.get(key).and_then(Value::as_str) else {
            continue;
        };
        match tokenize::tokenize(value) {
            Ok(tokenize::Tokenized::Args(_)) => {}
            Ok(tokenize::Tokenized::NeedsShell(found)) => {
                return Err(ApiError::bad_request(&format!(
                    "Shell syntax '{found}' is not allowed in {key}"
                )));
            }
            Err(_) => {
                return Err(ApiError::bad_request(&format!(
                    "Unbalanced quoting in {key}"
                )));
            }
        }
    }
    Ok(())
}

fn httpx_flag(command: &str) -> String {
    let Some(rest) = command.strip_prefix("httpx -l ") else {
        return command.to_string();
    };
    let target = rest.split(" -").next().unwrap_or(rest).trim();
    if target.is_empty() || std::path::Path::new(target).is_file() {
        command.to_string()
    } else {
        command.replacen("httpx -l ", "httpx -u ", 1)
    }
}

fn launch(app: &App, command: &str) -> Result<Launch, ApiError> {
    match tokenize::tokenize(command) {
        Ok(tokenize::Tokenized::Args(args)) if args.is_empty() => {
            Err(ApiError::bad_request("Rendered command is empty"))
        }
        Ok(tokenize::Tokenized::Args(mut args)) => match which(app, &args[0]) {
            Some(path) => {
                args[0] = path.to_string_lossy().into_owned();
                Ok(Launch::Run(
                    Spawn::exec(&args).with_path(app.config.search_path.as_deref()),
                ))
            }
            None => Ok(Launch::Missing(args[0].clone())),
        },
        Ok(tokenize::Tokenized::NeedsShell(found)) => Err(ApiError::bad_request(&format!(
            "Shell syntax '{found}' is not allowed in tool parameters; quote the value"
        ))),
        Err(error) => Err(ApiError::bad_request(&format!(
            "Unbalanced quoting in command: {error:?}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DEFAULT_TIMEOUT;
    use axum::http::StatusCode;

    #[test]
    fn per_route_timeouts_are_clamped_to_one_second_and_one_hour() {
        assert_eq!(
            timeout_for(
                &App::with_tools(crate::config::Config::default(), "[]"),
                None
            ),
            DEFAULT_TIMEOUT
        );
        let app = App::with_tools(crate::config::Config::default(), "[]");
        for requested in [0.0, -5.0, 0.5] {
            assert_eq!(timeout_for(&app, Some(requested)), Duration::from_secs(1));
        }
        assert_eq!(timeout_for(&app, Some(1800.0)), Duration::from_secs(1800));
        assert_eq!(timeout_for(&app, Some(7200.0)), MAX_TIMEOUT);
        assert_eq!(
            httpx_flag("httpx -l https://example.com -t 50"),
            "httpx -u https://example.com -t 50"
        );
        let file =
            std::env::temp_dir().join(format!("hexstrike-httpx-list-{}", std::process::id()));
        std::fs::write(&file, "a\n").unwrap();
        let listed = format!("httpx -l {} -t 50", file.display());
        assert_eq!(httpx_flag(&listed), listed);
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn shell_routes_refuse_shell_syntax_in_every_parameter() {
        let spec: Spec = serde_json::from_str(
            r#"{"route":"uro","method":"POST","tool":null,"manual":false,"manual_reason":"","shell":true,
                "params":{"input":{"default":"","has_default":true},"additional_args":{"default":"","has_default":true}},
                "pre":[],"post":[]}"#,
        )
        .unwrap();
        let plain = serde_json::json!({"input": "a b", "additional_args": "--whitelist x"});
        assert!(shell_args(&spec, &plain).is_ok());
        for key in ["input", "additional_args"] {
            for value in ["a; id", "a | id", "a $(id)", "a `id`", "~/x", "a & id"] {
                let error = shell_args(&spec, &serde_json::json!({ key: value })).unwrap_err();
                assert_eq!(error.status, StatusCode::BAD_REQUEST, "{key}={value}");
            }
            let error = shell_args(&spec, &serde_json::json!({ key: "it's" })).unwrap_err();
            assert_eq!(
                error.status,
                StatusCode::BAD_REQUEST,
                "{key} with a broken quote"
            );
        }
        let argv_only: Spec = serde_json::from_str(
            r#"{"route":"x","method":"POST","tool":null,"manual":false,"manual_reason":"","shell":false,
                "params":{"input":{"default":"","has_default":true}},"pre":[],"post":[]}"#,
        )
        .unwrap();
        assert!(shell_args(&argv_only, &serde_json::json!({"input": "a; id"})).is_ok());
    }

    #[tokio::test]
    async fn the_cache_key_includes_the_request_body() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("hexstrike-cache-key-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let stub = dir.join("hexstrike-key-stub");
        std::fs::write(&stub, "#!/bin/sh\nprintf 'ran\\n'\n").unwrap();
        let mut permissions = std::fs::metadata(&stub).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&stub, permissions).unwrap();
        let specs = r#"[{"route":"x","method":"POST","tool":null,"manual":false,"manual_reason":"","shell":false,
            "params":{"target":{"default":"","has_default":true},"script":{"default":"","has_default":true}},
            "pre":[{"op":"bset","target":"command","text":["hexstrike-key-stub ",{"var":"target"}]}],
            "exec":{"op":"exec","kind":"plain","tool":null,"cache":[{"lit":true}],"cmd":"command"},
            "post":[{"op":"result_set","key":"script","value":[{"var":"script"}]}]}]"#;
        let config = crate::config::Config {
            search_path: Some(vec![dir.clone()]),
            ..Default::default()
        };
        let app = App::with_tools(config, specs);
        let spec = app.tools.get("x").unwrap();
        let first = serde_json::json!({"target": "a", "script": "one"});
        let second = serde_json::json!({"target": "a", "script": "two"});
        assert!(call(&app, spec, &first).await.is_ok());
        assert!(
            app.cache
                .get(&cache_key("hexstrike-key-stub a", &first))
                .is_some()
        );
        assert!(
            app.cache
                .get(&cache_key("hexstrike-key-stub a", &second))
                .is_none(),
            "a different body must not share the cache entry of the first"
        );
        assert!(call(&app, spec, &second).await.is_ok());
        assert!(
            app.cache
                .get(&cache_key("hexstrike-key-stub a", &second))
                .is_some()
        );
        assert_eq!(
            cache_key("cmd", &serde_json::json!({"a": 1, "b": 2})),
            cache_key("cmd", &serde_json::json!({"b": 2, "a": 1})),
            "the key does not depend on the order of the JSON keys"
        );
        assert_ne!(cache_key("cmd", &Value::Null), cache_key("cmd", &first));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn quote_makes_any_value_one_shell_word() {
        assert_eq!(quote("a b"), "'a b'");
        assert_eq!(quote("it's"), "'it'\\''s'");
        assert_eq!(quote(""), "''");
    }
}
