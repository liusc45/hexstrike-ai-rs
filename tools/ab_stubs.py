#!/usr/bin/env python3
"""Send every golden payload to the Python server and to hexstrike-rs with stub tools that echo their argv."""
import argparse
import json
import os
import re
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

VOLATILE = {"execution_time", "timestamp"}
ADDITIVE = {"error_code", "tool", "output_truncated", "output_incomplete", "recovery_info"}
AWKWARD = 'a b"c\'d\\e'
QUIRK = {"attempts_made": 1, "recovery_applied": False, "recovery_history": []}
BUILTINS = {"cd", "echo", "test", "true", "false", "exec", "export", "shift", "basename", "dirname", "printf"}
STUB = '#!/bin/sh\nif [ "$(basename "$0")" = timeout ]; then shift; exec "$@"; fi\nprintf "ARG:%s\\n" "$@"\n'


def call(base, method, path, body=None):
    data = None if body is None else json.dumps(body).encode()
    request = urllib.request.Request(base + path, data=data, method=method,
                                      headers={"Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(request, timeout=120) as response:
            return response.status, json.loads(response.read() or b"null")
    except urllib.error.HTTPError as error:
        raw = error.read()
        try:
            return error.code, json.loads(raw or b"null")
        except ValueError:
            return error.code, {"_raw": raw[:200].decode(errors="replace")}


def wait_for(base, process):
    started = time.perf_counter()
    deadline = time.time() + 60
    while time.time() < deadline:
        if process.poll() is not None:
            raise SystemExit(f"server on {base} exited with {process.returncode}")
        try:
            call(base, "GET", "/health")
            return round((time.perf_counter() - started) * 1000)
        except (urllib.error.URLError, OSError):
            time.sleep(0.25)
    raise SystemExit(f"server on {base} did not answer /health in time")


def stub_dir(specs, golden):
    names = {"timeout"}
    for spec in specs:
        if spec["manual"]:
            continue
        for case in golden:
            if case["route"] != spec["route"] or case.get("status") != 200:
                continue
            if spec["shell"]:
                names.update(name for name in re.findall(r"\|\s*([A-Za-z0-9_.-]+)", case["command"]) if name not in BUILTINS)
            else:
                names.add(case["command"].split()[0])
    directory = tempfile.mkdtemp(prefix="hexstrike-stubs-")
    for name in sorted(names):
        path = os.path.join(directory, name)
        with open(path, "w") as handle:
            handle.write(STUB)
        os.chmod(path, 0o755)
    return directory, sorted(names)


def free_port():
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


def awkward(params):
    return any(value == AWKWARD for value in params.values())


def compare(route, params, py, rs):
    (py_status, py_body), (rs_status, rs_body) = py, rs
    if awkward(params) and rs_status == 400 and "Unbalanced quoting" in rs_body.get("error", ""):
        return "expected: malformed quoting (python rc %s in a %s, rust 400)" % (py_body.get("return_code"), py_status), None
    if py_status == rs_status == 500 and "error" in py_body and "error" in rs_body:
        return "expected: server error text", None
    if route == "ghidra" and py_status == 500 and rs_status == 200:
        return "expected: upstream timeout kwarg bug", None
    if not isinstance(py_body, dict) or not isinstance(rs_body, dict):
        return None, f"non-JSON body python={str(py_body)[:120]} rust={str(rs_body)[:120]}"
    if py_status != rs_status:
        return None, f"status {py_status} vs {rs_status}: {str(rs_body)[:200]}"
    quirk = dict(py_body)
    if quirk.get("recovery_info") == QUIRK and "recovery_info" not in rs_body:
        del quirk["recovery_info"]
    for key, value in quirk.items():
        if key in VOLATILE or (key == "recovery_info" and not py_body.get("success")):
            continue
        if rs_body.get(key) != value:
            return None, f"{key}: python={str(value)[:240]!r} rust={str(rs_body.get(key))[:240]!r}"
    if len(quirk) != len(py_body):
        return "expected: python cache keeps a stale recovery_info", None
    unexpected = set(rs_body) - ADDITIVE - VOLATILE - set(py_body)
    if unexpected:
        return None, f"rust-only keys {sorted(unexpected)}"
    if "error_code" in rs_body and py_body.get("return_code") != 127:
        return None, f"rust reports {rs_body['error_code']} but python returned {py_body.get('return_code')}"
    return "same", None


def rss_mb(pid):
    out = subprocess.run(["ps", "-o", "rss=", "-p", str(pid)], capture_output=True, text=True).stdout.strip()
    return round(int(out) / 1024, 1) if out else 0


def timed(base, path, bodies):
    start = time.perf_counter()
    for body in bodies:
        call(base, "POST", path, body)
    return round((time.perf_counter() - start) * 1000)


def default_python(repo):
    env_py = os.environ.get("HEXSTRIKE_PYTHON")
    if env_py:
        return env_py
    venv_py = os.path.join(repo, ".venv", "bin", "python")
    if os.path.isfile(venv_py) and os.access(venv_py, os.X_OK):
        return venv_py
    return shutil.which("python3") or sys.executable


def main():
    repo_default = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    parser = argparse.ArgumentParser()
    parser.add_argument("--repo", default=repo_default)
    parser.add_argument("--rust", default=os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "target", "debug", "hexstrike"))
    parser.add_argument("--python", default=default_python(repo_default))
    parser.add_argument("--benchmark", type=int, default=0)
    parser.add_argument("--show", default="", help="route whose payloads and both responses are printed")
    options = parser.parse_args()
    repo = os.path.abspath(options.repo)
    specs = json.load(open(os.path.join(repo, "tools", "tools.json")))
    golden = json.load(open(os.path.join(repo, "tools", "golden.json")))
    stubs, names = stub_dir(specs, golden)
    path = stubs + ":/usr/bin:/bin:/usr/sbin:/sbin"
    work = tempfile.mkdtemp(prefix="hexstrike-ab-")
    for name in ("python", "rust"):
        os.mkdir(os.path.join(work, name))
    env = dict(os.environ, PATH=path, PYTHONPATH=repo)
    ports = {name: free_port() for name in ("python", "rust")}
    servers = {
        "python": subprocess.Popen([options.python, "-c", f"import hexstrike_server as s; s.app.run(host='127.0.0.1', port={ports['python']})"],
                                   cwd=os.path.join(work, "python"), env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL),
        "rust": subprocess.Popen([os.path.abspath(options.rust), "serve", "--host", "127.0.0.1", "--port", str(ports["rust"])], cwd=os.path.join(work, "rust"), env=env,
                                 stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL),
    }
    bases = {name: f"http://127.0.0.1:{port}" for name, port in ports.items()}
    verdicts = {"same": 0}
    examples = []
    try:
        for label, base in bases.items():
            print(f"startup until /health answered: {label} {wait_for(base, servers[label])} ms")
        print(f"stub tools on PATH: {len(names)} {names}")
        for base in bases.values():
            call(base, "POST", "/api/cache/clear", {})
        started = time.perf_counter()
        for case in golden:
            route = case["route"]
            py = call(bases["python"], "POST", "/api/tools/" + route, case["params"])
            rs = call(bases["rust"], "POST", "/api/tools/" + route, case["params"])
            if route == options.show:
                print(json.dumps(case["params"])[:110], "\n   python", py[0], json.dumps(py[1])[:330], "\n   rust  ", rs[0], json.dumps(rs[1])[:330])
            verdict, problem = compare(route, case["params"], py, rs)
            if verdict is None:
                examples.append((route, json.dumps(case["params"])[:90], problem))
            else:
                verdicts[verdict] = verdicts.get(verdict, 0) + 1
        for method, path, body, keys in [("GET", "/health", None, ("tools_status", "total_tools_available", "total_tools_count", "category_stats", "all_essential_tools_available", "status", "message")),
                                         ("GET", "/api/processes/list", None, None), ("POST", "/api/cache/clear", {}, None)]:
            py, rs = call(bases["python"], method, path, body), call(bases["rust"], method, path, body)
            same = all(py[1].get(k) == rs[1].get(k) for k in keys) if keys else py == rs
            if same:
                verdicts["same"] += 1
            else:
                examples.append((path, "", f"python={str(py)[:200]} rust={str(rs)[:200]}"))
        print(f"golden payloads: {len(golden)} | {round(time.perf_counter() - started, 1)}s")
        for verdict, count in sorted(verdicts.items()):
            print(f"  {count:5}  {verdict}")
        print(f"  {len(examples):5}  DIFF")
        by_route = {}
        for route, _, problem in examples:
            by_route.setdefault(route, []).append(problem)
        for route, problems in sorted(by_route.items()):
            print(f"     {route} x{len(problems)}: {problems[0][:300]}")
        if options.benchmark:
            for base in bases.values():
                call(base, "POST", "/api/cache/clear", {})
            bodies = [{"file_path": "/etc/hosts", "offset": str(i)} for i in range(options.benchmark)]
            print(f"benchmark: {options.benchmark} x POST /api/tools/xxd (stub, cold cache)")
            for label, base in bases.items():
                print(f"  {label:7} {timed(base, '/api/tools/xxd', bodies)} ms  rss={rss_mb(servers[label].pid)} MB")
    finally:
        for process in servers.values():
            if process.poll() is None:
                process.send_signal(signal.SIGTERM)
        for label, process in servers.items():
            try:
                process.wait(timeout=15)
                print(f"{label}: exit {process.returncode} after SIGTERM")
            except subprocess.TimeoutExpired:
                process.kill()
                print(f"{label}: did not exit on SIGTERM, killed")
        shutil.rmtree(stubs, ignore_errors=True)
        shutil.rmtree(work, ignore_errors=True)
    return 1 if examples else 0


if __name__ == "__main__":
    sys.exit(main())
