use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

use serde_json::{Value, json};

use crate::{
    App,
    error::ApiError,
    executor::Spawn,
    health::which,
    pyfmt::{py_str, py_truthy},
    tokenize,
};

pub enum DirectPlan {
    Respond(u16, Value),
    Run {
        spawn: Spawn,
        display: String,
        tool: String,
    },
    Missing(String),
}

pub fn is_direct(route: &str) -> bool {
    matches!(
        route,
        "anew" | "hakrawler" | "libc-database" | "qsreplace" | "rpcclient" | "uro"
    )
}

pub fn build(app: &App, route: &str, body: &Value) -> Result<DirectPlan, ApiError> {
    match route {
        "anew" => anew(app, body),
        "hakrawler" => hakrawler(app, body),
        "libc-database" => libc_database(app, body),
        "qsreplace" => qsreplace(app, body),
        "rpcclient" => rpcclient(app, body),
        "uro" => uro(app, body),
        _ => Err(ApiError::unknown_tool(route)),
    }
}

fn param<'a>(body: &'a Value, key: &str) -> Option<&'a Value> {
    body.get(key)
}

fn param_str(body: &Value, key: &str, default: &str) -> String {
    match param(body, key) {
        Some(value) => py_str(value),
        None => default.to_string(),
    }
}

fn param_truthy(body: &Value, key: &str, default: bool) -> bool {
    match param(body, key) {
        Some(value) => py_truthy(value),
        None => default,
    }
}

fn reject_nul(key: &str, value: &str) -> Result<(), ApiError> {
    if value.contains('\0') {
        return Err(ApiError::bad_request(&format!(
            "Null byte is not allowed in {key}"
        )));
    }
    Ok(())
}

fn tokenize_param(key: &str, value: &str) -> Result<Vec<String>, ApiError> {
    reject_nul(key, value)?;
    if value.is_empty() {
        return Ok(Vec::new());
    }
    match tokenize::tokenize(value) {
        Ok(tokenize::Tokenized::Args(args)) => Ok(args),
        Ok(tokenize::Tokenized::NeedsShell(found)) => Err(ApiError::bad_request(&format!(
            "Shell syntax '{found}' is not allowed in {key}"
        ))),
        Err(_) => Err(ApiError::bad_request(&format!(
            "Unbalanced quoting in {key}"
        ))),
    }
}

fn bad(message: &str) -> DirectPlan {
    DirectPlan::Respond(400, json!({"error": message}))
}

fn launch_exec(
    app: &App,
    program: &str,
    mut argv: Vec<String>,
    stdin: Option<Vec<u8>>,
    display: String,
) -> DirectPlan {
    let Some(path) = which(app, program) else {
        return DirectPlan::Missing(program.to_string());
    };
    argv.insert(0, path.to_string_lossy().into_owned());
    let mut spawn = Spawn::exec(&argv).with_path(app.config.search_path.as_deref());
    if let Some(data) = stdin {
        spawn = spawn.with_stdin(data);
    }
    DirectPlan::Run {
        spawn,
        display,
        tool: program.to_string(),
    }
}

fn anew(app: &App, body: &Value) -> Result<DirectPlan, ApiError> {
    if !param_truthy(body, "input_data", false) {
        return Ok(bad("Input data is required"));
    }
    let input_data = param_str(body, "input_data", "");
    let output_file = param_str(body, "output_file", "");
    let additional_args = param_str(body, "additional_args", "");
    reject_nul("output_file", &output_file)?;

    let mut argv = Vec::new();
    if param_truthy(body, "output_file", false) {
        argv.push(output_file);
    }
    argv.extend(tokenize_param("additional_args", &additional_args)?);

    let display = format!("anew {}", argv.join(" "));
    let stdin = format!("{input_data}\n").into_bytes();
    Ok(launch_exec(app, "anew", argv, Some(stdin), display))
}

fn hakrawler(app: &App, body: &Value) -> Result<DirectPlan, ApiError> {
    if !param_truthy(body, "url", false) {
        return Ok(bad("URL parameter is required"));
    }
    let url = param_str(body, "url", "");
    let depth = param_str(body, "depth", "2");
    let forms = param_truthy(body, "forms", true);
    let robots = param_truthy(body, "robots", true);
    let sitemap = param_truthy(body, "sitemap", true);
    let wayback = param_truthy(body, "wayback", false);
    let additional_args = param_str(body, "additional_args", "");
    reject_nul("depth", &depth)?;

    let mut argv = vec!["-d".to_string(), depth];
    if forms {
        argv.push("-s".to_string());
    }
    if robots || sitemap || wayback {
        argv.push("-subs".to_string());
    }
    argv.push("-u".to_string());
    argv.extend(tokenize_param("additional_args", &additional_args)?);

    let display = format!("hakrawler {}", argv.join(" "));
    let stdin = format!("{url}\n").into_bytes();
    Ok(launch_exec(app, "hakrawler", argv, Some(stdin), display))
}

fn libc_database_dir() -> Option<PathBuf> {
    let mut candidates = vec![PathBuf::from("/opt/libc-database")];
    if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
        candidates.push(PathBuf::from(home).join("libc-database"));
    }
    candidates.into_iter().find(|dir| dir.is_dir())
}

