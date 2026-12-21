#!/usr/bin/env python3
"""Live integration tests for hexstrike_mcp against the target/debug/hexstrike server."""
import os
import signal
import socket
import subprocess
import sys
import tempfile
import time
import types
import unittest
import uuid
from unittest import mock

import requests

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, REPO_ROOT)
if "mcp.server.fastmcp" not in sys.modules:
    try:
        import mcp.server.fastmcp  # noqa: F401
    except ModuleNotFoundError:
        mcp_mod = types.ModuleType("mcp")
        server_mod = types.ModuleType("mcp.server")
        fastmcp_mod = types.ModuleType("mcp.server.fastmcp")
        fastmcp_mod.FastMCP = type("FastMCP", (), {})
        sys.modules["mcp"] = mcp_mod
        sys.modules["mcp.server"] = server_mod
        sys.modules["mcp.server.fastmcp"] = fastmcp_mod
import hexstrike_mcp


class StubFastMCP:
    """Minimal FastMCP stand-in whose .tool() decorator records functions by name."""

    def __init__(self, name: str):
        self.name = name
        self.tools = {}

    def tool(self):
        def decorator(fn):
            self.tools[fn.__name__] = fn
            return fn

        return decorator

    def run(self):
        pass


def _resolve_binary() -> str:
    env_bin = os.environ.get("HEXSTRIKE_BIN")
    if env_bin:
        return env_bin if os.path.isabs(env_bin) else os.path.join(REPO_ROOT, env_bin)
    return os.path.join(REPO_ROOT, "target", "debug", "hexstrike")


def _free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def _start_server(extra_args=None, extra_env=None):
    binary = _resolve_binary()
    if not (os.path.isfile(binary) and os.access(binary, os.X_OK)):
        raise unittest.SkipTest(f"hexstrike binary not found or not executable: {binary}")

    port = _free_port()
    tmpdir = tempfile.TemporaryDirectory(prefix="hexstrike-mcp-it-")
    cmd = [binary, "serve", "--host", "127.0.0.1", "--port", str(port)]
    if extra_args:
        cmd.extend(extra_args)

    env = os.environ.copy()
    env.pop("HEXSTRIKE_TOKEN", None)
    env.pop("HEXSTRIKE_API_TOKEN", None)
    if extra_env:
        env.update(extra_env)

    proc = subprocess.Popen(
        cmd,
        cwd=tmpdir.name,
        env=env,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
    )
    url = f"http://127.0.0.1:{port}"
    session = requests.Session()
    session.trust_env = False
    deadline = time.monotonic() + 10.0
    try:
        while time.monotonic() < deadline:
            if proc.poll() is not None:
                stderr = (proc.stderr.read() or b"").decode("utf-8", errors="replace")
                raise RuntimeError(f"hexstrike exited early ({proc.returncode}): {stderr}")
            try:
                resp = session.get(f"{url}/health", timeout=0.5, allow_redirects=False)
                if resp.status_code == 200:
                    return proc, url, tmpdir
            except requests.RequestException:
                pass
            time.sleep(0.05)
        raise RuntimeError(f"hexstrike did not become healthy at {url} within 10s")
    except Exception:
        _stop_server(proc, tmpdir)
        raise
    finally:
        session.close()


def _stop_server(proc, tmpdir):
    if proc is not None and proc.poll() is None:
        proc.send_signal(signal.SIGTERM)
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=5)
    if proc is not None and proc.stderr is not None:
        proc.stderr.close()
    if tmpdir is not None:
        tmpdir.cleanup()


def _setup_tools(client):
    with mock.patch.object(hexstrike_mcp, "FastMCP", StubFastMCP):
        return hexstrike_mcp.setup_mcp_server(client).tools


class McpIntegrationTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.proc, cls.url, cls.tmpdir = _start_server()

    @classmethod
    def tearDownClass(cls):
        _stop_server(cls.proc, cls.tmpdir)

    def test_live_health_without_token(self):
        with hexstrike_mcp.HexStrikeClient(self.url, lazy=False) as client:
            tools = _setup_tools(client)
            health = tools["server_health"]()
        self.assertEqual(health["status"], "healthy")
        self.assertIn("version", health)
        self.assertIn("tools_status", health)
        self.assertIn("missing_essential_tools", health)
        self.assertIn("tools_resolved", health)

    def test_live_501_not_implemented_routes(self):
        with hexstrike_mcp.HexStrikeClient(self.url, lazy=True) as client:
            tools = _setup_tools(client)
            for fn in (
                lambda: tools["intelligent_smart_scan"]("example.com"),
                lambda: tools["monitor_cve_feeds"](),
                lambda: tools["test_error_recovery"]("nmap"),
            ):
                res = fn()
                self.assertFalse(res["success"])
                self.assertEqual(res["status_code"], 501)
                self.assertTrue(res.get("not_implemented"))
                self.assertIn("Not implemented in hexstrike-rs yet", res["error"])

    def test_live_403_removed_and_disabled_routes(self):
        with hexstrike_mcp.HexStrikeClient(self.url, lazy=True) as client:
            tools = _setup_tools(client)
            py_res = tools["execute_python_script"]("print(1)")
            cmd_res = tools["execute_command"]("echo hi")
        self.assertFalse(py_res["success"])
        self.assertEqual(py_res["status_code"], 403)
        self.assertTrue(py_res["error"])
        self.assertFalse(cmd_res["success"])
        self.assertEqual(cmd_res["status_code"], 403)
        self.assertIn("--allow-shell", cmd_res["error"])

    def test_live_405_method_not_allowed_with_allow_header(self):
        with hexstrike_mcp.HexStrikeClient(self.url, lazy=True) as client:
            stats_post = client.safe_post("api/error-handling/statistics", {})
            clear_get = client.safe_get("api/process/clear-cache")
        self.assertFalse(stats_post["success"])
        self.assertEqual(stats_post["status_code"], 405)
        self.assertEqual(stats_post.get("allow"), "GET")
        self.assertFalse(clear_get["success"])
        self.assertEqual(clear_get["status_code"], 405)
        self.assertEqual(clear_get.get("allow"), "POST")

    def test_live_413_payload_too_large(self):
        with hexstrike_mcp.HexStrikeClient(self.url, lazy=True) as client:
            res = client.safe_post(
                "api/tools/nmap",
                {"target": "a" * (2 * 1024 * 1024 + 4096)},
            )
        self.assertFalse(res["success"])
        self.assertEqual(res["status_code"], 413)
        self.assertIn("Payload too large", res["error"])
        self.assertNotIn("Traceback", res["error"])

    def test_live_files_and_cache_roundtrip(self):
        subdir = f"mcp-it-{uuid.uuid4().hex}"
        rel_file = f"{subdir}/sample.txt"
        with hexstrike_mcp.HexStrikeClient(self.url, lazy=True) as client:
            tools = _setup_tools(client)
            try:
                created = tools["create_file"](rel_file, "hello")
                self.assertTrue(created.get("success"), created)

                listing = tools["list_files"](subdir)
                self.assertTrue(listing.get("success"), listing)
                names = [entry["name"] for entry in listing.get("files", [])]
                self.assertIn("sample.txt", names)

                modified = tools["modify_file"](rel_file, " world", append=True)
                self.assertTrue(modified.get("success"), modified)

                deleted = tools["delete_file"](rel_file)
                self.assertTrue(deleted.get("success"), deleted)
            finally:
                tools["delete_file"](rel_file)
                tools["delete_file"](subdir)

            stats_before = tools["get_cache_stats"]()
            self.assertNotIn("error", stats_before)
            cleared = tools["clear_cache"]()
            self.assertTrue(cleared.get("success"), cleared)
            stats_after = tools["get_cache_stats"]()
            self.assertNotIn("error", stats_after)


class McpIntegrationCliAuthTests(unittest.TestCase):
    TOKEN = "cli-integration-secret-token"

    @classmethod
    def setUpClass(cls):
        cls.proc, cls.url, cls.tmpdir = _start_server(extra_args=["--token", cls.TOKEN])

    @classmethod
    def tearDownClass(cls):
        _stop_server(cls.proc, cls.tmpdir)

    def test_live_auth_401_vs_200_cli_token(self):
        with hexstrike_mcp.HexStrikeClient(self.url, lazy=False) as no_auth:
            tools = _setup_tools(no_auth)
            self.assertEqual(tools["server_health"]()["status"], "healthy")
            unauth = tools["get_telemetry"]()
        self.assertFalse(unauth["success"])
        self.assertEqual(unauth["status_code"], 401)
        self.assertIn("--token", unauth["error"])
        self.assertIn("HEXSTRIKE_TOKEN", unauth["error"])
        self.assertIn("HEXSTRIKE_API_TOKEN", unauth["error"])

        with hexstrike_mcp.HexStrikeClient(self.url, token=self.TOKEN, lazy=False) as authed:
            tools = _setup_tools(authed)
            telemetry = tools["get_telemetry"]()
        self.assertNotIn("error", telemetry)
        self.assertNotEqual(telemetry.get("status_code"), 401)


class McpIntegrationEnvAuthTests(unittest.TestCase):
    TOKEN = "env-integration-secret-token"

    @classmethod
    def setUpClass(cls):
        cls.proc, cls.url, cls.tmpdir = _start_server(
            extra_env={"HEXSTRIKE_TOKEN": cls.TOKEN}
        )

    @classmethod
    def tearDownClass(cls):
        _stop_server(cls.proc, cls.tmpdir)

    def test_live_auth_401_vs_200_env_token(self):
        with hexstrike_mcp.HexStrikeClient(self.url, token="wrong-token", lazy=True) as bad:
            tools = _setup_tools(bad)
            unauth = tools["get_telemetry"]()
        self.assertFalse(unauth["success"])
        self.assertEqual(unauth["status_code"], 401)

        with hexstrike_mcp.HexStrikeClient(self.url, token=self.TOKEN, lazy=True) as good:
            tools = _setup_tools(good)
            telemetry = tools["get_telemetry"]()
        self.assertNotIn("error", telemetry)
        self.assertNotEqual(telemetry.get("status_code"), 401)


if __name__ == "__main__":
    unittest.main()
