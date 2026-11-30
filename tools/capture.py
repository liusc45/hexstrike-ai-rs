#!/usr/bin/env python3
"""Record what the real Python handlers answer, with stub tools and no network.

The Rust tests replay the same requests and must answer the same. Nothing here touches the
launchd server on :8888: the reference server is a private process on a free loopback port.
"""
import argparse
import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import urllib.error
import urllib.request

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import ab_stubs

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(HERE)
STUBS = os.path.join(HERE, "stubs.json")
VOLATILE = {"execution_time", "timestamp"}
REAL = ["basename", "cat", "cp", "cut", "date", "dirname", "env", "false", "grep", "head", "id", "ls", "mkdir",
        "mktemp", "mv", "printf", "rm", "sed", "sleep", "sort", "tail", "tee", "test", "tr", "true", "uname",
        "uniq", "wc"]
EXTRA = ["aws", "az", "curl", "dig", "docker", "git", "gcloud", "host", "msfconsole", "nc", "nslookup", "pacu",
         "pip", "pip3", "python3", "searchsploit", "ssh", "wget", "whois"]
BOOTSTRAP = """
import socket, sys
def _blocked(*args, **kwargs):
    raise OSError(51, "network is off in the capture harness")
socket.socket.connect = _blocked
socket.socket.connect_ex = _blocked
socket.create_connection = _blocked
import hexstrike_server as server
server.app.run(host="127.0.0.1", port=int(sys.argv[1]), threaded=True, use_reloader=False)
"""
SANDBOX = ('(version 1)(allow default)(deny network*)(allow network-bind (local ip "localhost:*"))'
           '(allow network-inbound (local ip "localhost:*"))(deny file-write* (subpath "/Users"))'
           '(deny file-write* (subpath "/etc"))')


def tool_names():
    specs = json.load(open(os.path.join(HERE, "tools.json")))
    names = set(EXTRA) | set(REAL)
    for spec in specs:
        if spec.get("tool"):
            names.add(spec["tool"])
        for case in json.load(open(os.path.join(HERE, "golden.json"))):
            if case["route"] == spec["route"] and case.get("status") == 200:
                names.update(case["command"].split()[0:1])
    return sorted(names)


def stub_dir():
    """Every tool is an echo stub. Only text utilities that cannot reach the network are real."""
    directory = tempfile.mkdtemp(prefix="hexstrike-capture-stubs-")
    echo = [name for name in tool_names() if name not in REAL]
    for name in echo:
        path = os.path.join(directory, name)
        with open(path, "w") as handle:
            handle.write(ab_stubs.STUB)
        os.chmod(path, 0o755)
    for name in REAL:
        for base in ("/usr/bin", "/bin", "/usr/sbin", "/sbin"):
            if os.path.exists(os.path.join(base, name)):
                os.symlink(os.path.join(base, name), os.path.join(directory, name))
                break
    return directory, {"echo": echo, "real": REAL}


def normalize(value, ignore=()):
    """Drop timestamps and any key the case lists as volatile, at every depth."""
    if isinstance(value, dict):
        return {key: normalize(item, ignore) for key, item in value.items()
                if key not in VOLATILE and key not in ignore}
    if isinstance(value, list):
        return [normalize(item, ignore) for item in value]
    return value


def call(base, method, route, body, timeout):
    data = None if body is None else json.dumps(body).encode()
    request = urllib.request.Request(base + route, data=data, method=method,
                                      headers={"Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(request, timeout=timeout) as response:
            return response.status, json.loads(response.read() or b"null")
    except urllib.error.HTTPError as error:
        raw = error.read()
        try:
            return error.code, json.loads(raw or b"null")
        except ValueError:
            return error.code, {"_raw": raw[:400].decode(errors="replace")}
    except (urllib.error.URLError, OSError, ValueError) as error:
        return None, {"_transport_error": f"{type(error).__name__}: {str(error)[:200]}"}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("cases", help="JSON list of {name, method, route, body}")
    parser.add_argument("--out", help="write the captured fixtures here")
    parser.add_argument("--python", default=sys.executable)
    parser.add_argument("--timeout", type=float, default=30.0, help="seconds per request")
    parser.add_argument("--show", action="store_true", help="print every status line")
    options = parser.parse_args()
    cases = json.load(open(options.cases))
    stubs, manifest = stub_dir()
    with open(STUBS, "w") as handle:
        handle.write(json.dumps(manifest, indent=1) + "\n")
    work = tempfile.mkdtemp(prefix="hexstrike-capture-")
    port = ab_stubs.free_port()
    env = dict(os.environ, PATH=stubs, PYTHONPATH=REPO)
    command = [options.python, "-c", BOOTSTRAP, str(port)]
    if os.path.exists("/usr/bin/sandbox-exec"):
        command = ["/usr/bin/sandbox-exec", "-p", SANDBOX, *command]
    else:
        print("warning: no sandbox-exec, so a child process of the Python server could reach the network")
    server = subprocess.Popen(command, cwd=work, env=env,
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    base = f"http://127.0.0.1:{port}"
    fixtures = []
    try:
        ab_stubs.wait_for(base, server)
        for case in cases:
            query = case.get("query", "")
            route = case["route"] + (f"?{query}" if query else "")
            status, body = call(base, case.get("method", "POST"), route, case.get("body"), options.timeout)
            fixtures.append({"name": case["name"], "method": case.get("method", "POST"), "route": case["route"],
                             "query": query, "body": case.get("body"), "ignore": case.get("ignore", []),
                             "status": status, "response": normalize(body, case.get("ignore", []))})
            if options.show:
                print(f"{status!s:4} {case.get('method', 'POST'):6} {route[:58]:58} "
                      f"{json.dumps(body)[:140] if status is not None else body}")
    finally:
        if server.poll() is None:
            server.send_signal(signal.SIGTERM)
        try:
            server.wait(timeout=15)
        except subprocess.TimeoutExpired:
            server.kill()
        shutil.rmtree(stubs, ignore_errors=True)
        shutil.rmtree(work, ignore_errors=True)
    if options.out:
        with open(options.out, "w") as handle:
            json.dump(fixtures, handle, indent=1)
            handle.write("\n")
    answered = sum(1 for item in fixtures if item["status"] is not None)
    print(f"captured {answered}/{len(fixtures)} cases from the Python server"
          + (f" into {options.out}" if options.out else ""))
    return 0 if answered == len(fixtures) else 1


if __name__ == "__main__":
    sys.exit(main())
