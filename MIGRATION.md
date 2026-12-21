# Migration plan

Rust fork of [0x4m4/hexstrike-ai](https://github.com/0x4m4/hexstrike-ai), commit `d689933`. The HTTP server moved from Flask to axum. `hexstrike_mcp.py` stays in Python. It still calls the server over HTTP. That client is simpler to keep than to rewrite, and agents already launch it.

The reason is practical. The Python server hung in use. The process stopped answering and did not recover. This binary replaces that process. It is not a second product.

## What is ported

| Piece | Status |
|---|---|
| 78 of 90 `/api/tools/*` routes | They run. 75 come from `tools/tools.json`, compiled from the Python handlers by `tools/extract_tools.py`. `graphql_scanner`, `jwt_analyzer` and `api_schema_analyzer` are written in Rust because each one runs several commands and reads their output, and a generated route runs one. Their answers are pinned to the Python handlers by 18 captured responses. |
| 12 tool routes | 501. They write a temp script, build a list, or run in-process: angr, api_fuzzer, browser-agent, burpsuite-alternative, enum4linux-ng, gdb, gdb-peda, http-framework, metasploit, pacu, pwntools, radare2. |
| `/api/ctf/*`, `/api/process/*`, `/api/error-handling/*`, `/api/visual/*`, `/api/intelligence/*`, `/api/bugbounty/*` | Partly ported. 23 routes are written in Rust because their logic lives inside the process, and each one is pinned to its Python handler by responses captured from the real Python server. The routes of these families that are not ported yet answer 501, as do all of `/api/ai/*` and `/api/vuln-intel/*`. The parity table has every route. |
| `/api/python/*` | 403. Arbitrary Python execution was not ported. |
| `/api/command` | 403 unless `--allow-shell`. |
| `/api/files/*`, `/api/payloads/generate`, `/health`, processes, cache, telemetry | Ported. `/api/files/delete` accepts DELETE and POST, because the MCP posts and Flask answered 405. |
| `POST /api/error-handling/test-recovery` | 501. The MCP calls it. It is not reimplemented. |
| MCP client | The Python one. Same tool names, paths, and bodies. It gained `--lazy` and `--health-timeout`. |

`GET /health` reports the crate version (`6.1.0`), not Python's 6.0.0.

## Parity table

Every route of `hexstrike_server.py` and what this binary answers for it today. The states come from the real router: `tests/parity.rs` sends one probe per route and classifies the answer. It fails when this section is out of date. Regenerate it with `HEXSTRIKE_WRITE_PARITY=1 cargo test --test parity`.

<!-- parity:start -->

156 routes. 116 ported, 37 501, 2 403: removed, 1 403: off without --allow-shell.

| Route | Methods | Handler | Python line | State |
|---|---|---|---|---|
| `/health` | GET | `health_check` | 9024 | ported |
| `/api/command` | POST | `generic_command` | 9138 | 403: off without --allow-shell |
| `/api/files/create` | POST | `create_file` | 9163 | ported |
| `/api/files/modify` | POST | `modify_file` | 9181 | ported |
| `/api/files/delete` | DELETE | `delete_file` | 9199 | ported |
| `/api/files/list` | GET | `list_files` | 9215 | ported |
| `/api/payloads/generate` | POST | `generate_payload` | 9227 | ported |
| `/api/cache/stats` | GET | `cache_stats` | 9269 | ported |
| `/api/cache/clear` | POST | `clear_cache` | 9274 | ported |
| `/api/telemetry` | GET | `get_telemetry` | 9283 | ported |
| `/api/processes/list` | GET | `list_processes` | 9292 | ported |
| `/api/processes/status/<int:pid>` | GET | `get_process_status` | 9318 | ported |
| `/api/processes/terminate/<int:pid>` | POST | `terminate_process` | 9349 | ported |
| `/api/processes/pause/<int:pid>` | POST | `pause_process` | 9371 | ported |
| `/api/processes/resume/<int:pid>` | POST | `resume_process` | 9393 | ported |
| `/api/processes/dashboard` | GET | `process_dashboard` | 9415 | ported |
| `/api/visual/vulnerability-card` | POST | `create_vulnerability_card` | 9468 | ported |
| `/api/visual/summary-report` | POST | `create_summary_report` | 9489 | ported |
| `/api/visual/tool-output` | POST | `format_tool_output` | 9511 | ported |
| `/api/intelligence/analyze-target` | POST | `analyze_target` | 9540 | ported |
| `/api/intelligence/select-tools` | POST | `select_optimal_tools` | 9567 | 501 |
| `/api/intelligence/optimize-parameters` | POST | `optimize_tool_parameters` | 9602 | 501 |
| `/api/intelligence/create-attack-chain` | POST | `create_attack_chain` | 9638 | 501 |
| `/api/intelligence/smart-scan` | POST | `intelligent_smart_scan` | 9673 | 501 |
| `/api/intelligence/technology-detection` | POST | `detect_technologies` | 10042 | ported |
| `/api/bugbounty/reconnaissance-workflow` | POST | `create_reconnaissance_workflow` | 10099 | 501 |
| `/api/bugbounty/vulnerability-hunting-workflow` | POST | `create_vulnerability_hunting_workflow` | 10137 | 501 |
| `/api/bugbounty/business-logic-workflow` | POST | `create_business_logic_workflow` | 10173 | ported |
| `/api/bugbounty/osint-workflow` | POST | `create_osint_workflow` | 10204 | ported |
| `/api/bugbounty/file-upload-testing` | POST | `create_file_upload_testing` | 10234 | 501 |
| `/api/bugbounty/comprehensive-assessment` | POST | `create_comprehensive_bugbounty_assessment` | 10265 | 501 |
| `/api/tools/nmap` | POST | `nmap` | 10328 | ported |
| `/api/tools/gobuster` | POST | `gobuster` | 10378 | ported |
| `/api/tools/nuclei` | POST | `nuclei` | 10430 | ported |
| `/api/tools/prowler` | POST | `prowler` | 10490 | ported |
| `/api/tools/trivy` | POST | `trivy` | 10534 | ported |
| `/api/tools/scout-suite` | POST | `scout_suite` | 10582 | ported |
| `/api/tools/cloudmapper` | POST | `cloudmapper` | 10622 | ported |
| `/api/tools/pacu` | POST | `pacu` | 10655 | 501 |
| `/api/tools/kube-hunter` | POST | `kube_hunter` | 10707 | ported |
| `/api/tools/kube-bench` | POST | `kube_bench` | 10751 | ported |
| `/api/tools/docker-bench-security` | POST | `docker_bench_security` | 10787 | ported |
| `/api/tools/clair` | POST | `clair` | 10820 | ported |
| `/api/tools/falco` | POST | `falco` | 10854 | ported |
| `/api/tools/checkov` | POST | `checkov` | 10887 | ported |
| `/api/tools/terrascan` | POST | `terrascan` | 10924 | ported |
| `/api/tools/dirb` | POST | `dirb` | 10958 | ported |
| `/api/tools/nikto` | POST | `nikto` | 10988 | ported |
| `/api/tools/sqlmap` | POST | `sqlmap` | 11017 | ported |
| `/api/tools/metasploit` | POST | `metasploit` | 11050 | 501 |
| `/api/tools/hydra` | POST | `hydra` | 11094 | ported |
| `/api/tools/john` | POST | `john` | 11146 | ported |
| `/api/tools/wpscan` | POST | `wpscan` | 11185 | ported |
| `/api/tools/enum4linux` | POST | `enum4linux` | 11214 | ported |
| `/api/tools/ffuf` | POST | `ffuf` | 11240 | ported |
| `/api/tools/netexec` | POST | `netexec` | 11283 | ported |
| `/api/tools/amass` | POST | `amass` | 11329 | ported |
| `/api/tools/hashcat` | POST | `hashcat` | 11364 | ported |
| `/api/tools/subfinder` | POST | `subfinder` | 11408 | ported |
| `/api/tools/smbmap` | POST | `smbmap` | 11445 | ported |
| `/api/tools/rustscan` | POST | `rustscan` | 11490 | ported |
| `/api/tools/masscan` | POST | `masscan` | 11526 | ported |
| `/api/tools/nmap-advanced` | POST | `nmap_advanced` | 11569 | ported |
| `/api/tools/autorecon` | POST | `autorecon` | 11624 | ported |
| `/api/tools/enum4linux-ng` | POST | `enum4linux_ng` | 11660 | 501 |
| `/api/tools/rpcclient` | POST | `rpcclient` | 11715 | ported |
| `/api/tools/nbtscan` | POST | `nbtscan` | 11759 | ported |
| `/api/tools/arp-scan` | POST | `arp_scan` | 11791 | ported |
| `/api/tools/responder` | POST | `responder` | 11828 | ported |
| `/api/tools/volatility` | POST | `volatility` | 11870 | ported |
| `/api/tools/msfvenom` | POST | `msfvenom` | 11912 | ported |
| `/api/tools/gdb` | POST | `gdb` | 11961 | 501 |
| `/api/tools/radare2` | POST | `radare2` | 12010 | 501 |
| `/api/tools/binwalk` | POST | `binwalk` | 12053 | ported |
| `/api/tools/ropgadget` | POST | `ropgadget` | 12088 | ported |
| `/api/tools/checksec` | POST | `checksec` | 12121 | ported |
| `/api/tools/xxd` | POST | `xxd` | 12146 | ported |
| `/api/tools/strings` | POST | `strings` | 12182 | ported |
| `/api/tools/objdump` | POST | `objdump` | 12214 | ported |
| `/api/tools/ghidra` | POST | `ghidra` | 12255 | ported |
| `/api/tools/pwntools` | POST | `pwntools` | 12295 | 501 |
| `/api/tools/one-gadget` | POST | `one_gadget` | 12370 | ported |
| `/api/tools/libc-database` | POST | `libc_database` | 12396 | ported |
| `/api/tools/gdb-peda` | POST | `gdb_peda` | 12437 | 501 |
| `/api/tools/angr` | POST | `angr` | 12499 | 501 |
| `/api/tools/ropper` | POST | `ropper` | 12590 | ported |
| `/api/tools/pwninit` | POST | `pwninit` | 12637 | ported |
| `/api/tools/feroxbuster` | POST | `feroxbuster` | 12678 | ported |
| `/api/tools/dotdotpwn` | POST | `dotdotpwn` | 12709 | ported |
| `/api/tools/xsser` | POST | `xsser` | 12741 | ported |
| `/api/tools/wfuzz` | POST | `wfuzz` | 12774 | ported |
| `/api/tools/dirsearch` | POST | `dirsearch` | 12808 | ported |
| `/api/tools/katana` | POST | `katana` | 12840 | ported |
| `/api/tools/gau` | POST | `gau` | 12878 | ported |
| `/api/tools/waybackurls` | POST | `waybackurls` | 12915 | ported |
| `/api/tools/arjun` | POST | `arjun` | 12948 | ported |
| `/api/tools/paramspider` | POST | `paramspider` | 12987 | ported |
| `/api/tools/x8` | POST | `x8` | 13021 | ported |
| `/api/tools/jaeles` | POST | `jaeles` | 13056 | ported |
| `/api/tools/dalfox` | POST | `dalfox` | 13091 | ported |
| `/api/tools/httpx` | POST | `httpx` | 13136 | ported |
| `/api/tools/anew` | POST | `anew` | 13186 | ported |
| `/api/tools/qsreplace` | POST | `qsreplace` | 13215 | ported |
| `/api/tools/uro` | POST | `uro` | 13241 | ported |
| `/api/tools/http-framework` | POST | `http_framework_endpoint` | 14040 | 501 |
| `/api/tools/browser-agent` | POST | `browser_agent_endpoint` | 14136 | 501 |
| `/api/tools/burpsuite-alternative` | POST | `burpsuite_alternative` | 14225 | 501 |
| `/api/tools/zap` | POST | `zap` | 14319 | ported |
| `/api/tools/wafw00f` | POST | `wafw00f` | 14369 | ported |
| `/api/tools/fierce` | POST | `fierce` | 14398 | ported |
| `/api/tools/dnsenum` | POST | `dnsenum` | 14431 | ported |
| `/api/python/install` | POST | `install_python_package` | 14469 | 403: removed |
| `/api/python/execute` | POST | `execute_python_script` | 14499 | 403: removed |
| `/api/ai/generate_payload` | POST | `ai_generate_payload` | 14750 | 501 |
| `/api/ai/test_payload` | POST | `ai_test_payload` | 14780 | 501 |
| `/api/tools/api_fuzzer` | POST | `api_fuzzer` | 14842 | 501 |
| `/api/tools/graphql_scanner` | POST | `graphql_scanner` | 14899 | ported |
| `/api/tools/jwt_analyzer` | POST | `jwt_analyzer` | 15006 | ported |
| `/api/tools/api_schema_analyzer` | POST | `api_schema_analyzer` | 15124 | ported |
| `/api/tools/volatility3` | POST | `volatility3` | 15236 | ported |
| `/api/tools/foremost` | POST | `foremost` | 15276 | ported |
| `/api/tools/steghide` | POST | `steghide` | 15316 | ported |
| `/api/tools/exiftool` | POST | `exiftool` | 15365 | ported |
| `/api/tools/hashpump` | POST | `hashpump` | 15404 | ported |
| `/api/tools/hakrawler` | POST | `hakrawler` | 15440 | ported |
| `/api/vuln-intel/cve-monitor` | POST | `cve_monitor` | 15497 | 501 |
| `/api/vuln-intel/exploit-generate` | POST | `exploit_generate` | 15551 | 501 |
| `/api/vuln-intel/attack-chains` | POST | `discover_attack_chains` | 15624 | 501 |
| `/api/vuln-intel/threat-feeds` | POST | `threat_intelligence_feeds` | 15701 | 501 |
| `/api/vuln-intel/zero-day-research` | POST | `zero_day_research` | 15836 | 501 |
| `/api/ai/advanced-payload-generation` | POST | `advanced_payload_generation` | 15975 | 501 |
| `/api/ctf/create-challenge-workflow` | POST | `create_ctf_challenge_workflow` | 16117 | ported |
| `/api/ctf/auto-solve-challenge` | POST | `auto_solve_ctf_challenge` | 16157 | ported |
| `/api/ctf/team-strategy` | POST | `create_ctf_team_strategy` | 16197 | ported |
| `/api/ctf/suggest-tools` | POST | `suggest_ctf_tools` | 16237 | 501 |
| `/api/ctf/cryptography-solver` | POST | `ctf_cryptography_solver` | 16274 | ported |
| `/api/ctf/forensics-analyzer` | POST | `ctf_forensics_analyzer` | 16372 | ported |
| `/api/ctf/binary-analyzer` | POST | `ctf_binary_analyzer` | 16515 | 501 |
| `/api/process/execute-async` | POST | `execute_command_async` | 16695 | 501 |
| `/api/process/get-task-result/<task_id>` | GET | `get_async_task_result` | 16722 | 501 |
| `/api/process/pool-stats` | GET | `get_process_pool_stats` | 16743 | ported |
| `/api/process/cache-stats` | GET | `get_cache_stats` | 16760 | ported |
| `/api/process/clear-cache` | POST | `clear_process_cache` | 16777 | ported |
| `/api/process/resource-usage` | GET | `get_resource_usage` | 16794 | ported |
| `/api/process/performance-dashboard` | GET | `get_performance_dashboard` | 16813 | ported |
| `/api/process/terminate-gracefully/<int:pid>` | POST | `terminate_process_gracefully` | 16846 | ported |
| `/api/process/auto-scaling` | POST | `configure_auto_scaling` | 16875 | ported |
| `/api/process/scale-pool` | POST | `manual_scale_pool` | 16901 | ported |
| `/api/process/health-check` | GET | `process_health_check` | 16945 | ported |
| `/api/error-handling/statistics` | GET | `get_error_statistics` | 17045 | ported |
| `/api/error-handling/test-recovery` | POST | `test_error_recovery` | 17059 | 501 |
| `/api/error-handling/fallback-chains` | GET | `get_fallback_chains` | 17105 | 501 |
| `/api/error-handling/execute-with-recovery` | POST | `execute_with_recovery_endpoint` | 17133 | 501 |
| `/api/error-handling/classify-error` | POST | `classify_error_endpoint` | 17166 | ported |
| `/api/error-handling/parameter-adjustments` | POST | `get_parameter_adjustments` | 17198 | 501 |
| `/api/error-handling/alternative-tools` | GET | `get_alternative_tools` | 17231 | 501 |

<!-- parity:end -->

## How it was checked

- In-process routes are pinned by responses captured from the real Python server with `tools/capture.py`: a private server on a free loopback port, echo stubs on PATH, the network blocked. 192 responses, from the empty body to each error branch. `tests/inspect.rs`, `tests/visual.rs`, `tests/intel.rs`, `tests/ctf.rs`, `tests/errors.rs`, `tests/proc.rs` and `tests/bugbounty.rs` replay them against the Rust handlers, and all match.
- 1,844 vectors from the 75 handlers, generated and checked against the original Python functions. They include unicode, negatives, large integers, bools, and floats.
- The same 1,844 requests against a real Python server and against this binary, with stubs that print their arguments: 1,762 identical envelopes and 0 unclassified differences. The other 85 are broken quoting (Python runs them, Rust answers 400), the upstream ghidra `timeout=` bug, the text of a 500, and a stale `recovery_info` that Python keeps in its cache.
- Unit, HTTP contract, behaviour, file-confinement, golden, and property tests. The last full run passed.

On the same machine, 600 calls to a stub: Python 7,250 ms and 100.7 MB, Rust 2,519 ms and 14.7 MB. Startup until `/health` was 2,253 ms against 321 ms. Idle RSS was 40.5 MB against 8.2 MB. The release binary is 2.7 MB. The Python virtualenv was 128 MB. That measures the server with fake tools, not a real pentest.

## Divergence ledger

Every place this binary does not answer what `hexstrike_server.py` answers. Whatever is not in this table is meant to match the Python route for route. "Proof" names the test that pins the behaviour. Rows marked "open" are work in progress, not a finished decision.

| # | Where | Python | Rust | Why | Proof |
|---|---|---|---|---|---|
| 1 | Bind address | Listens on every interface. | Listens on `127.0.0.1`. The container uses `0.0.0.0` because the port mapping is what limits access. | An exec server on the LAN is one typo away. | `config::tests::defaults_bind_to_loopback_without_shell` |
| 2 | Token | None. | A non-loopback bind needs a token. When a token is set, every route except `/health` needs `Authorization: Bearer` and answers 401, compared in constant time. With no token, loopback stays open, because `hexstrike_mcp.py` sends no header. The token is a shared secret, not user accounts. | Upstream PRs 292 and 289. | `remote_host_requires_token`, contract `a_token_is_checked_on_every_request_except_health` |
| 3 | Command timeout | Signals the leader only. | SIGTERM to the process group, then SIGKILL if the leader does not die. If the leader dies at once, the grace period is not waited out. | A child could outlive the request. | executor `timeout_kills_the_whole_group_and_stops_the_clock`, `manual_termination_kills_term_resistant_descendants` |
| 4 | Output size | Appends without a limit. | Each stream keeps a 512 KiB head and a 512 KiB tail and sets `output_truncated`. | One scan could exhaust memory. | executor `huge_output_is_capped`, behaviour `output_above_the_cap_is_marked_truncated_in_the_envelope` |
| 5 | Logging | A per-line log that grew to gigabytes. | No log file. | Not part of the API contract. | none |
| 6 | Recovery | `execute_command_with_recovery` makes up to 3 attempts. When a command fails it classifies the stderr, adjusts the parameters or waits, and reports `recovery_applied` with a history. | Runs once and returns `recovery_info` with one attempt. | Open. The error-handling subsystem is being ported. | behaviour `recovery_metadata_matches_on_success_and_failure` |
| 7 | Body that is not a JSON object | Crashes with `AttributeError` and a 500. | 400. | A client error is not a server error. | behaviour `invalid_json_and_missing_required_keys_answer_400_and_500` |
| 8 | Body `Content-Type` | `request.json` raises inside the handler's `try`, which answers 500 with the 415 text. | 415 when a body is present and the type is not `application/json`. | Same refusal with an honest status. Without it a web page could POST `text/plain` to the local server and run tools. | contract `a_body_that_is_not_json_is_refused_like_flask_did` |
| 9 | Payload `size` that is not an integer | A 500. | 400. | A client error. | contract `files_and_payloads_stay_inside_their_directory_and_match_python` |
| 10 | Shell syntax in a tool parameter | The command string goes to `sh -c`, so `;`, `$()` or broken quotes run. | Routes not marked `shell` are split into an argument vector. Shell syntax answers 400. | Command injection through a parameter. | tokenizer `unquoted_shell_syntax_is_rejected`, `broken_quotes_are_errors`, property `unquoted_shell_syntax_never_ends_up_in_the_argument_vector` |
| 11 | The six formerly `sh -c` routes (`anew`, `hakrawler`, `libc-database`, `qsreplace`, `rpcclient`, `uro`) | Built `echo '{var}' \| ...` and ran them via `sh -c`, allowing balanced single-quote injection. | Executed directly via `Command::new` / `Spawn::exec` with stdin piped from Rust (`Stdio::piped()`). `libc-database` picks `/opt/libc-database` or `$HOME/libc-database` in Rust and sets `current_dir`. `additional_args` is tokenized into argv (shell syntax and unbalanced quotes return 400). No tool route invokes `/bin/sh -c`; only the opt-in `/api/command` shell route does. | Eliminates command injection without needing `--allow-shell`. | `tests/direct_tools.rs` |
| 12 | `httpx` target | `httpx -l <target>`. | `httpx -u <target>` unless the target is an existing file. | ProjectDiscovery reads a host list from `-l` and one target from `-u`. | `per_route_timeouts_are_clamped_to_one_second_and_one_hour` |
| 13 | Server timeout | 300 s for every command. | `--timeout` or `HEXSTRIKE_COMMAND_TIMEOUT`, 1 to 3600 s, default 300. A route can still ask for its own timeout in `tools.json`. | A long nuclei run should not die at five minutes. | `command_timeout_comes_from_the_flag_and_is_clamped` |
| 14 | `/api/files/delete` | DELETE only. Flask answers 405 to the POST the MCP client sends. | DELETE and POST. | The client already posts. | contract `files_and_payloads_stay_inside_their_directory_and_match_python` |
| 15 | `/health` | `version` 6.0.0. | `version` 6.1.0, plus the additive `missing_essential_tools` and `tools_resolved`. `nxc` also finds `crackmapexec`, and a Python `httpx` script does not count. | Crate version, and upstream PRs 269 and 301. | contract `health_reports_the_values_the_mcp_reads` |
| 16 | `/api/command` | Always on. | 403 unless the process starts with `--allow-shell`. | Shell execution by design, off by default. | contract `command_route_is_opt_in_and_honours_use_cache` |
| 17 | `/api/python/*` | Runs arbitrary Python. | 403. | Remote code execution by design. | `tests/edges.rs` |
| 18 | Text of a 500 | Python exception text. | Rust error text. | Exception strings are not a contract. | A/B class "server error text" |
| 19 | `ghidra` | Passes `timeout=` as a keyword, which is a 500. | Runs. | Upstream bug. | A/B class "upstream timeout kwarg bug" |
| 20 | Malformed quoting | Python runs it in a shell. | 400. | Same as 10. | A/B class "malformed quoting" |
| 21 | Stale `recovery_info` | The cache keeps it from an earlier call. | Not kept. | A cache must not leak one call's metadata into another. | A/B class "stale recovery_info" |
| 22 | MCP client | As upstream. | Same tool names, paths, and bodies. It gained `--lazy` and `--health-timeout`, accepts only `http` and `https`, and does not follow redirects. | The handshake on a slow machine. | `python3 -m py_compile` |
| 24 | `graphql_scanner`, `jwt_analyzer`, `api_schema_analyzer` | Build `curl` commands and run them through the shell. | The same commands as an argument vector, so shell syntax in a parameter answers 400. Some 500 texts of the JSON parser cover the common CPython messages only. | Same as 10. | `tests/inspect.rs`, 18 responses captured from the Python handlers |
| 25 | `/api/ai/generate_payload`, `/api/ai/test_payload`, `/api/ai/advanced-payload-generation`, `/api/vuln-intel/exploit-generate` | Generate exploit payloads with evasion variants, send them to a URL, or generate an exploit from a CVE. | 501. | Not ported on purpose. This fork does not carry payload or exploit generation. | parity table |
| 26 | `/api/visual/*` and `/api/ctf/{create-challenge-workflow,auto-solve-challenge,team-strategy}` with a valid body | 500. Visual handlers called methods missing on `ModernVisualEngine`, and CTF handlers passed an unexpected `target=` keyword argument to `CTFChallenge`. | 200 with formatted cards/reports/tool output and CTF workflow/auto-solve/team-strategy JSON matching the MCP client contract. | Fixes upstream bugs so `create_vulnerability_report`, `format_tool_output_visual`, `create_scan_summary`, and the CTF workflow endpoints work. | `tests/visual.rs`, `tests/ctf.rs` |
| 27 | `/api/process/terminate-gracefully/<pid>` | Terminates any pid of the user. | Only a pid this server started. Any other pid gets the Python failure answer. | The API must not kill unrelated processes. | `tests/proc.rs` |
| 28 | `/api/process/*` pool statistics | Reports a 2000-entry process cache. | Reports the one command cache this server has, 1000 entries. | This server has one cache. | `tests/proc.rs` |
| 29 | Empty request body on an in-process route | 500, because `request.json` raises inside the handler. | Treated as `{}`, so the handler answers its own 400. | Same as 7. | fixtures |
| 30 | `/api/process/execute-async`, `/api/process/get-task-result` | Runs a command in the background and polls for its result. | 501. | Open. They will go behind `--allow-shell`, like `/api/command`. | parity table |
| 23 | Install | `requirements.txt`. | `uv`. `uv sync` installs `mcp` and `requests` from `uv.lock`. The old server's import-time packages are the `server` dependency group, not installed by default. `angr` and `pwntools` are not in it. | The client needs two packages. | `uv lock` |

## Plan from here

The goal is 1:1 parity with `hexstrike_server.py`: same paths, methods, bodies, field names and status codes, except for the fixes in the divergence ledger. The server rewrite is the product. The MCP client is not. Do not port `hexstrike_mcp.py` to Rust.

1. Every Python route is in the parity table above, with the state the real router gives it. A route counts as ported when the A/B run shows no unclassified difference for it.
2. A tool route is generated, not hand-written. `tools/extract_tools.py` reads the Python handler and compiles it into `tools.json`. A handler is written in Rust only when its logic lives inside the process, and the reason is recorded here.
3. An in-process route is ported from the Python handler and pinned with responses captured from that handler with the network off.
4. `/api/command` stays off unless the process starts with `--allow-shell`. When it is on, it answers what Python answers. `/api/python/*` is removed and always answers 403.
5. Keep Python authoritative on `127.0.0.1:8888` until cutover is explicitly approved. Run the Rust binary on another loopback port and point one MCP client at it with `--server`.
6. Keep the MCP client in Python and install it with `uv`, using only the imports that file needs.
7. `tools/extract_tools.py` and `tools/ab_stubs.py` stay. They execute the original handlers and diff the two servers. `hexstrike_server.py` stays in the tree as the specification.

## Still open

- Branch coverage. It is not measured against the 95% target.
- PGO. It is not measured. The release profile uses thin LTO.
- Parity is not total. The parity table is the source of truth. Today 37 routes answer 501: 12 tool routes that the extractor cannot compile yet, and 25 in-process routes that are being ported. Four of those are not ported on purpose, because they generate payloads or exploits.
- Cutover. On this machine the launchd job on port 8888 is still Python. The MCP client can point at this binary on another loopback port first. The launchd job changes only after that is approved.
- No published release. `install.sh` and the ghcr.io image have nothing to download yet.
- A command that backgrounds a child and exits can set `output_incomplete` and leave that child. Killing it after the leader has been reaped would reopen the process group to another process.

## Unsafe

One block, `libc::killpg` in `src/pgid.rs` (re-exported by `src/executor.rs`). It kills the command's process group. It was not replaced with `/bin/kill` because a destructor cannot wait on another process. The binary has `#![forbid(unsafe_code)]`; the library has `#![deny(unsafe_code)]` with `#[allow(unsafe_code)]` scoped solely to `mod pgid`.

## Upstream logic taken

Logic from upstream that this fork takes.

1. Done: health aliases in `src/health.rs`. `nxc` also finds `crackmapexec`, `enum4linux-ng` also finds `enum4linux`, and `theharvester` also finds `theHarvester`. `httpx` is not counted if the file on `PATH` is a Python script (shebang contains `python`). `/health` gains two additive fields, `missing_essential_tools` and `tools_resolved`. Existing keys stay. `tools_status` stays 124 booleans. `total_tools_count` stays 127.
2. Done: a non-loopback bind requires a token, in `src/config.rs`. The token comes from `HEXSTRIKE_TOKEN` or `--token`. Hosts other than `127.0.0.1`, `::1`, and `localhost` fail `parse()` without a token. When a token is set, `src/routes/mod.rs` checks it on every request except `/health`. Loopback without a token still works.
3. Done: `--lazy` and `--health-timeout` in `hexstrike_mcp.py`. `--health-timeout` defaults to 15 seconds and the health probe uses it, with two retries one second apart. `--lazy` skips the blocking health wait. Tool names, paths, and bodies do not change. The `self.ai_generate_payload` and `self.api_fuzzer` calls are left alone on purpose. Those routes stay 501. No payload or exploit logic.
