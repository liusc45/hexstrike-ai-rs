use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

use serde_json::{Map, Value, json};

use crate::App;

const ESSENTIAL: &[&str] = &[
    "nmap", "gobuster", "dirb", "nikto", "sqlmap", "hydra", "john", "hashcat",
];
const NETWORK: &[&str] = &[
    "rustscan",
    "masscan",
    "autorecon",
    "nbtscan",
    "arp-scan",
    "responder",
    "nxc",
    "enum4linux-ng",
    "rpcclient",
    "enum4linux",
];
const WEB: &[&str] = &[
    "ffuf",
    "feroxbuster",
    "dirsearch",
    "dotdotpwn",
    "xsser",
    "wfuzz",
    "gau",
    "waybackurls",
    "arjun",
    "paramspider",
    "x8",
    "jaeles",
    "dalfox",
    "httpx",
    "wafw00f",
    "burpsuite",
    "zaproxy",
    "katana",
    "hakrawler",
];
const VULN: &[&str] = &["nuclei", "wpscan", "graphql-scanner", "jwt-analyzer"];
const PASSWORD: &[&str] = &[
    "medusa",
    "patator",
    "hash-identifier",
    "ophcrack",
    "hashcat-utils",
];
const BINARY: &[&str] = &[
    "gdb",
    "radare2",
    "binwalk",
    "ropgadget",
    "checksec",
    "objdump",
    "ghidra",
    "pwntools",
    "one-gadget",
    "ropper",
    "angr",
    "libc-database",
    "pwninit",
];
const FORENSICS: &[&str] = &[
    "volatility3",
    "vol",
    "steghide",
    "hashpump",
    "foremost",
    "exiftool",
    "strings",
    "xxd",
    "file",
    "photorec",
    "testdisk",
    "scalpel",
    "bulk-extractor",
    "stegsolve",
    "zsteg",
    "outguess",
];
const CLOUD: &[&str] = &[
    "prowler",
    "scout-suite",
    "trivy",
    "kube-hunter",
    "kube-bench",
    "docker-bench-security",
    "checkov",
    "terrascan",
    "falco",
    "clair",
];
const OSINT: &[&str] = &[
    "amass",
    "subfinder",
    "fierce",
    "dnsenum",
    "theharvester",
    "sherlock",
    "social-analyzer",
    "recon-ng",
    "maltego",
    "spiderfoot",
    "shodan-cli",
    "censys-cli",
    "have-i-been-pwned",
];
const EXPLOITATION: &[&str] = &["metasploit", "exploit-db", "searchsploit"];
const API: &[&str] = &[
    "api-schema-analyzer",
    "postman",
    "insomnia",
    "curl",
    "httpie",
    "anew",
    "qsreplace",
    "uro",
];
const WIRELESS: &[&str] = &["kismet", "wireshark", "tshark", "tcpdump"];
const ADDITIONAL: &[&str] = &[
    "smbmap",
    "volatility",
    "sleuthkit",
    "autopsy",
    "evil-winrm",
    "paramspider",
    "airmon-ng",
    "airodump-ng",
    "aireplay-ng",
    "aircrack-ng",
    "msfvenom",
    "msfconsole",
    "graphql-scanner",
    "jwt-analyzer",
];
const CATEGORIES: &[(&str, &[&str])] = &[
    ("essential", ESSENTIAL),
    ("network", NETWORK),
    ("web_security", WEB),
    ("vuln_scanning", VULN),
    ("password", PASSWORD),
    ("binary", BINARY),
    ("forensics", FORENSICS),
    ("cloud", CLOUD),
    ("osint", OSINT),
    ("exploitation", EXPLOITATION),
    ("api", API),
    ("wireless", WIRELESS),
    ("additional", ADDITIONAL),
];

fn candidate_names(tool: &str) -> Vec<&str> {
    match tool {
        "nxc" => vec!["nxc", "crackmapexec"],
        "enum4linux-ng" => vec!["enum4linux-ng", "enum4linux"],
        "theharvester" => vec!["theharvester", "theHarvester"],
        other => vec![other],
    }
}

fn search_dirs(app: &App) -> Vec<PathBuf> {
    match &app.config.search_path {
        Some(dirs) => dirs.clone(),
        None => std::env::var_os("PATH")
            .map(|path| std::env::split_paths(&path).collect())
            .unwrap_or_default(),
    }
}

fn find_on_path(app: &App, name: &str) -> Option<PathBuf> {
    search_dirs(app)
        .into_iter()
        .map(|dir| dir.join(name))
        .find(|path| is_executable(path))
}

fn httpx_python_script(path: &Path) -> bool {
    use std::io::Read;
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let mut header = [0u8; 256];
    let Ok(read) = file.read(&mut header) else {
        return false;
    };
    let Some(first) = header[..read].split(|&b| b == b'\n').next() else {
        return false;
    };
    let Ok(line) = std::str::from_utf8(first) else {
        return false;
    };
    line.starts_with("#!") && line.to_ascii_lowercase().contains("python")
}

