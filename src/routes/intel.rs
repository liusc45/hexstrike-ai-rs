use std::net::{Ipv4Addr, Ipv6Addr};

use axum::http::StatusCode;
use serde::Serialize;
use serde_json::{Value, json};

use crate::{App, envelope::timestamp_now, error::ApiError, pyfmt::py_truthy};

type Reply = Result<(u16, Value), ApiError>;

pub async fn handle(_app: &App, rest: &str, _query: &str, body: &Value) -> Reply {
    match rest {
        "analyze-target" => analyze_target(body).await,
        "technology-detection" => detect_technologies(body).await,
        "select-tools" | "optimize-parameters" | "create-attack-chain" | "smart-scan" => Err(
            ApiError::not_implemented(&format!("/api/intelligence/{rest}")),
        ),
        _ => Err(ApiError::new(
            StatusCode::NOT_FOUND,
            &format!("No route for /api/intelligence/{rest}"),
        )),
    }
}

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum TargetType {
    WebApplication,
    ApiEndpoint,
    NetworkHost,
    BinaryFile,
    CloudService,
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Technology {
    Wordpress,
    Php,
    Dotnet,
    Unknown,
}

struct Profile<'a> {
    target: &'a str,
    kind: TargetType,
    addresses: Vec<Ipv4Addr>,
    technologies: Vec<Technology>,
    cms: Option<&'static str>,
}

fn server_error(message: &str) -> ApiError {
    let mut error = ApiError::internal(message);
    if let Value::Object(ref mut body) = error.body {
        body.remove("success");
    }
    error
}

fn value_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_f64() => "float",
        Value::Number(_) => "int",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
        Value::String(_) => "str",
    }
}

fn request_profile(body: &Value) -> Result<Option<Profile<'_>>, ApiError> {
    if body.is_null() {
        return Err(server_error(
            "400 Bad Request: The browser (or proxy) sent a request that this server could not understand.",
        ));
    }
    if !py_truthy(body) || body.get("target").is_none() {
        return Ok(None);
    }
    let value = &body["target"];
    let target = value.as_str().ok_or_else(|| {
        server_error(&format!(
            "'{}' object has no attribute 'startswith'",
            value_type(value)
        ))
    })?;
    Profile::new(target).map(Some)
}

fn required() -> (u16, Value) {
    (400, json!({"error": "Target is required"}))
}

async fn analyze_target(body: &Value) -> Reply {
    let Some(profile) = request_profile(body)? else {
        return Ok(required());
    };
    Ok((
        200,
        json!({"success": true, "target_profile": profile.to_dict(), "timestamp": timestamp_now()}),
    ))
}

async fn detect_technologies(body: &Value) -> Reply {
    let Some(profile) = request_profile(body)? else {
        return Ok(required());
    };
    let mut recommendations = serde_json::Map::new();
    for technology in &profile.technologies {
        let (name, tools, focus) = match technology {
            Technology::Wordpress => (
                "WordPress",
                &["wpscan", "nuclei"][..],
                ["plugin vulnerabilities", "theme issues", "user enumeration"],
            ),
            Technology::Php => (
                "PHP",
                &["nikto", "sqlmap", "ffuf"][..],
                ["code injection", "file inclusion", "SQL injection"],
            ),
            _ => continue,
        };
        recommendations.insert(
            name.into(),
            json!({"tools": tools, "focus_areas": focus, "priority": "high"}),
        );
    }
    Ok((
        200,
        json!({"success": true, "target": profile.target, "detected_technologies": profile.technologies,
        "cms_type": profile.cms, "technology_recommendations": recommendations,
        "target_profile": profile.to_dict(), "timestamp": timestamp_now()}),
    ))
}

