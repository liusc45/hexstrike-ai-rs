use std::{path::PathBuf, time::Duration};

#[derive(Clone, Debug)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub allow_shell: bool,
    pub files_dir: PathBuf,
    pub search_path: Option<Vec<PathBuf>>,
    pub token: Option<String>,
    pub command_timeout: Duration,
}

#[derive(Debug)]
pub enum Command {
    Serve(Config),
    Mcp,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".into(),
            port: 8888,
            allow_shell: false,
            files_dir: PathBuf::from("/tmp/hexstrike_files"),
            search_path: None,
            token: None,
            command_timeout: Duration::from_secs(300),
        }
    }
}

fn is_loopback(host: &str) -> bool {
    host == "127.0.0.1" || host == "::1" || host.eq_ignore_ascii_case("localhost")
}

pub fn parse(args: &[String]) -> Result<Command, String> {
    match args.first().map(String::as_str) {
        Some("mcp") => return Ok(Command::Mcp),
        Some(other) if other != "serve" && !other.starts_with('-') => {
            return Err(format!("unknown command '{other}' (expected: serve, mcp)"));
        }
        _ => {}
    }
    let rest = if args.first().map(String::as_str) == Some("serve") {
        &args[1..]
    } else {
        args
    };
    let mut config = Config {
        host: env("HEXSTRIKE_HOST", "127.0.0.1"),
        port: number(&env("HEXSTRIKE_PORT", "8888"), "HEXSTRIKE_PORT")?,
        token: std::env::var("HEXSTRIKE_TOKEN")
            .ok()
            .filter(|value| !value.is_empty()),
        command_timeout: Duration::from_secs(number(
            &env("HEXSTRIKE_COMMAND_TIMEOUT", "300"),
            "HEXSTRIKE_COMMAND_TIMEOUT",
        )?),
        ..Config::default()
    };
    let mut flags = rest.iter();
    while let Some(flag) = flags.next() {
        match flag.as_str() {
            "--host" => config.host = value(&mut flags, flag)?.to_string(),
            "--port" => config.port = number(value(&mut flags, flag)?, flag)?,
            "--allow-shell" => config.allow_shell = true,
            "--timeout" => {
                config.command_timeout =
                    Duration::from_secs(number(value(&mut flags, flag)?, flag)?)
            }
            "--token" => {
                let text = value(&mut flags, flag)?;
                config.token = if text.is_empty() {
                    None
                } else {
                    Some(text.to_string())
                };
            }
            other => return Err(format!("unknown flag '{other}'")),
        }
    }
    if !is_loopback(&config.host) && config.token.as_ref().is_none_or(|token| token.is_empty()) {
        return Err(format!(
            "binding to non-loopback host '{}' requires HEXSTRIKE_TOKEN or --token",
            config.host
        ));
    }
    config.command_timeout = config
        .command_timeout
        .clamp(Duration::from_secs(1), Duration::from_secs(3600));
    Ok(Command::Serve(config))
}

fn env(key: &str, default: &str) -> String {
    std::env::var(key)
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| default.to_string())
}

fn number<T: std::str::FromStr>(text: &str, what: &str) -> Result<T, String> {
    text.trim()
        .parse()
        .map_err(|_| format!("{what} must be a number, got '{text}'"))
}

fn value<'a>(flags: &mut impl Iterator<Item = &'a String>, flag: &str) -> Result<&'a str, String> {
    flags
        .next()
        .map(String::as_str)
        .ok_or_else(|| format!("{flag} needs a value"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flags(args: &[&str]) -> Vec<String> {
        args.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn defaults_bind_to_loopback_without_shell() {
        let Command::Serve(config) = parse(&flags(&[])).unwrap() else {
            panic!()
        };
        assert_eq!(config.host, "127.0.0.1");
        assert_eq!(config.port, 8888);
        assert!(!config.allow_shell);
    }

    #[test]
    fn flags_and_subcommands() {
        let Command::Serve(config) =
            parse(&flags(&["serve", "--port", "9000", "--allow-shell"])).unwrap()
        else {
            panic!()
        };
        assert_eq!(config.port, 9000);
        assert!(config.allow_shell);
        assert!(matches!(parse(&flags(&["mcp"])), Ok(Command::Mcp)));
        assert_eq!(
            parse(&flags(&["--port"])).unwrap_err(),
            "--port needs a value"
        );
        assert_eq!(
            parse(&flags(&["--port", "x"])).unwrap_err(),
            "--port must be a number, got 'x'"
        );
        assert!(parse(&flags(&["wat"])).is_err());
    }

    #[test]
    fn leading_flags_default_to_serve() {
        let Command::Serve(config) = parse(&flags(&["--port", "9000"])).unwrap() else {
            panic!()
        };
        assert_eq!(config.port, 9000);
        assert_eq!(config.host, "127.0.0.1");
        assert!(!config.allow_shell);
        assert_eq!(config.token, None);
    }

    #[test]
    fn loopback_succeeds_without_token() {
        let Command::Serve(config) = parse(&flags(&["--host", "127.0.0.1"])).unwrap() else {
            panic!()
        };
        assert_eq!(config.token, None);
        let Command::Serve(config) = parse(&flags(&["--host", "localhost"])).unwrap() else {
            panic!()
        };
        assert_eq!(config.host, "localhost");
        let Command::Serve(config) = parse(&flags(&["--host", "::1"])).unwrap() else {
            panic!()
        };
        assert_eq!(config.host, "::1");
    }

    #[test]
    fn remote_host_requires_token() {
        let err = parse(&flags(&["--host", "0.0.0.0"])).unwrap_err();
        assert!(err.contains("token"), "{err}");
        let Command::Serve(config) =
            parse(&flags(&["--host", "0.0.0.0", "--token", "secret"])).unwrap()
        else {
            panic!()
        };
        assert_eq!(config.token.as_deref(), Some("secret"));
    }

    #[test]
    fn command_timeout_comes_from_the_flag_and_is_clamped() {
        let Command::Serve(config) = parse(&flags(&["--timeout", "900"])).unwrap() else {
            panic!()
        };
        assert_eq!(config.command_timeout, Duration::from_secs(900));
        let Command::Serve(config) = parse(&flags(&["--timeout", "9000"])).unwrap() else {
            panic!()
        };
        assert_eq!(config.command_timeout, Duration::from_secs(3600));
    }
}