fn is_executable(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

fn libc_database(app: &App, body: &Value) -> Result<DirectPlan, ApiError> {
    let action = param_str(body, "action", "find");
    let symbols = param_str(body, "symbols", "");
    let libc_id = param_str(body, "libc_id", "");
    let additional_args = param_str(body, "additional_args", "");

    let (script, raw_target) = match action.as_str() {
        "find" => {
            if !param_truthy(body, "symbols", false) {
                return Ok(bad("Symbols parameter is required for find action"));
            }
            ("find", ("symbols", symbols))
        }
        "dump" => {
            if !param_truthy(body, "libc_id", false) {
                return Ok(bad(
                    "libc_id parameter is required for dump/download actions",
                ));
            }
            ("dump", ("libc_id", libc_id))
        }
        "download" => {
            if !param_truthy(body, "libc_id", false) {
                return Ok(bad(
                    "libc_id parameter is required for dump/download actions",
                ));
            }
            ("download", ("libc_id", libc_id))
        }
        _ => return Ok(bad(&format!("Invalid action: {action}"))),
    };

    let mut argv = tokenize_param(raw_target.0, &raw_target.1)?;
    argv.extend(tokenize_param("additional_args", &additional_args)?);

    let Some(dir) = libc_database_dir() else {
        return Ok(DirectPlan::Missing("libc-database".to_string()));
    };
    let executable = dir.join(script);
    if !is_executable(&executable) {
        return Ok(DirectPlan::Missing(
            executable.to_string_lossy().into_owned(),
        ));
    }
    let display = format!("./{script} {}", argv.join(" "));
    let mut full_argv = Vec::with_capacity(argv.len() + 1);
    full_argv.push(executable.to_string_lossy().into_owned());
    full_argv.extend(argv);
    let spawn = Spawn::exec(&full_argv)
        .with_current_dir(dir)
        .with_path(app.config.search_path.as_deref());
    Ok(DirectPlan::Run {
        spawn,
        display,
        tool: "libc-database".to_string(),
    })
}

fn qsreplace(app: &App, body: &Value) -> Result<DirectPlan, ApiError> {
    if !param_truthy(body, "urls", false) {
        return Ok(bad("URLs parameter is required"));
    }
    let urls = param_str(body, "urls", "");
    let replacement = param_str(body, "replacement", "FUZZ");
    let additional_args = param_str(body, "additional_args", "");
    reject_nul("replacement", &replacement)?;

    let mut argv = vec![replacement];
    argv.extend(tokenize_param("additional_args", &additional_args)?);

    let display = format!("qsreplace {}", argv.join(" "));
    let stdin = format!("{urls}\n").into_bytes();
    Ok(launch_exec(app, "qsreplace", argv, Some(stdin), display))
}

fn rpcclient(app: &App, body: &Value) -> Result<DirectPlan, ApiError> {
    if !param_truthy(body, "target", false) {
        return Ok(bad("Target parameter is required"));
    }
    let target = param_str(body, "target", "");
    let username = param_str(body, "username", "");
    let password = param_str(body, "password", "");
    let domain = param_str(body, "domain", "");
    let commands = param_str(body, "commands", "enumdomusers;enumdomgroups;querydominfo");
    let additional_args = param_str(body, "additional_args", "");
    reject_nul("target", &target)?;
    reject_nul("username", &username)?;
    reject_nul("password", &password)?;
    reject_nul("domain", &domain)?;

    let mut argv = Vec::new();
    let has_user = param_truthy(body, "username", false);
    let has_pass = param_truthy(body, "password", false);
    if has_user && has_pass {
        argv.push("-U".to_string());
        argv.push(format!("{username}%{password}"));
    } else if has_user {
        argv.push("-U".to_string());
        argv.push(username);
    } else {
        argv.push("-U".to_string());
        argv.push(String::new());
    }
    if param_truthy(body, "domain", false) {
        argv.push("-W".to_string());
        argv.push(domain);
    }
    argv.push(target);
    argv.extend(tokenize_param("additional_args", &additional_args)?);

    let display = format!("rpcclient {}", argv.join(" "));
    let stdin = format!("{}\n", commands.replace(';', "\n")).into_bytes();
    Ok(launch_exec(app, "rpcclient", argv, Some(stdin), display))
}

fn uro(app: &App, body: &Value) -> Result<DirectPlan, ApiError> {
    if !param_truthy(body, "urls", false) {
        return Ok(bad("URLs parameter is required"));
    }
    let urls = param_str(body, "urls", "");
    let whitelist = param_str(body, "whitelist", "");
    let blacklist = param_str(body, "blacklist", "");
    let additional_args = param_str(body, "additional_args", "");

    let mut argv = Vec::new();
    if param_truthy(body, "whitelist", false) {
        argv.push("--whitelist".to_string());
        argv.extend(tokenize_param("whitelist", &whitelist)?);
    }
    if param_truthy(body, "blacklist", false) {
        argv.push("--blacklist".to_string());
        argv.extend(tokenize_param("blacklist", &blacklist)?);
    }
    argv.extend(tokenize_param("additional_args", &additional_args)?);

    let display = format!("uro {}", argv.join(" "));
    let stdin = format!("{urls}\n").into_bytes();
    Ok(launch_exec(app, "uro", argv, Some(stdin), display))
}