fn decimal_digit(c: char) -> bool {
    const ZEROES: &[u32] = &[
        0x30, 0x660, 0x6f0, 0x7c0, 0x966, 0x9e6, 0xa66, 0xae6, 0xb66, 0xbe6, 0xc66, 0xce6, 0xd66,
        0xde6, 0xe50, 0xed0, 0xf20, 0x1040, 0x1090, 0x17e0, 0x1810, 0x1946, 0x19d0, 0x1a80, 0x1a90,
        0x1b50, 0x1bb0, 0x1c40, 0x1c50, 0xa620, 0xa8d0, 0xa900, 0xa9d0, 0xa9f0, 0xaa50, 0xabf0,
        0xff10, 0x104a0, 0x10d30, 0x11066, 0x110f0, 0x11136, 0x111d0, 0x112f0, 0x11450, 0x114d0,
        0x11650, 0x116c0, 0x11730, 0x118e0, 0x11950, 0x11c50, 0x11d50, 0x11da0, 0x11f50, 0x16a60,
        0x16ac0, 0x16b50, 0x1d7ce, 0x1d7d8, 0x1d7e2, 0x1d7ec, 0x1d7f6, 0x1e140, 0x1e2f0, 0x1e4f0,
        0x1e950, 0x1fbf0,
    ];
    let point = c as u32;
    ZEROES
        .partition_point(|zero| *zero <= point)
        .checked_sub(1)
        .is_some_and(|i| point - ZEROES[i] < 10)
}

fn offline_ip(hostname: &str) -> Option<Ipv4Addr> {
    if hostname.eq_ignore_ascii_case("localhost") {
        return Some(Ipv4Addr::LOCALHOST);
    }
    if let Ok(ip) = hostname.parse() {
        return Some(ip);
    }
    let mut parts = hostname.split('.').peekable();
    let mut bytes = 0;
    let mut address = 0;
    while let Some(part) = parts.next() {
        let (digits, radix) =
            if let Some(hex) = part.strip_prefix("0x").or_else(|| part.strip_prefix("0X")) {
                (hex, 16)
            } else if part.starts_with('0') {
                (part, 8)
            } else {
                (part, 10)
            };
        if digits.starts_with('+') {
            return None;
        }
        let value = u32::from_str_radix(digits, radix).ok()?;
        if parts.peek().is_none() {
            return (value <= (u32::MAX >> (8 * bytes))).then(|| Ipv4Addr::from(address | value));
        }
        if bytes == 3 || value > 255 {
            return None;
        }
        bytes += 1;
        address |= value << (32 - 8 * bytes);
    }
    None
}

fn bracketed_host(authority: &str) -> Result<&str, ApiError> {
    let host_port = authority.rsplit('@').next().unwrap_or_default();
    if !authority.contains(['[', ']']) {
        return Ok(host_port.split(':').next().unwrap_or_default());
    }
    if !authority.contains('[') || !authority.contains(']') {
        return Err(server_error("Invalid IPv6 URL"));
    }
    let (ip, port) = if let Some((before, inside)) = host_port.split_once('[') {
        if !before.is_empty() {
            return Err(server_error("Invalid IPv6 URL"));
        }
        inside.split_once(']').unwrap_or((inside, ""))
    } else {
        (host_port.split(':').next().unwrap_or_default(), "")
    };
    if !port.is_empty() && !port.starts_with(':') {
        return Err(server_error("Invalid IPv6 URL"));
    }
    if let Some(version) = ip.strip_prefix('v') {
        return version
            .split_once('.')
            .filter(|(v, addr)| {
                !v.is_empty() && v.bytes().all(|b| b.is_ascii_hexdigit()) && !addr.is_empty()
            })
            .map(|_| ip)
            .ok_or_else(|| server_error("IPvFuture address is invalid"));
    }
    if ip.parse::<Ipv4Addr>().is_ok() {
        return Err(server_error("An IPv4 address cannot be in brackets"));
    }
    let addr = ip
        .split_once('%')
        .filter(|(_, scope)| !scope.is_empty() && !scope.contains('%'))
        .map_or(ip, |(addr, _)| addr);
    addr.parse::<Ipv6Addr>().map(|_| ip).map_err(|_| {
        server_error(&format!(
            "'{ip}' does not appear to be an IPv4 or IPv6 address"
        ))
    })
}

fn url_host(authority: &str) -> Result<&str, ApiError> {
    let hostname = bracketed_host(authority)?;
    if authority.chars().any(|c| {
        matches!(
            c as u32,
            0x2047
                | 0x2048
                | 0x2049
                | 0x2100
                | 0x2101
                | 0x2105
                | 0x2106
                | 0x2a74
                | 0xfe13
                | 0xfe16
                | 0xfe55
                | 0xfe56
                | 0xfe5f
                | 0xfe6b
                | 0xff03
                | 0xff0f
                | 0xff1a
                | 0xff1f
                | 0xff20
        )
    }) {
        return Err(server_error(&format!(
            "netloc '{authority}' contains invalid characters under NFKC normalization"
        )));
    }
    Ok(hostname)
}

