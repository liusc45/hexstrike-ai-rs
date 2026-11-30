# HexStrike AI migration to Rust

As of 2026-11-29 this is a Rust (axum) fork of [0x4m4/hexstrike-ai](https://github.com/0x4m4/hexstrike-ai). The renderer matches the original handlers on **1,844 vectors for 75 of 90 tool routes**. A stub-tool run against the real Python server on the same payloads returned **1,762 identical envelopes and 0 unexplained differences**. The other 15 tool routes, and the in-process visual, intelligence, bug bounty, AI and vuln-intel families, answer HTTP 501. `/api/command` is off unless the process is started with `--allow-shell`. Python stays authoritative on `127.0.0.1:8888` until cutover is approved.

## 1. Codebase audit, legacy census and latent bugs

The baseline is the MIT-licensed fork of `0x4m4/hexstrike-ai` at `d689933`. The port is in the working tree on `feature/rust-axum`. Flask owns the HTTP contract. FastMCP exposes tools over stdio and calls Flask over HTTP. The dossier describes a macOS arm64 launchd service, `com.fer.hexstrike`, on port 8888 with Homebrew on its PATH.

| Inventory | Evidence at this revision |
|---|---|
| Flask server | 17,289 physical lines and 156 decorated routes. The dossier counts 54 classes. Parsing the module yields 44 Python class definitions, including nested classes. Embedded source strings are data for this count. |
| Python MCP | 5,470 lines and 150 distinct decorated tool names. There are 151 decorated definitions because `httpx_probe` occurs twice, at lines 2676 and 3392. The client references 91 tool endpoint names, one of which has no server route. |
| Tool registry | 90 POST routes. Of these, 75 compile from Flask handlers and 15 are manual. Six compiled templates need a shell. There are 84 handlers that directly call only the plain execution helper, three that can select recovery, and three that call neither helper directly. |
| Health inventory | 127 entries in 13 categories, 124 distinct names. Category totals count duplicates. Availability counts distinct executables. See `hexstrike_server.py:9027–9129`. |
| Deployment snapshot | The dossier records 75 of 124 binaries available, 12,319 commands, 34.6% success, 2.43 s mean duration and 37.4% cache hits. These describe the owner's Python service. They cannot serve as a controlled benchmark. |
| Skill census | The before/after telemetry scans are pending. Comment density, nesting, average function length and timed migration buckets have no measured ledger values. |

The following line references use the baseline above. Operational observations come from the supplied dossier and review.

| Legacy defect or incident | Evidence | Disposition in the port |
|---|---|---|
| Unauthenticated service listens on every IPv4 interface | Flask setup at `hexstrike_server.py:94`, sensitive routes at 9137 and 14468, bind at 17289. The MCP sends ordinary requests at `hexstrike_mcp.py:210,234`. | **Default exposure fixed.** Rust binds 127.0.0.1 by default. Absence of application authentication is deliberate for the unchanged client. |
| Files API accepts paths outside its base | `hexstrike_server.py:8939,8962,8980,8999`. The running Python service wrote `/tmp/hexstrike_ab_escape.txt` outside `/tmp/hexstrike_files`. | **Demonstrated case fixed.** Rust resolves against the base and the contract test checks absence of an escaped file. A rejected path returns HTTP 200 with `success:false`. This test establishes the observed case only. |
| List and status try to serialize a live `Popen` | `hexstrike_server.py:5581–5592,9308–9315,9334–9346`. Cleanup at 6916 is skipped on the timeout path at 6925–6943, so list can keep returning 500 after a timeout. | **Fixed.** The Rust registry emits JSON process metadata and removes finished PIDs after the executor returns. Empty list is 200, active list/status are 200 and absent status is 404. |
| Executor rejects a handler's `timeout=` keyword | `hexstrike_server.py:8636,12266,12287`. Empty Ghidra binary gives 400. Passing validation reaches the invalid call and gives 500. The manual angr handler has the same call-site defect at 12575. | **Fixed for Ghidra.** Rust accepts a numeric analysis timeout bounded to 1–3,600 seconds. The recorded Python stub accepted extra keywords and masked the crash. Angr remains 501. |
| MCP defaults silently override route defaults | `hexstrike_mcp.py:284` sends `-sV` and empty additional arguments. Direct POST defaults are `-sCV` and `-T4 -Pn` at `hexstrike_server.py:10333–10336`. | **Preserved deliberately.** The same wrapper still sends explicit values. Direct JSON calls still get the route defaults. |
| `burpsuite_scan` calls an absent route | `hexstrike_mcp.py:3490` calls `/api/tools/burpsuite`. The distinct alternative is registered at `hexstrike_server.py:14224`. | **Preserved deliberately.** Unknown name returns 404. Substituting the alternative would change the wrapper's semantics. |
| `delete_file` uses the wrong HTTP method | `hexstrike_mcp.py:883` posts to the DELETE-only route at `hexstrike_server.py:9198`. Flask returns 405 on that path. | **Fixed, subject to owner decision.** Rust accepts both methods. |
| Timeout signals only the leader | `hexstrike_server.py:6876,6934–6943`. The child process can leave descendants holding pipes. | **Group signalling implemented.** Rust gives each launch a process group, signals it with TERM and escalates to KILL if the leader exceeds its five-second grace. A leader exiting before a TERM-resistant descendant is a remaining case to verify. |
| Output capture grows without a bound | `hexstrike_server.py:6790–6818` appends both streams to strings. | **Bounded capture implemented.** Each stream has a 512 KiB head and 512 KiB tail. The intermediate-size readout defect in §4 is still open. |
| Per-line logging amplifies disk usage | `hexstrike_server.py:79,6806,6817` creates a file handler and logs each output line. The dossier records a 5.0 GB log during the restart incident (`hexstrike-migration-dossier.md:22`). The contribution from each source was not measured. | **Fixed in the Rust executor.** It drains bytes without per-line logging. Reclaiming the pre-existing log is an operations decision. |
| Duplicate launchd job repeatedly restarted | `hexstrike-migration-dossier.md:13,22` identifies the intended service and stale `com.hexstrike.ai` KeepAlive job, restarting every ten seconds. The plist is external to this checkout. | **Fixed operationally according to the dossier.** Duplicate removed, old log still present at that observation. Verify a single job again at cutover. |

## 2. Target Rust architecture and module graph

One library owns `App`. One binary constructs `Arc<App>` and mounts the axum 0.8 router on Tokio. The default CLI action and `serve` start HTTP. The `mcp` arm prints a diagnostic and exits 2. The release profile currently uses thin LTO and strips symbols. The manifest has no rmcp dependency.

```text
hexstrike_mcp.py → HTTP → main → routes::router → routes::{tools,command,files,processes,system}
routes::tools → tools::Registry → render::evaluate → run::call → tokenize / health::which
run::execute → cache → executor (Tokio child, capped drains) → envelope
             ↘ process::Registry / telemetry
routes::{files,processes,system} → Files / Registry / health / Cache / Telemetry
```

Neither crate root sets `#![forbid(unsafe_code)]`. The skill permits a documented exception. The three unsafe blocks are Unix signal calls with integer arguments. The standard child handle can signal one child, while these operations need a process group or a signal-zero liveness probe. `src/executor.rs:163` calls `libc::killpg` on timeout, `src/process.rs:99` calls it for process controls, and `src/process.rs:63` calls `libc::kill(pid, 0)` before escalation. These calls do not dereference application pointers. The crate does not meet the skill's zero-unsafe target.

Physical line counts include blanks, tests and comments, counted from the inspected text. Each listed file meets the ≤400 target. The skill's final census is pending.

| File | Lines | Responsibility |
|---|---:|---|
| `src/cache.rs` | 136 | Success cache, expiry, eviction and counters |
| `src/capped.rs` | 97 | Bounded byte capture and elision marker |
| `src/config.rs` | 112 | CLI and environment defaults |
| `src/envelope.rs` | 82 | Executor JSON, timestamps, unavailable-tool and recovery metadata |
| `src/error.rs` | 60 | HTTP error status and JSON bodies |
| `src/executor.rs` | 260 | Tokio child, deadline, process group and concurrent pipe drains |
| `src/files.rs` | 216 | File resolution, file operations and generated file contents |
| `src/health.rs` | 242 | PATH executable lookup and health inventory |
| `src/lib.rs` | 58 | Shared application state, registry construction and runtime constants |
| `src/main.rs` | 59 | CLI entry point, TCP listener, SIGTERM and Ctrl-C shutdown |
| `src/process.rs` | 150 | PID registry, process metadata and Unix signalling |
| `src/pyfmt.rs` | 83 | Python-style scalar conversion, equality and truthiness |
| `src/routes/command.rs` | 39 | Raw command route and opt-in check |
| `src/routes/files.rs` | 100 | File, directory and payload HTTP handlers |
| `src/routes/mod.rs` | 82 | Route registration, request decoding, fallback and 101 MiB body limit |
| `src/routes/processes.rs` | 109 | Process list, status, controls and dashboard HTTP shapes |
| `src/routes/system.rs` | 32 | Health, cache, telemetry, error statistics and fallback handlers |
| `src/routes/tools.rs` | 31 | Tool name lookup, manual-route response and dispatch |
| `src/telemetry.rs` | 197 | Execution counters, OS samples and network I/O |
| `src/tokenize.rs` | 128 | Shell-like word splitting and syntax classification |
| `src/tools/mod.rs` | 38 | Load and index embedded registry rows |
| `src/tools/render.rs` | 359 | Interpret conditions, validation, rendering and result fields |
| `src/tools/run.rs` | 109 | Resolve launch, apply timeout policy, cache, record and finish |
| `src/tools/spec.rs` | 142 | Serde types for registry data and operations |
| `src/util.rs` | 5 | Poison-tolerant mutex acquisition |
| `tests/contract.rs` | 395 | Router-level contracts with temporary files and fake programs |
| `tests/golden.rs` | 157 | Renderer corpus and shell-flag checks |
| `tests/properties.rs` | 58 | Tokenizer and capture properties |

| Legacy symbol | Rust destination | Change at the call site |
|---|---|---|
| Flask `app.run` and decorators | `main::serve`, `routes::router` | One router owns method and path selection. |
| The 90 Flask tool handlers | `tools::Registry`, `tools::render::evaluate`, `routes::tools::tool` | Generated rows describe 75 handlers. Manual rows carry their reason for returning 501. |
| `execute_command`, `HexStrikeCache` | `tools::run::execute`, `cache::Cache` | Shared cache and telemetry travel with `App`. The rendered command identifies a tool result. |
| `EnhancedCommandExecutor.execute` | `executor::run`, `capped::Capped`, `envelope::from_output` | Explicit launch type, duration and PID callback. |
| `execute_command_with_recovery`, `IntelligentErrorHandler` | `envelope::with_recovery`, `routes::system::error_stats` | Single-attempt metadata and static statistics. |
| `ProcessManager`, `process_dashboard` | `process::Registry`, `routes::processes` | JSON metadata is independent of the child handle. |
| `TelemetryCollector.get_stats`, `health_check` | `telemetry::Telemetry::stats`, `health::report` | Shared counters and direct PATH lookup. |
| `FileOperationsManager`, `generate_payload` | `files::Files`, `routes::files` | Route validation and base-directory resolution. |
| `HexStrikeClient`, `setup_mcp_server` | Existing `hexstrike_mcp.py` | Python still owns wrapper names, defaults, compositions and stdio. |

## 3. API ergonomics

**Tool route.** A POST to `/api/tools/xxd` with `{}` returns 400 and `{"error":"File path parameter is required"}` in both implementations. No executable is needed. The Flask handler at `hexstrike_server.py:12145–12175` contains the validation, command assembly and dispatch. The relevant validation branch reads as follows.

```python
file_path = params.get("file_path", "")
if not file_path:
    return jsonify({"error": "File path parameter is required"}), 400
```

The generated row carries the same default, condition and response. After the name lookup, the Rust handler uses the same call site for every compiled row (`src/routes/tools.rs`).

```rust
let (status, value) = run::call(&app, spec, &super::json_body(body)?).await?;
```

**Executor.** Inside Python's cached helper (`hexstrike_server.py:8654–8655`) the executor owns a shell command and returns a dictionary.

```python
executor = EnhancedCommandExecutor(command)
result = executor.execute()
```

The corresponding Rust helper has already selected a `Spawn` and a `Duration`. It receives a typed `ExecOutput`, records the PID at launch, and converts the result to the wire format (`src/tools/run.rs`).

```rust
let out = executor::run(spawn, timeout, |pid| processes.register(pid, key, timeout)).await;
if let Some(pid) = out.pid {
    processes.finish(pid);
}
let value = envelope::from_output(&out);
```

## 4. Test harness, property fuzzing and parity strategy

| Evidence | What it establishes | Limit |
|---|---|---|
| 30 unit tests | Executor I/O, timeout clock, closed stdin, cache, process registry, config, telemetry counters, quoting and rendering. | No branch coverage figure follows from a test count. |
| 7 HTTP contract tests | In-process axum requests cover JSON, method handling, tool dispatch, wrapper executable order, partial timeout output, denied paths, command gating and representative 501s. | These tests do not compare two HTTP servers. |
| 2 golden tests | The extractor invokes the **original Python functions** with isolated recorders. The Rust renderer replays 1,693 rows, including defaults, only/missing parameters, falsy values, null and awkward quoting. The second test checks shell classification for successful non-awkward templates. | Render comparisons assert command text, recovery mode, cache flag, mkdir list, response and post-execution fields. Rows with interpreter exceptions compare 500 status only. The Python recorder accepts arbitrary keywords. |
| 4 proptests | Arbitrary tokenizer input does not panic, single-quote encoding round-trips, re-encoding tokenized argv is stable, and changing byte chunk boundaries leaves capped capture invariant. | A self-round-trip cannot establish equivalence to a shell or detect a shared buffer readout error. |
| Lints | The executing agent reported a clean `cargo clippy --all-targets -- -D warnings` and the test counts above on 2026-11-29. | No new run or doc-test result is claimed here. |

**Pending HTTP A/B.** Use a second, disposable Python instance on loopback (the harness uses 8898) and the Rust side port (8899). Both get the same stub-only tool environment, working files and request order. Leave the installed service on 8888 out of the run. Clear both caches before each pass. Send every golden payload to the same route on both servers. Each executable, including pipeline members and wrapped programs, must resolve to an inert recorder. Echo the program identity and argv with unambiguous argument boundaries. Isolate file and directory effects, including absolute output directories. A successful call means the expected recorder ran. Explicit early responses must have no tool invocation.

`tools/ab_stubs.py` is a draft. Its stub uses `ARG%%s`, which prints a literal placeholder. Its PATH includes installed binaries, its stub list omits shell pipeline members, and its timeout wrapper delegates to another executable. The comparator also accepts paired 500s by status alone and clears caches after the corpus pass. `tools/ab_check.py` is a smaller smoke comparator with broader exclusions. Neither supplies a passing full-corpus result.

**Comparison rules.**

- Index the results by route and vector number. Compare HTTP status, program and ordered argument boundaries, stdout/stderr, return code, booleans, validation bodies and route-specific fields exactly. JSON object key order is immaterial. No numerical tolerance is needed for deterministic values (epsilon zero).
- The only volatile **tool envelope values** are `timestamp` and `execution_time`. Require their keys, types and formats, and verify timeout clock behavior separately. The additive allowlist in `ab_stubs.py` is `error_code`, `tool`, `output_truncated`, `recovery_info`. Require code `tool_unavailable` and the missing program name on direct lookup failure (rc 127), and `output_truncated:true` on elision. Preserve and compare existing Python keys, including recovery info on first-attempt success. Validate the synthetic failure history against §8.
- For non-tool responses, assert nested key sets and types. Compare fixed configuration, directory entries by name, and the health inventory under identical PATHs. Normalize the two fixture roots. Validate file `modified`, PID identity, process timing, uptime and system samples by type and relation to the fixture. Drive cache counters through a known sequence and check deltas. Keep version, health-probe accounting, network counters, dashboard omissions and random file contents under their explicit §8 rules.
- Run the **tokenizer versus `/bin/sh` differential** on every rendered non-shell golden command, including the 17 auto routes the reviewer identified with quoted substitutions. Compare what the inert shell-side recorder receives with Rust's argv. Classify policy rejections or shell syntax errors individually, including awkward/unbalanced cases. No blanket skips. Compare the six shell templates with inert pipeline components. Save the first differing case and both observations.
- Accept the harness when all 1,693 vectors have a verdict, each expected divergence has a ledger reason, and unexpected differences and unexplained skips are zero. Exercise supported system routes and the 403/404/405/501 distinctions separately. Record exercised cases and failures with `log-parity-run`.

**Coverage and known checks before cutover.** Measure instrumented **branch** coverage across library and HTTP paths, including error branches. Record covered/total branches, exclusions and the report for that revision. Target ≥95%. Report a shortfall and its untested branches explicitly. Run target and doc tests and record each result with `log-test-run`. The skill limits repair cycles to five iterations or 15 minutes per phase. Keep unresolved cases in the ledger when the budget expires.

| Open evidence or discrepancy | Acceptance check |
|---|---|
| `src/capped.rs:43–50` appends the tail only once the stream exceeds 1 MiB. Above 512 KiB and through 1 MiB inclusive it drops bytes with no truncation flag. | Compare each stream byte-for-byte at head size, head+1, total cap and cap+1. Only the last case may contain an elision marker and flag. |
| Both caches have a 1,000-entry limit, a 3,600-second TTL and eviction at capacity. Python expires from insertion and moves the hit to the end. Rust refreshes its expiry timestamp on hit. Tool and raw-command routes also use different key strings in Rust. | Use controlled ages, a full-cache overwrite and a cross-route cache hit to check expiry, reuse and eviction counts. Verify partial-timeout cache behavior separately (§8). |
| Five unused error-handling paths miss the intended 404 (§7). | Assert the original method on each path. Preserve the two MCP-used error-handling paths and their declared responses. |
| File confinement checks and actual I/O are separate operations. The test covers an ordinary parent-directory escape. | In a disposable tree, check absolute paths, symlink destinations, the base itself and concurrent path changes. Until tested, broader confinement guarantees remain unverified. |
| Registry cleanup and group escalation depend on child exit order. Manual termination can race executor cleanup. | With inert parent/child fixtures, verify no descendant survives timeout, termination reports a consistent result, and final list/status show cleanup. |

## 5. Benchmarking and PGO plan

The workload is HTTP handling, subprocess startup, pipe draining and waiting on I/O. Measure server overhead with inert executables. Use the same machine, architecture, environment, fixture corpus, concurrency and request sequence. Separate cold misses from warmed cache hits. Record request count, cache state, wall time in milliseconds and **peak** server RSS in MB for each comparable stage. The draft harness samples current RSS after a run and defaults to a debug binary. Neither is a release/peak measurement.

| Skill stage | Decision | Acceptance |
|---|---|---|
| `legacy_baseline` | Pending. Measure the isolated Flask instance and record its interpreter and corpus. | Reproducible workload, elapsed time and peak RSS entered via `log-benchmark`. This supplies the 1× denominator. |
| `safe_rust` | Pending. Measure the release build with the same workload. Record the three Unix FFI exceptions. | Same checks and requests pass, then record time, peak RSS, build profile and relative result. |
| `soa_simd` | Omit. There is no identified numeric hot loop or array kernel in the server workload. | Record the omission and reason. Leave its speedup unmeasured. |
| `pgo_lto` | Omit from initial cutover. Reconsider only if profiling shows a server-side CPU bottleneck. The current release uses thin LTO. | If warranted, instrument, train on representative stub traffic, merge with compatible `llvm-profdata`, rebuild using the profile, fat LTO and one codegen unit. Repeat parity, then benchmark the same workload. Otherwise record the omission and reason, including any missing tooling. |

**Telemetry deliverables are pending.** The skill's `scripts/telemetry.py` should initialize `migration_telemetry.json`, scan the Python baseline and Rust tree, and record observations under `discovery`, `blueprint`, `rewrite`, `test_heal`, `parity` and `pgo_bench`. Identify prior test counts as previously reported and leave historical durations unknown. Accept the ledger when it contains the before/after census, source-located bugs, test/coverage and A/B results for identified revisions, measured stages and explicit omissions. Use those records for the code spotlight and story, then `render-infographic`. Accept `migration_infographic.html` when it opens and its scope, counts, omissions and benchmark values agree with the ledger.

## 6. Phased execution roadmap

Keep Python authoritative while Rust runs on the side port. Each phase is a separately reviewable change. Deployment, publication and legacy retirement require owner approval.

### Phase 0 — Ledger and stub harness

- [ ] Freeze the baseline, registry and corpus. Check regeneration is stable and record revision, counts and known errors. Initialize skill telemetry and use §8 as the divergence ledger.
- [ ] Complete the isolated echo-argv harness and comparator in §4. Include deterministic validation, absent executable and boundary cases.
- **Accept** when both isolated instances can process the entire identified corpus with no real tool invocation, the recorder distinguishes empty and quoted arguments, and the report accounts for every case. Record remaining parity differences for phase 1.
- **Rollback** by stopping the two disposable instances and discarding their fixture tree. The installed service still handles its original port.

### Phase 1 — `serve` parity

- [ ] Verify 75 compiled tool routes, the six shell flags, system routes, timeout wrapper order, recovery shapes, bounded capture, cache behavior, process controls and the method/status matrix. Resolve or obtain an explicit disposition for every open difference in §4.
- [ ] Run unit, contract, golden, property and doc tests, lint, branch coverage, the shell differential and stub A/B. Measure the two applicable benchmark stages.
- **Accept** when 1,693/1,693 renderer rows pass, stub A/B has zero unexplained differences, the unchanged MCP handles successes and declared failures, lint is clean, and the ≥95% branch result or a documented exception is available. Record actual timings and peak RSS.
- **Rollback** by keeping MCP pointed at Python and stopping the Rust side port. Retain the fixtures for the next comparison.

### Phase 2 — Cheap manual routes

- [ ] Limit this batch to the five temporary-script handlers (`angr`, `gdb`, `gdb-peda`, `pwntools`, `radare2`), the loop cases (`api_fuzzer`, `metasploit`, `pacu`) and the list-building `enum4linux-ng` handler.
- [ ] Establish default, missing/invalid and awkward-input fixtures per route. Compare inert call records, temporary-file lifecycle, returned keys, status and failure paths. Keep each route's 501 until its contract is verified.
- **Accept** a route when its fixtures pass against both sides or have an explicit ledger exception, including the pre-existing angr keyword failure. Update the matrix and recalculate affected MCP names.
- **Rollback** the individual route to its existing 501. Keep the other verified routes on their own results.

### Phase 3 — Owner gate

- [ ] Record a port/drop decision for the six remaining manual routes and each of the five families covering 23 routes and 27 MCP tools. Include wrapper compositions, the three default capability cuts and the file-delete method decision.
- [ ] For each retained capability require a fixture-backed contract and parity verdict. For each dropped capability record the affected names, status/body and owner acceptance.
- **Accept** only when every affected capability has an owner disposition and every required replacement is verified. Keep Python available while any decision or required implementation remains open.
- **Rollback** a proposed cut by leaving the corresponding Python capability available and postponing cutover.

### Phase 4 — Cutover of `serve`

- [ ] After approval, preserve the previous plist, working directory, interpreter, PATH and rollback binary/environment. Use an absolute path to the Rust binary in `com.fer.hexstrike`, retain `WorkingDirectory` and the Homebrew PATH, and keep loopback:8888. The unchanged Python MCP sends no bearer token.
- [ ] Check one launchd job, SIGTERM shutdown and restart, health inventory, a benign wrapper and a declared unavailable response. Account for the old log under the owner's retention decision.
- [ ] Verify README attribution, MIT license and the manifest repository URL against the intended public fork. Publication is a separate owner action. If upstream tracking continues, retain Python and the extractor, regenerate both JSON files on a sync branch, review route additions/removals and repeat golden and stub A/B checks.
- **Accept** when launchd serves the verified build at the original address, a restart leaves one healthy service, the existing MCP passes the agreed contract, and the skill ledger and infographic match the release evidence.
- **Rollback** by stopping Rust, restoring the saved Python job and its environment on 8888, then checking health and the same wrapper through the unchanged MCP.

### Phase 5 — Optional Rust MCP

- [ ] Proceed only on owner request. Inventory the 150 wrapper names independently of the 90 HTTP routes. A second extractor would need wrapper signatures, defaults, docstrings, indirect calls and multi-endpoint compositions.
- [ ] Verify rmcp's dynamic listing/dispatch, advertised schemas, stdio handshake, JSON result content and per-tool errors against the existing client before choosing an implementation.
- **Accept** only when the client lists the agreed 150 names and schemas, benign fixtures preserve wrapper defaults and composite results, and an unavailable call leaves the session usable. Retire the Python MCP only after wrapper coverage and owner acceptance.
- **Rollback** by selecting the existing Python MCP against the verified `serve` endpoint.

## 7. Parity matrix

The rows below cover every decorated Flask route, plus the MCP's unmatched Burp path and POST alias for file deletion. Statuses describe handler branches for the stated methods. They are source-derived unless §4 identifies a test. A 200 can contain a failed operation. Body columns give success shapes or the transition to the Rust error body.

- **Envelope** has `stdout, stderr, return_code, success, timed_out, partial_results, execution_time, timestamp`. A returning tool may add fields shown below. Validation normally returns `{error}`. On the Rust path, malformed JSON, unbalanced quoting or disallowed shell syntax can additionally give 400, render or directory errors 500, and bodies above the router limit 413.
- **Pending** means 501 with `{error, success:false, not_implemented:true}`. **Denied** and **absent** mean 403 and 404 respectively with `{error, success:false}` in Rust. An axum method mismatch (405) has a different response from the JSON fallback. Flask's default 404/405 are normally HTML.
- **Auto** means renderer-covered, with the intentional execution differences in §8. The status columns for auto rows give normal and corpus branches. All Python tool handlers also catch exceptions as 500. HTTP A/B for these rows is pending. **Open** means a discrepancy to resolve before claiming parity.

### Registered tool routes and the unmatched MCP tool path

| Method | Path | Python HTTP | Rust HTTP today | Body shape | Disposition |
|---|---|---|---|---|---|
| POST | `/api/tools/amass` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/anew` | 200/400 | 200/400 | Envelope | Auto, shell template |
| POST | `/api/tools/angr` | 400/500 | 501 | `{error}` → pending | Intentional deferral |
| POST | `/api/tools/api_fuzzer` | 200/400/500 | 501 | `{success,fuzzing_type,result(s)}` → pending | Intentional deferral |
| POST | `/api/tools/api_schema_analyzer` | 200/400/500 | 501 | `{success,schema_analysis_results}` → pending | Intentional deferral |
| POST | `/api/tools/arjun` | 200/400/500 | 200/400/500 | Envelope | Auto |
| POST | `/api/tools/arp-scan` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/autorecon` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/binwalk` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/browser-agent` | 200/400/500 | 501 | Action result (e.g. screenshot, current URL or browser status) → pending | Intentional deferral |
| POST | `/api/tools/burpsuite-alternative` | 200/400/500 | 501 | `{target,scan_type,timestamp,success,…}` → pending | Intentional deferral |
| POST | `/api/tools/checkov` | 200 | 200 | Envelope | Auto |
| POST | `/api/tools/checksec` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/clair` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/cloudmapper` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/dalfox` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/dirb` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/dirsearch` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/dnsenum` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/docker-bench-security` | 200 | 200 | Envelope + `output_file` | Auto |
| POST | `/api/tools/dotdotpwn` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/enum4linux` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/enum4linux-ng` | 200/400/500 | 501 | Envelope → pending | Intentional deferral |
| POST | `/api/tools/exiftool` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/falco` | 200 | 200 | Envelope | Auto, timeout wrapper preserved |
| POST | `/api/tools/feroxbuster` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/ffuf` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/fierce` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/foremost` | 200/400/500 | 200/400/500 | Envelope + `output_directory` | Auto |
| POST | `/api/tools/gau` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/gdb` | 200/400/500 | 501 | Envelope → pending | Intentional deferral |
| POST | `/api/tools/gdb-peda` | 200/400/500 | 501 | Envelope → pending | Intentional deferral |
| POST | `/api/tools/ghidra` | 400/500 | 400/200 | `{error}` → envelope after validation | Bug-fix, valid binary parameter |
| POST | `/api/tools/gobuster` | 200/400 | 200/400 | Envelope + `recovery_info` when requested | Intentional single attempt |
| POST | `/api/tools/graphql_scanner` | 200/400/500 | 501 | `{success,graphql_scan_results}` → pending | Intentional deferral |
| POST | `/api/tools/hakrawler` | 200/400 | 200/400 | Envelope | Auto, shell template |
| POST | `/api/tools/hashcat` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/hashpump` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/http-framework` | 200/400/500 | 501 | Action result (request, history, rules or scope) → pending | Intentional deferral |
| POST | `/api/tools/httpx` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/hydra` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/jaeles` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/john` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/jwt_analyzer` | 200/400/500 | 501 | `{success,jwt_analysis_results}` → pending | Intentional deferral |
| POST | `/api/tools/katana` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/kube-bench` | 200 | 200 | Envelope | Auto |
| POST | `/api/tools/kube-hunter` | 200 | 200 | Envelope | Auto |
| POST | `/api/tools/libc-database` | 200/400 | 200/400 | Envelope | Auto, shell template |
| POST | `/api/tools/masscan` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/metasploit` | 200/400/500 | 501 | Envelope → pending | Intentional deferral |
| POST | `/api/tools/msfvenom` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/nbtscan` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/netexec` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/nikto` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/nmap` | 200/400 | 200/400 | Envelope + `recovery_info` when requested | Intentional single attempt |
| POST | `/api/tools/nmap-advanced` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/nuclei` | 200/400 | 200/400 | Envelope + `recovery_info` when requested | Intentional single attempt |
| POST | `/api/tools/objdump` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/one-gadget` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/pacu` | 200/500 | 501 | Envelope → pending | Intentional deferral |
| POST | `/api/tools/paramspider` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/prowler` | 200/500 | 200/500 | Envelope + `output_directory` | Auto |
| POST | `/api/tools/pwninit` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/pwntools` | 200/400/500 | 501 | Envelope → pending | Intentional deferral |
| POST | `/api/tools/qsreplace` | 200/400 | 200/400 | Envelope | Auto, shell template |
| POST | `/api/tools/radare2` | 200/400/500 | 501 | Envelope → pending | Intentional deferral |
| POST | `/api/tools/responder` | 200/400 | 200/400 | Envelope | Auto, timeout wrapper preserved |
| POST | `/api/tools/ropgadget` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/ropper` | 200/400/500 | 200/400/500 | Envelope | Auto |
| POST | `/api/tools/rpcclient` | 200/400/500 | 200/400/500 | Envelope | Auto, shell template |
| POST | `/api/tools/rustscan` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/scout-suite` | 200/500 | 200/500 | Envelope + `report_directory` | Auto |
| POST | `/api/tools/smbmap` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/sqlmap` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/steghide` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/strings` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/subfinder` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/terrascan` | 200 | 200 | Envelope | Auto |
| POST | `/api/tools/trivy` | 200/400 | 200/400 | Envelope + `output_file` if truthy | Auto |
| POST | `/api/tools/uro` | 200/400 | 200/400 | Envelope | Auto, shell template |
| POST | `/api/tools/volatility` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/volatility3` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/wafw00f` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/waybackurls` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/wfuzz` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/wpscan` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/x8` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/xsser` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/xxd` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/zap` | 200/400 | 200/400 | Envelope | Auto |
| POST | `/api/tools/burpsuite` | 404 | 404 | Flask missing route → absent | Existing wrapper defect preserved |

### System routes used by the Python MCP

| Method | Path | Python HTTP | Rust HTTP today | Body shape | Disposition |
|---|---|---|---|---|---|
| GET | `/health` | 200 | 200 | `{status,message,version,tools_status,all_essential_tools_available,total_tools_available,total_tools_count,category_stats,cache_stats,telemetry,uptime}` | Intentional version and probe accounting |
| POST | `/api/command` | 200/400/500 | 403 default, 200/400 enabled | Envelope or denied | Intentional opt-in |
| POST | `/api/python/install` | 200/400/500 | 403 | `{success,message,env_name}` → denied | Intentional removal |
| POST | `/api/python/execute` | 200/400/500 | 403 | Envelope with `env_name,script_filename` → denied | Intentional removal |
| POST | `/api/files/create` | 200/400/500 | 200/400 | `{success,path,size}` or file error | Bug-fix, path confinement |
| POST | `/api/files/modify` | 200/400/500 | 200/400 | `{success,path}` or file error | Bug-fix, path confinement |
| DELETE | `/api/files/delete` | 200/400/500 | 200/400 | `{success}` or file error | Direct HTTP method preserved, path checks added |
| POST | `/api/files/delete` | 405 | 200/400 | Method error → delete result | Bug-fix for MCP, owner gate |
| GET | `/api/files/list` | 200/500 | 200 | `{success,files:[{name,type,size,modified}]}` or file error | Bug-fix, path confinement |
| POST | `/api/payloads/generate` | 200/400/500 | 200/400 | Create result + `payload_info:{type,size,pattern}` | Size limit retained, §8 details |
| GET | `/api/cache/stats` | 200 | 200 | `{size,max_size,hit_rate,hits,misses,evictions}` | Same shape, cache gaps in §4 |
| POST | `/api/cache/clear` | 200 | 200 | `{success,message}` | Same, resets entries and counters |
| GET | `/api/telemetry` | 200 | 200 | `{uptime_seconds,commands_executed,success_rate,average_execution_time,system_metrics}` | Intentional collector/sample differences |
| GET | `/api/processes/list` | 200 empty, 500 active/stale | 200 | `{success,active_processes,total_count}` | Bug-fix, serializable entries and cleanup |
| GET | `/api/processes/status/{pid}` | 500 registered, 404 absent | 200/404 | `{success,process}` or `{success:false,error}` | Bug-fix, serializable entry |
| GET | `/api/processes/dashboard` | 200/500 | 200 | `{timestamp,total_processes,processes,system_load}` | Intentional field removals, empty progress bar |
| POST | `/api/processes/terminate/{pid}` | 200/404/500 | 200/404 | `{success,message}` or `{success:false,error}` | Group signals, see §4 |
| POST | `/api/processes/pause/{pid}` | 200/404/500 | 200/404 | `{success,message}` or `{success:false,error}` | Group signals, see §4 |
| POST | `/api/processes/resume/{pid}` | 200/404/500 | 200/404 | `{success,message}` or `{success:false,error}` | Group signals, see §4 |
| GET | `/api/error-handling/statistics` | 200/500 | 200 | `{success,statistics,timestamp}` | Intentional static `statistics:{total_errors:0}` |
| POST | `/api/error-handling/test-recovery` | 200/500 | 501 | `{success,recovery_strategy,error_classification,alternative_tools,timestamp}` → pending | Intentional recovery cut, MCP calls this path |

### Five deferred families used by the MCP

All 23 routes return a pending body in Rust. The Python column lists handler branches. The body column names the main Python result fields in addition to `success` and `timestamp`.

| Method | Path | Python HTTP | Rust HTTP today | Body shape | Disposition |
|---|---|---|---|---|---|
| POST | `/api/visual/vulnerability-card` | 200/400/500 | 501 | `vulnerability_card` → pending | Intentional deferral |
| POST | `/api/visual/summary-report` | 200/400/500 | 501 | `summary_report` → pending | Intentional deferral |
| POST | `/api/visual/tool-output` | 200/400/500 | 501 | `formatted_output` → pending | Intentional deferral |
| POST | `/api/intelligence/analyze-target` | 200/400/500 | 501 | `target_profile` → pending | Intentional deferral |
| POST | `/api/intelligence/select-tools` | 200/400/500 | 501 | `target,objective,target_profile,selected_tools,tool_count` → pending | Intentional deferral |
| POST | `/api/intelligence/optimize-parameters` | 200/400/500 | 501 | `target,tool,context,target_profile,optimized_parameters` → pending | Intentional deferral |
| POST | `/api/intelligence/create-attack-chain` | 200/400/500 | 501 | `target,objective,target_profile,attack_chain` → pending | Intentional deferral |
| POST | `/api/intelligence/smart-scan` | 200/400/500 | 501 | `scan_results` → pending | Intentional deferral |
| POST | `/api/intelligence/technology-detection` | 200/400/500 | 501 | `target,detected_technologies,cms_type,technology_recommendations,target_profile` → pending | Intentional deferral |
| POST | `/api/bugbounty/reconnaissance-workflow` | 200/400/500 | 501 | `workflow` → pending | Intentional deferral |
| POST | `/api/bugbounty/vulnerability-hunting-workflow` | 200/400/500 | 501 | `workflow` → pending | Intentional deferral |
| POST | `/api/bugbounty/business-logic-workflow` | 200/400/500 | 501 | `workflow` → pending | Intentional deferral |
| POST | `/api/bugbounty/osint-workflow` | 200/400/500 | 501 | `workflow` → pending | Intentional deferral |
| POST | `/api/bugbounty/file-upload-testing` | 200/400/500 | 501 | `workflow` → pending | Intentional deferral |
| POST | `/api/bugbounty/comprehensive-assessment` | 200/400/500 | 501 | `assessment` → pending | Intentional deferral |
| POST | `/api/ai/generate_payload` | 200/500 | 501 | `ai_payload_generation` → pending | Intentional deferral |
| POST | `/api/ai/test_payload` | 200/400/500 | 501 | `test_result,ai_analysis` → pending | Intentional deferral |
| POST | `/api/vuln-intel/cve-monitor` | 200/500 | 501 | `cve_monitoring,exploitability_analysis` → pending | Intentional deferral |
| POST | `/api/vuln-intel/exploit-generate` | 200/400/500 | 501 | `cve_analysis,exploit_generation,existing_exploits,target_info` → pending | Intentional deferral |
| POST | `/api/vuln-intel/attack-chains` | 200/400/500 | 501 | `attack_chain_discovery,parameters` → pending | Intentional deferral |
| POST | `/api/vuln-intel/threat-feeds` | 200/400/500 | 501 | `threat_intelligence` → pending | Intentional deferral |
| POST | `/api/vuln-intel/zero-day-research` | 200/400/500 | 501 | `zero_day_research,disclaimer` → pending | Intentional deferral |
| POST | `/api/ai/advanced-payload-generation` | 200/400/500 | 501 | `advanced_payload_generation,disclaimer` → pending | Intentional deferral |

### Legacy routes the MCP never calls

The intended disposition for these 7 CTF, 11 process-pool and 5 error-handling paths is **404**. The singular `/api/process/` pool and plural `/api/processes/` registry are distinct APIs. Python fields below accompany `success` and `timestamp` on the success path. The standard Rust fallback returns the absent body.

| Method | Path | Python HTTP | Rust HTTP today | Body shape | Disposition |
|---|---|---|---|---|---|
| POST | `/api/ctf/create-challenge-workflow` | 200/400/500 | 404 | `workflow,challenge` → absent | Intentional 404 |
| POST | `/api/ctf/auto-solve-challenge` | 200/400/500 | 404 | `solve_result,challenge` → absent | Intentional 404 |
| POST | `/api/ctf/team-strategy` | 200/400/500 | 404 | `strategy,challenges_count,team_size` → absent | Intentional 404 |
| POST | `/api/ctf/suggest-tools` | 200/400/500 | 404 | `suggested_tools,category_tools,tool_commands,category` → absent | Intentional 404 |
| POST | `/api/ctf/cryptography-solver` | 200/400/500 | 404 | `analysis` → absent | Intentional 404 |
| POST | `/api/ctf/forensics-analyzer` | 200/400/500 | 404 | `analysis` → absent | Intentional 404 |
| POST | `/api/ctf/binary-analyzer` | 200/400/500 | 404 | `analysis` → absent | Intentional 404 |
| POST | `/api/process/execute-async` | 200/400/500 | 404 | `task_id,command,status` → absent | Intentional 404 |
| GET | `/api/process/get-task-result/{task_id}` | 200/404/500 | 404 | `task_id,result` → absent | Intentional 404 |
| GET | `/api/process/pool-stats` | 200/500 | 404 | `stats` → absent | Intentional 404 |
| GET | `/api/process/cache-stats` | 200/500 | 404 | `cache_stats` → absent | Intentional 404 |
| POST | `/api/process/clear-cache` | 200/500 | 404 | `message` → absent | Intentional 404 |
| GET | `/api/process/resource-usage` | 200/500 | 404 | `current_usage,usage_trends` → absent | Intentional 404 |
| GET | `/api/process/performance-dashboard` | 200/500 | 404 | `dashboard` → absent | Intentional 404 |
| POST | `/api/process/terminate-gracefully/{pid}` | 200/400/500 | 404 | `message,pid` → absent | Intentional 404 |
| POST | `/api/process/auto-scaling` | 200/500 | 404 | `auto_scaling_enabled,resource_thresholds` → absent | Intentional 404 |
| POST | `/api/process/scale-pool` | 200/400/500 | 404 | `message,previous_workers,current_workers` → absent | Intentional 404 |
| GET | `/api/process/health-check` | 200/500 | 404 | `health_report` → absent | Intentional 404 |
| GET | `/api/error-handling/fallback-chains` | 200/500 | 405 | `operation,fallback_chain,is_critical (or available_operations,critical_operations)` → method error | Open, intended 404 |
| POST | `/api/error-handling/execute-with-recovery` | 200/400/500 | 501 | `result` → pending | Open, intended 404 |
| POST | `/api/error-handling/classify-error` | 200/400/500 | 501 | `error_type,recovery_strategies` → pending | Open, intended 404 |
| POST | `/api/error-handling/parameter-adjustments` | 200/400/500 | 501 | `tool_name,error_type,original_params,adjusted_params` → pending | Open, intended 404 |
| GET | `/api/error-handling/alternative-tools` | 200/400/500 | 405 | `tool_name,alternatives,has_alternatives` → method error | Open, intended 404 |

## 8. Divergence ledger

**Phase 1 capability impact.** The review attributes **49 of 150 MCP names** to three cuts. The original Python wrapper names remain advertised. Its HTTP client converts non-2xx to `{success:false,error:"Request failed: …"}`. A direct HTTP client sees the actual status and body in §7.

| Affected names | Cause | Compatibility path |
|---:|---|---|
| 27 | Five deferred families, 23 server routes (3 visual, 6 intelligence, 5 vuln-intel, 3 AI, 6 bugbounty). Some wrappers compose multiple calls. | Keep affected callers on the legacy implementation pending the owner decision. |
| 19 | Fifteen manual routes return 501. Five wrappers share `http-framework`, which accounts for the four extra names. | Verify the phase 2 batch individually. The other six routes need phase 3 dispositions. |
| 3 | `execute_command` is disabled by default. `execute_python_script` and `install_python_package` have no Rust implementation. All three default to HTTP 403. | The existing `--allow-shell` option applies only to the first. There is no Python-endpoint flag. |

The review also reports 95 served and five with no HTTP call in its wrapper census. `burpsuite_scan` is a pre-existing 404, outside the 49 new cuts. These are inventory classifications. There is additional degradation in the current router. `test_error_recovery` calls another 501, `error_handling_statistics` returns reduced data, composed wrappers can depend on other wrappers, and installed binaries vary by host. Keep those distinctions when recounting after phase 2.

| Behavior change | Reason and observable effect | Restoring legacy behavior or adapting the caller |
|---|---|---|
| Listener and authentication | Loopback is the default boundary. The MCP sends no Authorization header. Rust has no token middleware or `HEXSTRIKE_TOKEN` setting. | Host selection remains configurable via `--host` or `HEXSTRIKE_HOST`. Local MCP can keep its existing URL and headers. |
| Raw command and Python routes | These are capability cuts. They leave the six shell-capable templates and existing tool argument forwarding in place. | See the three-name row above. The owner decides whether the removed Python capabilities are required. |
| Manual routes and five deferred families | Explicit pending JSON distinguishes unavailable capabilities from unknown endpoints. Family wildcards also catch other POST suffixes. | Use the verified legacy service during the transition. Retained routes need fixtures before switching. |
| Unused CTF, pool and error-handling endpoints | These have no MCP caller. Their intended Rust result is 404. For the five error-handling paths, the wildcard currently produces 501 for POST and 405 for GET. | Direct HTTP consumers need the legacy service. Correct the five statuses before treating them as intentional 404s. |
| No-shell parsing | On 69 auto routes Rust passes argv directly. Unquoted shell syntax, including leading `~`, glob `*` and `$VAR`, can yield 400. Quoting makes supported characters literal. There is no expansion. Six templates are shell-capable: `anew`, `hakrawler`, `libc-database`, `qsreplace`, `rpcclient`, `uro`. | Supply the concrete path or value. No route-wide switch restores expansion. |
| Validation | Explicit Flask-style parameter guards retain their 400 bodies. Rust treats an empty body as an empty object and rejects malformed JSON with 400. JSON `null` is handled through field lookup/defaults where Python can raise. Interpreter errors retain HTTP 500 on purpose. Exception messages can differ. | Send a JSON object and use the route's validation contract. No traceback-compatibility option. |
| Missing program | A failed direct executable lookup gives HTTP 200, rc 127, `success:false` and `sh: X: command not found\n`. Rust adds `error_code:"tool_unavailable"` and `tool`. A process that fails to spawn after lookup follows the rc −1 path. | Existing consumers can ignore the extra fields. A shell-internal lookup failure need not carry the Rust-only fields. |
| Child I/O and logging | Rust closes stdin, decodes captured bytes lossily and drains both streams concurrently. Above 1 MiB per stream it retains head/tail and adds `output_truncated:true`. The executor has a one-second drain grace and omits per-line logging. | For full historical output use the legacy implementation. The cap is a build-time constant. The mid-size data loss in §4 is a bug. |
| Timeout and process controls | Default 300 s. The timeout clock stops when the deadline expires. Timeout uses group TERM, then conditional group KILL after five seconds. Manual termination uses a one-second grace. Pause/resume use group STOP/CONT. Partial timeout output still gives rc −1, `success:true` and `partial_results:true`, while telemetry counts a failure. Rust excludes it from the success cache. | No leader-only signal option. Consumers can keep partial output and check `timed_out`. Python can cache partial timeout results through its envelope success flag. |
| Ghidra | Missing binary parameter stays 400. Otherwise the upstream keyword crash is replaced by the ordinary execution path. Numeric `analysis_timeout` is clamped to 1–3,600 s. A missing executable can still give a failed 200 envelope. | No crash-compatibility mode. |
| Recovery | Python can make up to three attempts on `nmap`, `gobuster` and `nuclei` with changed commands and 5–60 s backoff. Its failure branches include an augmented envelope, degraded result, escalated error, or bare `{success,error,recovery_info}` without stdout. Rust executes once and keeps the envelope. When requested, `attempts_made:1`, `recovery_applied:false`. Success has empty history, failure has one abort record and `final_action:"operation_aborted"`. Statistics are static and test-recovery is 501. | No automatic-recovery toggle in Rust. Legacy recovery requires the Python implementation. |
| Cached recovery metadata | Python mutates its cached result dictionary when a recovery wrapper adds metadata. Rust caches the underlying value and adds route-specific fields after retrieval, so a plain replay can lack stale `recovery_info`. | Key caller logic on the requested operation. Compare both call orders in the A/B harness. |
| File operations and payloads | Deny the demonstrated out-of-base path with a file error inside HTTP 200. Rust accepts POST as well as DELETE for deletion. The router limit is 101 MiB and the create/payload data limit is 100 MiB. Random data has a different generator. An empty buffer pattern gives 400. | Use relative paths inside the file base and DELETE for compatibility with both servers. Compare random length/alphabet and metadata. Byte equality applies to deterministic fixtures. No option restores directory escape. |
| Process responses | List/status expose serializable metadata and clean up after timeout. Dashboard drops `visual_dashboard` and `system_load.active_connections`. Every active entry includes `progress_bar:""` for the MCP at `hexstrike_mcp.py:3963`. Output/progress display is abbreviated. The registry reports empty last output and zero bytes processed. | Read structured fields for status. The full visual dashboard remains a Python feature. |
| Health and telemetry | Version is 6.1.0 versus Python's 6.0.0. Rust checks executable files on PATH directly, so a health call does not populate the command cache or record `which` executions. CPU sampling uses 250 ms versus Python's one second. The inspected Rust collector parses `netstat -ib` on macOS and reports drop counters as zero when a counter map is available. | Compare inventory under the same PATH and compare metric types/units. Use Python for historical probe accounting. The proposed `sysinfo::Networks` change is not in this tree. |
| Unknown routes and method errors | The absent Burp endpoint remains 404. The Rust unknown-tool/fallback body is JSON. Flask typically sends its framework error page. Method-specific 405s follow the router. | MCP already translates HTTP errors. Direct clients should check status before parsing. |

The review-marked fixes for wrapper argv order (`falco`, `responder`), the body limit, dashboard `progress_bar`, recovery flag, timeout accounting and clamp, and SIGTERM shutdown are in the inspected source. Cache expiry and cross-route sharing, intermediate output loss and the error-handling wildcard are open gaps, outside the intentional allowances.

## 9. Open questions for the owner

1. Should the 23 routes behind 27 MCP tools (visual, intelligence including `smart-scan`, vuln-intel, AI, bugbounty) be ported or dropped for good?
2. Do you use the in-process routes today: `browser-agent` (Selenium), `http-framework` (mitmproxy, five MCP tools) and `burpsuite-alternative`?
3. Do you use `execute_command`, `execute_python_script` and `install_python_package` from the agent? If yes, keep them behind the loopback bind. If no, delete them and record the loss.
4. Do you want a Rust MCP before Python is retired, given it is a second 150-tool rewrite with unverified rmcp blockers?
5. `delete_file` is 405 on Python today. Keep it broken for parity, or accept POST as a bug-fix? The port accepts POST.
6. Will you follow upstream `0x4m4/hexstrike-ai` after the port? Yes means keeping the extractor and the Python source in the repository. No means deleting both and calling it a rewrite.