pub fn which(app: &App, tool: &str) -> Option<PathBuf> {
    if tool.contains('/') {
        let path = PathBuf::from(tool);
        return is_executable(&path).then_some(path);
    }
    for name in candidate_names(tool) {
        let Some(path) = find_on_path(app, name) else {
            continue;
        };
        if tool == "httpx" && httpx_python_script(&path) {
            continue;
        }
        return Some(path);
    }
    None
}

fn is_executable(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

pub async fn report(app: &App) -> Value {
    let mut status = Map::new();
    let mut tools_resolved = Map::new();
    for (_, tools) in CATEGORIES {
        for tool in *tools {
            let path = which(app, tool);
            status
                .entry((*tool).to_string())
                .or_insert_with(|| json!(path.is_some()));
            tools_resolved
                .entry((*tool).to_string())
                .or_insert_with(|| {
                    path.map(|p| json!(p.to_string_lossy()))
                        .unwrap_or(Value::Null)
                });
        }
    }
    let is_up = |tool: &str| status.get(tool) == Some(&Value::Bool(true));
    let missing_essential_tools: Vec<Value> = ESSENTIAL
        .iter()
        .filter(|tool| !is_up(tool))
        .map(|tool| json!(*tool))
        .collect();
    let categories: Map<String, Value> = CATEGORIES
        .iter()
        .map(|(name, tools)| {
            let available = tools.iter().filter(|tool| is_up(tool)).count();
            (
                (*name).to_string(),
                json!({"total": tools.len(), "available": available}),
            )
        })
        .collect();
    json!({
        "status": "healthy",
        "message": "HexStrike AI Tools API Server is operational",
        "version": crate::VERSION,
        "tools_status": status,
        "missing_essential_tools": missing_essential_tools,
        "tools_resolved": tools_resolved,
        "all_essential_tools_available": ESSENTIAL.iter().all(|tool| is_up(tool)),
        "total_tools_available": status.values().filter(|v| *v == &Value::Bool(true)).count(),
        "total_tools_count": CATEGORIES.iter().map(|(_, tools)| tools.len()).sum::<usize>(),
        "category_stats": categories,
        "cache_stats": app.cache.stats(),
        "telemetry": app.telemetry.stats().await,
        "uptime": app.start.elapsed().as_secs_f64(),
    })
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn finds_executables_on_the_search_path() {
        let dir = std::env::temp_dir().join(format!("hexstrike-which-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("hexstrike-which-probe"), "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(
            dir.join("hexstrike-which-probe"),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        std::fs::write(dir.join("hexstrike-which-plain"), "x").unwrap();
        let app = App::with_tools(
            crate::config::Config {
                search_path: Some(vec![dir.clone()]),
                ..Default::default()
            },
            "[]",
        );
        assert!(which(&app, "hexstrike-which-probe").is_some());
        assert!(which(&app, "hexstrike-which-plain").is_none());
        assert!(which(&app, "hexstrike-which-absent").is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn which_resolves_aliases_and_filters_python_httpx() {
        let dir = std::env::temp_dir().join(format!("hexstrike-alias-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("crackmapexec"), "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(dir.join("crackmapexec"), fs::Permissions::from_mode(0o755))
            .unwrap();
        std::fs::write(dir.join("httpx"), "#!/usr/bin/python3\n").unwrap();
        std::fs::set_permissions(dir.join("httpx"), fs::Permissions::from_mode(0o755)).unwrap();
        let app = App::with_tools(
            crate::config::Config {
                search_path: Some(vec![dir.clone()]),
                ..Default::default()
            },
            "[]",
        );
        assert_eq!(
            which(&app, "nxc").as_deref(),
            Some(dir.join("crackmapexec").as_path())
        );
        assert!(which(&app, "httpx").is_none());
        std::fs::write(dir.join("httpx"), "#!/bin/sh\n").unwrap();
        assert_eq!(
            which(&app, "httpx").as_deref(),
            Some(dir.join("httpx").as_path())
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn duplicated_inventory_names_are_counted_once() {
        let dir = std::env::temp_dir().join(format!("hexstrike-dup-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for tool in ["paramspider", "graphql-scanner", "jwt-analyzer"] {
            std::fs::write(dir.join(tool), "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(dir.join(tool), fs::Permissions::from_mode(0o755)).unwrap();
        }
        let app = App::with_tools(
            crate::config::Config {
                search_path: Some(vec![dir.clone()]),
                ..Default::default()
            },
            "[]",
        );
        let report = report(&app).await;
        let tools = report["tools_status"].as_object().unwrap();
        assert_eq!(tools.len(), 124);
        assert_eq!(report["total_tools_count"], 127);
        assert_eq!(report["total_tools_available"], 3);
        for tool in ["paramspider", "graphql-scanner", "jwt-analyzer"] {
            assert_eq!(tools[tool], json!(true));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
