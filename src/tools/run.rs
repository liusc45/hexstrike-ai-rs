use std::time::Duration;

use serde_json::Value;

use super::{
    render::{Outcome, evaluate},
    spec::Spec,
};
use crate::{
    App, MAX_TIMEOUT, envelope,
    error::ApiError,
    executor::{self, Spawn},
    health::which,
    tokenize,
};

pub fn cache_key(command: &str) -> String {
    format!("{command}:{{}}")
}

pub enum Launch {
    Run(Spawn),
    Missing(String),
}

pub async fn call(app: &App, spec: &Spec, body: &Value) -> Result<(u16, Value), ApiError> {
    let (rendered, mut interp) =
        match evaluate(spec, body).map_err(|error| ApiError::internal(&error.0))? {
            Outcome::Respond((status, body)) => return Ok((status, body)),
            Outcome::Run(rendered, interp) => (rendered, interp),
        };
    shell_args(spec, body)?;
    let command = httpx_flag(&rendered.command);
    let launched = launch(app, spec, &command)?;
    for dir in &rendered.mkdirs {
        std::fs::create_dir_all(dir).map_err(|error| ApiError::internal(&error.to_string()))?;
    }
    let value = match launched {
        Launch::Run(spawn) => {
            execute(
                app,
                &rendered.command,
                spawn,
                timeout_for(app, rendered.timeout),
                rendered.cache,
            )
            .await
        }
        Launch::Missing(program) => {
            app.telemetry.record(false, 0.0);
            envelope::unavailable(&program)
        }
    };
    let value = envelope::with_recovery(value, rendered.recovery);
    match interp
        .post(&spec.post, value)
        .map_err(|error| ApiError::internal(&error.0))?
    {
        Ok(value) => Ok((200, value)),
        Err((status, body)) => Ok((status, body)),
    }
}

pub async fn execute(
    app: &App,
    command: &str,
    spawn: Spawn,
    timeout: Duration,
    use_cache: bool,
) -> Value {
    let key = cache_key(command);
    if use_cache && let Some(cached) = app.cache.get(&key) {
        return cached;
    }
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
    if use_cache && value.get("success") == Some(&Value::Bool(true)) {
        app.cache.set(key, value.clone());
    }
    value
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
    let Some(extra) = body.get("additional_args").and_then(Value::as_str) else {
        return Ok(());
    };
    if extra.is_empty() {
        return Ok(());
    }
    match tokenize::tokenize(extra) {
        Ok(tokenize::Tokenized::Args(_)) => Ok(()),
        Ok(tokenize::Tokenized::NeedsShell(found)) => Err(ApiError::bad_request(&format!(
            "Shell syntax '{found}' is not allowed in additional_args"
        ))),
        Err(_) => Err(ApiError::bad_request(
            "Unbalanced quoting in additional_args",
        )),
    }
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

fn launch(app: &App, spec: &Spec, command: &str) -> Result<Launch, ApiError> {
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
        Ok(tokenize::Tokenized::NeedsShell(_)) if spec.shell => Ok(Launch::Run(
            Spawn::shell(command).with_path(app.config.search_path.as_deref()),
        )),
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
}
