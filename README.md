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

Upstream is owned and developed by [OTT Cybersecurity LLC](https://overthetop.ae/). This fork does not change that.

---

## Architecture

```mermaid
graph TD
    A[AI agent] -->|MCP stdio| B[hexstrike_mcp.py]
    B -->|HTTP JSON| C[hexstrike serve]
    C --> D[75 tool routes]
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

Rust stable is required (edition 2024, rustc 1.85 or newer).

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
| `--host` | Bind address. Default `127.0.0.1`. `localhost` and `::1` work. |
| `--port` | Port. Default `8888`. |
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
python3 hexstrike_mcp.py --server http://127.0.0.1:8888
```

Claude Desktop, Cursor, or another MCP client:

```json
{
  "mcpServers": {
    "hexstrike-ai": {
      "command": "python3",
      "args": [
        "/path/to/hexstrike-ai-rs/hexstrike_mcp.py",
        "--server",
        "http://127.0.0.1:8888"
      ],
      "timeout": 300
    }
  }
}
```

### Security tools

Install the CLIs you actually use (Homebrew, apt, or the upstream list). The server only looks them up on `PATH`. A missing tool returns `tool_unavailable`, it does not crash the process.

### Verify

```bash
curl -s http://127.0.0.1:8888/health
```

A healthy answer has `"status": "healthy"` and `"version": "6.1.0"`.

`POST /api/intelligence/analyze-target` answers **501**. That family was in-process Python and is not ported. Do not use it as a health check.

---

## What runs

Of 90 `/api/tools/*` routes, **75 run**. The other 15 answer 501, because the Python handler wrote a temp script, built a list, or ran inside the process: angr, api_fuzzer, api_schema_analyzer, browser-agent, burpsuite-alternative, enum4linux-ng, gdb, gdb-peda, graphql_scanner, http-framework, jwt_analyzer, metasploit, pacu, pwntools, radare2.

These families also answer 501: `/api/visual`, `/api/intelligence`, `/api/bugbounty`, `/api/ai`, `/api/vuln-intel`.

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
| `/api/intelligence/*` and the other in-process families | POST | 501 |
| `/api/python/*` | POST / DELETE | 403 |

### MCP tools that still call a live route

Network and web tools whose route was compiled still work the same way: `nmap_scan`, `rustscan_scan`, `masscan_scan`, `gobuster_scan`, `feroxbuster_scan`, `ffuf_scan`, `nuclei_scan`, `sqlmap_scan`, `trivy_scan`, and the rest of the 75. Tools whose route is 501 still exist in the MCP client. The client turns that HTTP error into `{"error": "Request failed: …", "success": false}`, which is what it already did.

---

## Security

- The server binds to loopback by default. Do not expose it on a public interface.
- With `--allow-shell`, an agent can run shell commands as the user who started the server.
- Run it where that is acceptable: a test VM, or a machine you control.
- Only test systems you own or have written permission to test.
- This fork does not add authentication. Upstream did not send a bearer token.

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