fn classify(target: &str) -> Result<(TargetType, Option<Ipv4Addr>), ApiError> {
    if let Some(url) = target
        .strip_prefix("http://")
        .or_else(|| target.strip_prefix("https://"))
    {
        let clean = url.replace(['\r', '\n', '\t'], "");
        let location = clean.split(['?', '#']).next().unwrap_or_default();
        let (host, path) = location.split_at(location.find('/').unwrap_or(location.len()));
        let (prefix, last) = path.rsplit_once('/').unwrap_or(("", path));
        let last = last.split(';').next().unwrap_or_default();
        let is_api = prefix.contains("/api/") || prefix.ends_with("/api") || last == "api";
        return Ok((
            if is_api {
                TargetType::ApiEndpoint
            } else {
                TargetType::WebApplication
            },
            offline_ip(url_host(host)?),
        ));
    }
    let name = target.strip_suffix('\n').unwrap_or(target);
    if name.split('.').count() == 4
        && name
            .split('.')
            .all(|part| (1..=3).contains(&part.chars().count()) && part.chars().all(decimal_digit))
    {
        return Ok((TargetType::NetworkHost, None));
    }
    if name.rsplit_once('.').is_some_and(|(prefix, suffix)| {
        !prefix.is_empty()
            && prefix
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.'))
            && suffix.len() >= 2
            && suffix.bytes().all(|c| c.is_ascii_alphabetic())
    }) {
        return Ok((TargetType::WebApplication, offline_ip(target)));
    }
    if [".exe", ".bin", ".elf", ".so", ".dll"]
        .iter()
        .any(|ext| target.ends_with(ext))
    {
        return Ok((TargetType::BinaryFile, None));
    }
    let lower = target.to_lowercase();
    if ["amazonaws.com", "azure", "googleapis.com"]
        .iter()
        .any(|cloud| lower.contains(cloud))
    {
        return Ok((TargetType::CloudService, None));
    }
    Ok((TargetType::Unknown, None))
}

impl<'a> Profile<'a> {
    fn new(target: &'a str) -> Result<Self, ApiError> {
        let (kind, ip) = classify(target)?;
        let mut technologies = vec![];
        let mut cms = None;
        if kind == TargetType::WebApplication {
            let lower = target.to_lowercase();
            if lower.contains("wordpress") || lower.contains("wp-") {
                technologies.push(Technology::Wordpress);
                cms = Some("WordPress");
            } else if lower.contains("drupal") {
                cms = Some("Drupal");
            } else if lower.contains("joomla") {
                cms = Some("Joomla");
            }
            if lower.contains("php") {
                technologies.push(Technology::Php);
            }
            if lower.contains(".asp") {
                technologies.push(Technology::Dotnet);
            }
            if technologies.is_empty() {
                technologies.push(Technology::Unknown);
            }
        }
        Ok(Self {
            target,
            kind,
            addresses: ip.into_iter().collect(),
            technologies,
            cms,
        })
    }

    fn to_dict(&self) -> Value {
        let base = match self.kind {
            TargetType::WebApplication => 7.0,
            TargetType::ApiEndpoint => 6.0,
            TargetType::NetworkHost => 8.0,
            TargetType::BinaryFile => 4.0,
            TargetType::CloudService => 5.0,
            TargetType::Unknown => 3.0,
        };
        let score = (base
            + self.technologies.len() as f64 * 0.5
            + if self.cms.is_some() { 1.5 } else { 0.0 })
        .min(10.0);
        let risk = match score {
            8.0.. => "critical",
            6.0.. => "high",
            4.0.. => "medium",
            _ => "low",
        };
        let mut confidence = 0.5;
        if !self.addresses.is_empty() {
            confidence += 0.1;
        }
        if self
            .technologies
            .first()
            .is_some_and(|t| *t != Technology::Unknown)
        {
            confidence += 0.2;
        }
        if self.cms.is_some() {
            confidence += 0.1;
        }
        if self.kind != TargetType::Unknown {
            confidence += 0.1;
        }
        json!({"target": self.target, "target_type": self.kind, "ip_addresses": self.addresses,
            "open_ports": [], "services": {}, "technologies": self.technologies, "cms_type": self.cms,
            "cloud_provider": null, "security_headers": {}, "ssl_info": {}, "subdomains": [], "endpoints": [],
            "attack_surface_score": score, "risk_level": risk, "confidence_score": confidence})
    }
}
