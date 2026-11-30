# Tool route compatibility review

Historical notes from the extractor, not the current parity result. The current numbers are in [MIGRATION.md](../MIGRATION.md): 75 of 90 routes compile, 1,844 vectors match the original handlers, and a live stub comparison had no unexplained difference.

The Python source declares 90 distinct tool routes, all POST. Six isolated response checks below were the first probe, before that corpus existed.

## Inventory

Groups describe direct calls found in the handler AST. A route can return before a helper call.

- **Both execution helpers (3)** — `gobuster`, `nmap`, `nuclei`.
- **Plain execution helper only (84)** — `amass`, `anew`, `angr`, `api_fuzzer`, `api_schema_analyzer`, `arjun`, `arp-scan`, `autorecon`, `binwalk`, `checkov`, `checksec`, `clair`, `cloudmapper`, `dalfox`, `dirb`, `dirsearch`, `dnsenum`, `docker-bench-security`, `dotdotpwn`, `enum4linux`, `enum4linux-ng`, `exiftool`, `falco`, `feroxbuster`, `ffuf`, `fierce`, `foremost`, `gau`, `gdb`, `gdb-peda`, `ghidra`, `graphql_scanner`, `hakrawler`, `hashcat`, `hashpump`, `httpx`, `hydra`, `jaeles`, `john`, `jwt_analyzer`, `katana`, `kube-bench`, `kube-hunter`, `libc-database`, `masscan`, `metasploit`, `msfvenom`, `nbtscan`, `netexec`, `nikto`, `nmap-advanced`, `objdump`, `one-gadget`, `pacu`, `paramspider`, `prowler`, `pwninit`, `pwntools`, `qsreplace`, `radare2`, `responder`, `ropgadget`, `ropper`, `rpcclient`, `rustscan`, `scout-suite`, `smbmap`, `sqlmap`, `steghide`, `strings`, `subfinder`, `terrascan`, `trivy`, `uro`, `volatility`, `volatility3`, `wafw00f`, `waybackurls`, `wfuzz`, `wpscan`, `x8`, `xsser`, `xxd`, `zap`.
- **Neither execution helper directly (3)** — `browser-agent`, `burpsuite-alternative`, `http-framework`.

## Where the schema loses behavior

| Handler | Observable behavior |
| --- | --- |
| Gobuster | The recovery dictionary puts the request’s `url` value under `target`. A list of parameter names cannot encode this rename. |
| Prowler, Scout Suite, Foremost | Each creates an output directory before execution and adds the directory to the response. Directory creation can fail before the executor sees a command. |
| Trivy | A truthy `output_file` adds that field to the executor result. Omission leaves the result alone. |
| Docker Bench Security | Always adds `output_file` to the response, even when the supplied value is JSON false. |
| Falco | Tests equality with the literal string `json`. Other nonempty format strings take a different branch. |
| API fuzzer | Request defaults include arrays. The scalar-only default vocabulary cannot represent them. |

The three recovery handlers enable recovery by default and use Python truthiness. A nonempty string such as `"false"` enables it. Plain execution also has observable caching behavior. Its default enables cache lookup and it caches successful results. A recorder bypasses caching, retries and executor failures.

## Isolated checks

The specified Python interpreter compiled each selected function from its AST with decorators removed. Each invocation received a fresh recorder returning an empty dictionary, an identity function for `jsonify`, a stub logger and a fake `request.json`. Assertions covered the entire response and executor call count.

| Handler and payload | Observed result | Calls |
| --- | --- | ---: |
| Trivy, empty object | 400, `Target parameter is required` | 0 |
| Trivy, target supplied, output file omitted | Empty response object | 1 |
| Trivy, target and output file supplied | Response contains the output file | 1 |
| Docker Bench Security, output file false | Response contains `"output_file": false` | 1 |
| Checksec, binary set to an empty array | 400, `Binary parameter is required` | 0 |
| Checksec, JSON null | 500, `Server error: 'NoneType' object has no attribute 'get'` | 0 |

All 90 handlers catch `Exception`. The Checksec null case demonstrates a client input producing a server error that exposes Python exception text. These cases exercise the handler boundary. Flask request decoding, Rust behavior and real executor results were outside the checks.
