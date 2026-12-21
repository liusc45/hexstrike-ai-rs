<div align="center">

<img src="assets/hexstrike-logo.png" alt="Red crab with a pirate patch, the mark of this Rust fork" width="220"/>

# HexStrike AI MCP Agents
### Rust fork of the AI-powered cybersecurity automation platform

[![Rust](https://img.shields.io/badge/Rust-axum-orange.svg)](https://www.rust-lang.org/)
[![License](https://img.shields.io/badge/License-MIT-green.svg)](LICENSE)
[![Upstream](https://img.shields.io/badge/fork-0x4m4%2Fhexstrike--ai-red.svg)](https://github.com/0x4m4/hexstrike-ai)
[![MCP](https://img.shields.io/badge/MCP-Python%20client-purple.svg)](hexstrike_mcp.py)
[![Version](https://img.shields.io/badge/Version-6.1.0-orange.svg)](https://github.com/liusc45/hexstrike-ai-rs)

**The HTTP server is rewritten in Rust. The MCP client stays in Python. That client is a thin HTTP proxy, and rewriting it would not make the server simpler.**

</div>

---

## Why this fork

I tried the original Python server and it hung. The process stopped answering and there was no useful way to get it back, so I rewrote the server in Rust (axum). The JSON contract that `hexstrike_mcp.py` already speaks is the same. The license is still MIT, the same as [0x4m4/hexstrike-ai](https://github.com/0x4m4/hexstrike-ai).

The crab with the pirate patch replaces the bear. That is the mark of the change.

On the same machine, with stub tools rather than a real pentest:

| | Python | Rust |
|---|---|---|
| Idle RAM | 40.5 MB | 8.2 MB |
| Time until `/health` | 2,253 ms | 321 ms |
| 600 stub calls | 7,250 ms, 100.7 MB | 2,519 ms, 14.7 MB |

The release binary is 2.7 MB. The Python virtualenv that ran the old server was 128 MB. A local Docker image of this fork is 11.5 MB.

Upstream is owned and developed by [OTT Cybersecurity LLC](https://overthetop.ae/). This fork does not change that.

---

## Architecture

```mermaid
graph TD
    A[AI agent] -->|MCP stdio| B[hexstrike_mcp.py]
    B -->|HTTP JSON| C[hexstrike serve]
    C --> D[78 tool routes]
    C --> E[files, processes, cache, telemetry]
    C --> F[501: manual tools and in-process families]
    D --> G[nmap, nuclei, and the other CLIs on PATH]
```

1. The agent talks to `hexstrike_mcp.py` over stdio, as before.
2. The MCP client calls this server over HTTP.
3. `hexstrike serve` runs the tool, or answers 501 or 403 when that route was not ported.
4. The security tools themselves are not in the binary. They have to be on `PATH`.

What matches Python, and what does not, is in [MIGRATION.md](MIGRATION.md).

---

## Installation

Rust stable is required (edition 2024, rustc 1.95 or newer; required by `sysinfo` 0.40).

```bash
git clone https://github.com/liusc45/hexstrike-ai-rs
cd hexstrike-ai-rs
cargo build --release
./target/release/hexstrike serve
```

The server listens on `127.0.0.1:8888`. If that port is already taken:

```bash
./target/release/hexstrike serve --port 8899
```

| Flag | Effect |
|---|---|
| `--host` | Bind address. Default `127.0.0.1`. `localhost` and `::1` work. Any other host refuses to start unless a token is set. |
| `--port` | Port. Default `8888`. |
| `--token` | Required together with a non-loopback `--host`. `HEXSTRIKE_TOKEN` does the same. When a token is set, every route except `/health` needs `Authorization: Bearer <token>` and answers 401 without it. |
| `--timeout` | Limit for one command, in seconds, from 1 to 3600. Default 300. `HEXSTRIKE_COMMAND_TIMEOUT` does the same. |
| `--allow-shell` | Enables `POST /api/command`. Without it the route answers 403. |

`HEXSTRIKE_HOST` and `HEXSTRIKE_PORT` do the same. A flag wins over the variable. The process exits 0 on SIGTERM and on Ctrl-C.

### Docker

```bash
docker build -t hexstrike-ai-rs .
docker run --rm -p 127.0.0.1:8888:8888 hexstrike-ai-rs
```

The image listens on all interfaces. The port mapping is what keeps it on loopback. It does not install nmap or the other tools.

`install.sh`, the `.deb` / `.rpm` packages, and `ghcr.io/liusc45/hexstrike-ai-rs` are produced when a `vX.Y.Z` tag is pushed. There is no release yet. See [docs/PACKAGING.md](docs/PACKAGING.md).

### MCP client

The client is still Python. Point it at the server:

```bash
uv run python hexstrike_mcp.py --server http://127.0.0.1:8888 --lazy
```

When the server requires a Bearer token, pass `--token` or set `HEXSTRIKE_TOKEN` (or `HEXSTRIKE_API_TOKEN`). Precedence is `--token` > `HEXSTRIKE_TOKEN` > `HEXSTRIKE_API_TOKEN`. When configured, the client sends `Authorization: Bearer <token>` on every HTTP request, including `/health`, and never logs the token.

```bash
HEXSTRIKE_TOKEN=your-secret uv run python hexstrike_mcp.py --server http://127.0.0.1:8888
```

`--lazy` starts the MCP process without waiting on `/health`, so a slow machine does not kill the stdio handshake. `--health-timeout` defaults to 15 seconds. Without `--lazy` the client probes `/health` twice, one second apart, and does not follow redirects.

`uv sync` installs `mcp` and `requests`. There is no `requirements.txt` and no venv to activate. The extractor and the stub comparison are stdlib: `uv run python tools/extract_tools.py`.

The old Python server is still in the tree for comparison. Its import-time packages are the `server` group, not the default install:

```bash
uv sync --group server
uv run --group server python hexstrike_server.py
```

angr and pwntools are not in that group. Those routes answer 501 on this fork.

Claude Desktop, Cursor, or another MCP client:

```json
{
  "mcpServers": {
    "hexstrike-ai": {
      "command": "uv",
      "args": [
        "run",
        "--directory",
        "/path/to/hexstrike-ai-rs",
        "python",
        "hexstrike_mcp.py",
        "--server",
        "http://127.0.0.1:8888",
        "--lazy"
      ],
      "timeout": 300
    }
  }
}
```

#### Flags, transport, and errors

| Flag | Default | Notes |
|---|---|---|
| `--server` | `http://127.0.0.1:8888` | Must be `http`/`https` with a valid host and port, no query/fragment/whitespace |
| `--token` | unset | Bearer token; precedence is `--token` > `HEXSTRIKE_TOKEN` > `HEXSTRIKE_API_TOKEN` |
| `--timeout` | `300` | Request read timeout in seconds (must be `> 0`) |
| `--health-timeout` | `15` | `/health` probe timeout in seconds (must be `> 0`) |
| `--lazy` | `false` | Skip the startup `/health` probe |
| `--debug` | `false` | Enable debug logging (stderr only; tokens are never logged) |

All logs go to `stderr` so `stdout` stays clean for MCP stdio JSON-RPC. The client reuses a pooled `requests.Session`, disables redirects, and sets `trust_env=False` for loopback hosts (`127.0.0.1`, `localhost`, `::1`) so ambient proxy env vars cannot intercept local calls or leak Bearer tokens. `GET` retries transient `ConnectionError`/`ConnectTimeout` errors; `POST` retries only when the request never reached the server (connection refused, DNS error, or connect timeout) and never retries on read timeouts, post-send disconnects, or HTTP status codes. Without `--lazy`, the startup `/health` probe runs once on success and is reused before starting FastMCP.

Non-2xx responses and redirects return structured dicts with `success: false`, `status_code`, and preserved server JSON fields: `401` appends token setup guidance, `405` includes `allow` when present, `413` returns a clean size-limit message, `415` preserves the JSON `Content-Type` message, and `501` preserves `not_implemented: true` and the server error text. Removed/disabled routes return `403` (`/api/python/*`, and `/api/command` without `--allow-shell`); unported routes return `501` (`/api/ai/*`, `/api/vuln-intel/*`, 12 manual `/api/tools/*` routes, and partial families).

Run the MCP client test suite (no `mcp` package required; live tests use `target/debug/hexstrike` and skip if missing):

```bash
python3 -m unittest discover -s tests -p "test_mcp_*.py" -v
```

### Security tools

Install the CLIs you actually use (Homebrew, apt, or the upstream list). The server only looks them up on `PATH`. A missing tool returns `tool_unavailable`, it does not crash the process.

### Verify

```bash
curl -s http://127.0.0.1:8888/health
```

A healthy answer has `"status": "healthy"` and `"version": "6.1.0"`. `tools_status` is still a map of booleans. Two fields are added: `missing_essential_tools` and `tools_resolved`.

Name lookup follows a short alias list. `nxc` counts if `crackmapexec` is installed. `enum4linux-ng` counts if `enum4linux` is installed. `theharvester` also finds `theHarvester`. A `httpx` whose file starts with a Python shebang is ignored, so a pip script is not reported as the ProjectDiscovery binary.

`POST /api/intelligence/smart-scan` answers **501**. That route is in-process Python and is not ported yet. Do not use it as a health check.

---

## What runs

Of 90 `/api/tools/*` routes, **78 run**. 75 are generated from the Python handlers. Three are written in Rust because each one runs several commands and reads their output: `graphql_scanner`, `jwt_analyzer` and `api_schema_analyzer`. Their answers are pinned to the Python server. The other 12 answer 501: angr, api_fuzzer, browser-agent, burpsuite-alternative, enum4linux-ng, gdb, gdb-peda, http-framework, metasploit, pacu, pwntools, radare2.

Twenty-three in-process routes are written in Rust and pinned to the Python handlers: `/api/visual/*` (3 of 3), `/api/ctf/*` (5 of 7), `/api/process/*` (9 of 11), `/api/error-handling/*` (2 of 7), `/api/intelligence/*` (2 of 6) and `/api/bugbounty/*` (2 of 6). The rest of those families, and all of `/api/ai/*` and `/api/vuln-intel/*`, answer 501. Payload and exploit generation is not ported on purpose. [MIGRATION.md](MIGRATION.md) has the route-by-route table.

`/api/python/*` answers 403. `/api/command` answers 403 unless the server was started with `--allow-shell`.

### Core endpoints

| Endpoint | Method | Status |
|---|---|---|
| `/health` | GET | Ported |
| `/api/command` | POST | 403 unless `--allow-shell` |
| `/api/telemetry` | GET | Ported |
| `/api/cache/stats` | GET | Ported |
| `/api/files/create`, `modify`, `list` | POST / GET | Ported. Paths cannot leave the files directory. |
| `/api/files/delete` | DELETE and POST | Ported. Upstream Flask answered 405 to the MCP's POST. |
| `/api/payloads/generate` | POST | Ported. Buffer, cyclic, and random patterns only. |
| `/api/processes/list`, `status`, `dashboard`, `terminate`, `pause`, `resume` | GET / POST | Ported |
| `/api/intelligence/*` and the other in-process families | POST | Ported in part, see MIGRATION.md. What is not ported answers 501. |
| `/api/python/*` | POST / DELETE | 403 |

### MCP tools that still call a live route

Network and web tools whose route was compiled still work the same way: `nmap_scan`, `rustscan_scan`, `masscan_scan`, `gobuster_scan`, `feroxbuster_scan`, `ffuf_scan`, `nuclei_scan`, `sqlmap_scan`, `trivy_scan`, and the rest of the 78. Tools whose route is 501 still exist in the MCP client. The client turns that HTTP error into `{"error": "Request failed: …", "success": false}`, which is what it already did.

---

## Security

- The server binds to loopback by default. A non-loopback `--host` will not start unless `HEXSTRIKE_TOKEN` or `--token` is set. When a token is set, every route except `/health` needs `Authorization: Bearer <token>` and answers 401 without it. It is a shared secret, not user accounts.
- The MCP client refuses a server URL that is not `http` or `https`, and it does not follow redirects.
- With `--allow-shell`, an agent can run shell commands as the user who started the server.
- Run it where that is acceptable: a test VM, or a machine you control.
- Only test systems you own or have written permission to test.

---

## Contributing

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

`tools/extract_tools.py` rebuilds `tools/tools.json` from the original Python handlers and checks them. That script stays in Python because it has to execute those handlers.

---

## License

MIT. See [LICENSE](LICENSE).

Upstream author: **m0x4m4** — [0x4m4.com](https://www.0x4m4.com) · [hexstrike.com](https://www.hexstrike.com)

This fork: [liusc45/hexstrike-ai-rs](https://github.com/liusc45/hexstrike-ai-rs)
