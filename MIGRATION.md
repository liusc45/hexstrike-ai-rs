# Migration plan

Rust fork of [0x4m4/hexstrike-ai](https://github.com/0x4m4/hexstrike-ai), commit `d689933`. The HTTP server moved from Flask to axum. `hexstrike_mcp.py` stays in Python. It still calls the server over HTTP. That client is simpler to keep than to rewrite, and agents already launch it.

The reason is practical. The Python server hung in use. The process stopped answering and did not recover. This binary replaces that process. It is not a second product.

## What is ported

| Piece | Status |
|---|---|
| 75 of 90 `/api/tools/*` routes | They run. The command comes from `tools/tools.json`, compiled from the Python handlers by `tools/extract_tools.py`. |
| 15 tool routes | 501. They write a temp script, build a list, or run in-process: angr, api_fuzzer, api_schema_analyzer, browser-agent, burpsuite-alternative, enum4linux-ng, gdb, gdb-peda, graphql_scanner, http-framework, jwt_analyzer, metasploit, pacu, pwntools, radare2. |
| `/api/visual`, `/api/intelligence`, `/api/bugbounty`, `/api/ai`, `/api/vuln-intel` | 501. In Python these were in-process logic, not a CLI. |
| `/api/python/*` | 403. Arbitrary Python execution was not ported. |
| `/api/command` | 403 unless `--allow-shell`. |
| `/api/files/*`, `/api/payloads/generate`, `/health`, processes, cache, telemetry | Ported. `/api/files/delete` accepts DELETE and POST, because the MCP posts and Flask answered 405. |
| `POST /api/error-handling/test-recovery` | 501. The MCP calls it. It is not reimplemented. |
| MCP client | The Python one. Same tool names, paths, and bodies. It gained `--lazy` and `--health-timeout`. |

`GET /health` reports the crate version (`6.1.0`), not Python's 6.0.0.

## How it was checked

- 1,844 vectors from the 75 handlers, generated and checked against the original Python functions. They include unicode, negatives, large integers, bools, and floats.
- The same 1,844 requests against a real Python server and against this binary, with stubs that print their arguments: 1,762 identical envelopes and 0 unclassified differences. The other 85 are broken quoting (Python runs them, Rust answers 400), the upstream ghidra `timeout=` bug, the text of a 500, and a stale `recovery_info` that Python keeps in its cache.
- Unit, HTTP contract, behaviour, file-confinement, golden, and property tests. The last full run passed.

On the same machine, 600 calls to a stub: Python 7,250 ms and 100.7 MB, Rust 2,519 ms and 14.7 MB. Startup until `/health` was 2,253 ms against 321 ms. Idle RSS was 40.5 MB against 8.2 MB. The release binary is 2.7 MB. The Python virtualenv was 128 MB. That measures the server with fake tools, not a real pentest.

## Intentional differences

- Listens on `127.0.0.1`, not on every interface. The container uses `0.0.0.0` because the port mapping is what limits access.
- A timeout sends SIGTERM to the process group and SIGKILL if the leader does not die. Python signalled only the leader, so a child could stay alive. If the leader dies immediately, the grace period is not waited out.
- Each stream is capped at a 512 KiB head and a 512 KiB tail. Python appended without a limit.
- There is no per-line log. The Python server filled a multi-gigabyte log.
- A timeout that produced output counts as a telemetry failure and, if there was output, the envelope says `success: true` and is cached, as in Python.
- Automatic recovery for nmap, gobuster, and nuclei does not retry. It runs once and returns `recovery_info`.
- A JSON body that is not an object answers 400. Python crashed with `AttributeError` and a 500.
- A payload `size` that is not an integer answers 400. Python turned that into a 500, or the earlier port turned it into a silent 1024.
- When a token is set, every route except `/health` requires `Authorization: Bearer <token>` and answers 401 without it. The comparison is constant-time. With no token, loopback stays open, because `hexstrike_mcp.py` sends no `Authorization` header. The token is a shared secret, not user accounts.
- `httpx`: the extractor emits `httpx -l <target>`, like Python. ProjectDiscovery reads a host list from `-l` and one target from `-u`, so the server runs `httpx -u <target>` unless the target is an existing file.
- The server timeout is `--timeout` or `HEXSTRIKE_COMMAND_TIMEOUT`, clamped to 1 to 3600 seconds, default 300. A route can still ask for its own timeout in `tools.json`. The MCP client's `--timeout` is only how long that client waits for the HTTP answer, so keep it above the server's.
- On the six routes that run through `sh -c` (`anew`, `hakrawler`, `libc-database`, `qsreplace`, `rpcclient`, `uro`), shell syntax in `additional_args` answers 400. Every other tool route already rejected it.
- Python runs from `uv`. `uv sync` installs `mcp` and `requests` for the client, from `uv.lock`. The old server's import-time packages are the `server` dependency group, which is not installed by default. `angr` and `pwntools` are not in it.

## Plan from here

The server rewrite is the product. The MCP client is not. Do not port `hexstrike_mcp.py` to Rust.

1. Keep Python authoritative on `127.0.0.1:8888` until cutover is explicitly approved. Run the Rust binary on another loopback port and point one MCP client at it with `--server`.
2. Port a manual route only 1:1 from its Python handler. Do not invent a handler. Leave the routes that are not ported, and the in-process families, at 501. The MCP tools that call those routes stay; they already surface the HTTP error.
3. Leave `/api/python/*` at 403. Leave `/api/command` off unless the process is started with `--allow-shell`.
4. Shrink the remaining holes in the Rust server. The files API must not follow a symlink out of its directory, including a symlink created between the check and the write. Tool routes that are not marked `shell` must keep rejecting shell syntax. The default bind stays loopback.
5. Keep the MCP client in Python and install it with `uv`, using only the imports that file needs. Do not install the old server's Flask, Selenium, angr, or pwntools stack for the client.
6. `tools/extract_tools.py` and `tools/ab_stubs.py` stay. They execute the original handlers and diff the two servers. Delete `hexstrike_server.py` only after cutover, and only if those checks can still read it from git.
7. Cut over launchd last: same working directory, same Homebrew `PATH`, absolute path to the release binary, no bearer token. Roll back by loading the Python job again.

## Still open

- Branch coverage. It is not measured against the 95% target.
- PGO. It is not measured. The release profile uses thin LTO.
- Parity is not total. 15 tool routes answer 501: angr, api_fuzzer, api_schema_analyzer, browser-agent, burpsuite-alternative, enum4linux-ng, gdb, gdb-peda, graphql_scanner, http-framework, jwt_analyzer, metasploit, pacu, pwntools, radare2. So does every route under `/api/visual`, `/api/intelligence`, `/api/bugbounty`, `/api/ai`, and `/api/vuln-intel`, and `POST /api/error-handling/test-recovery`. The MCP tools that call them return the HTTP error.
- Cutover. On this machine the launchd job on port 8888 is still Python. The MCP client can point at this binary on another loopback port first. The launchd job changes only after that is approved.
- No published release. `install.sh` and the ghcr.io image have nothing to download yet.
- A race remains between the path check and the file write. A caller who can write files through this API can also launch commands, so the race was left open.
- A command that backgrounds a child and exits can set `output_incomplete` and leave that child. Killing it after the leader has been reaped would reopen the process group to another process.

## Unsafe

One block, `libc::killpg` in `src/executor.rs`. It kills the command's process group. It was not replaced with `/bin/kill` because a destructor cannot wait on another process. The binary has `#![forbid(unsafe_code)]`. The library does not.

## Upstream logic taken

Logic from upstream that this fork takes.

1. Done: health aliases in `src/health.rs`. `nxc` also finds `crackmapexec`, `enum4linux-ng` also finds `enum4linux`, and `theharvester` also finds `theHarvester`. `httpx` is not counted if the file on `PATH` is a Python script (shebang contains `python`). `/health` gains two additive fields, `missing_essential_tools` and `tools_resolved`. Existing keys stay. `tools_status` stays 124 booleans. `total_tools_count` stays 127.
2. Done: a non-loopback bind requires a token, in `src/config.rs`. The token comes from `HEXSTRIKE_TOKEN` or `--token`. Hosts other than `127.0.0.1`, `::1`, and `localhost` fail `parse()` without a token. When a token is set, `src/routes/mod.rs` checks it on every request except `/health`. Loopback without a token still works.
3. Done: `--lazy` and `--health-timeout` in `hexstrike_mcp.py`. `--health-timeout` defaults to 15 seconds and the health probe uses it, with two retries one second apart. `--lazy` skips the blocking health wait. Tool names, paths, and bodies do not change. The `self.ai_generate_payload` and `self.api_fuzzer` calls are left alone on purpose. Those routes stay 501. No payload or exploit logic.
