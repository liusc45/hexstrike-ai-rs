#!/usr/bin/env python3
"""Unit tests for hexstrike_mcp transport, retry policy, structured errors, CLI, and tools."""
import contextlib
import http.client
import io
import json
import logging
import os
import socket
import sys
import threading
import types
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from unittest import mock

import requests
from requests.adapters import HTTPAdapter
import urllib3.exceptions as urllib3_exceptions

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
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


class ConfigurableHandler(BaseHTTPRequestHandler):
    routes = {}
    recorded = []

    def _handle(self):
        length = int(self.headers.get("Content-Length", "0"))
        raw_body = self.rfile.read(length) if length else b""
        path_only = self.path.split("?", 1)[0]
        self.__class__.recorded.append(
            (self.command, path_only, self.headers.get("Authorization"), raw_body)
        )
        key = (self.command, path_only)
        entry = self.__class__.routes.get(key) or self.__class__.routes.get(("*", path_only))
        if entry is None:
            status = 404
            headers = {"Content-Type": "application/json"}
            body = json.dumps({"error": f"No route for {path_only}"}).encode()
        elif callable(entry):
            status, headers, body = entry(self.command, self.path, self.headers, raw_body)
        else:
            status, headers, body = entry
            if isinstance(body, (dict, list)):
                body = json.dumps(body).encode()
                headers = {"Content-Type": "application/json", **headers}
            elif isinstance(body, str):
                body = body.encode()

        self.send_response(status)
        for k, v in headers.items():
            self.send_header(k, v)
        if "Content-Length" not in headers and status != 204:
            self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        if body:
            self.wfile.write(body)

    def do_GET(self):
        self._handle()

    def do_POST(self):
        self._handle()

    def log_message(self, format, *args):
        pass


def _make_pre_send_connection_error(inner_exc):
    pool = mock.MagicMock()
    wrapped = urllib3_exceptions.MaxRetryError(pool, "http://127.0.0.1:1/test", inner_exc)
    return requests.exceptions.ConnectionError(wrapped)


def _setup_tools(client):
    with mock.patch.object(hexstrike_mcp, "FastMCP", StubFastMCP):
        mcp = hexstrike_mcp.setup_mcp_server(client)
    return mcp.tools


class McpTransportTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = ThreadingHTTPServer(("127.0.0.1", 0), ConfigurableHandler)
        cls.url = f"http://127.0.0.1:{cls.server.server_port}"
        cls.thread = threading.Thread(target=cls.server.serve_forever, daemon=True)
        cls.thread.start()

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()

    def setUp(self):
        ConfigurableHandler.routes.clear()
        ConfigurableHandler.recorded.clear()

    def _client(self, **kwargs):
        kwargs.setdefault("lazy", True)
        return hexstrike_mcp.HexStrikeClient(self.url, **kwargs)

    def test_session_reuse_and_connection_pooling(self):
        with self._client() as client:
            session = client.session
            self.assertIsInstance(session, requests.Session)
            self.assertFalse(session.trust_env)
            self.assertEqual(session.max_redirects, 0)
            self.assertEqual(session.headers.get("Accept"), "application/json")
            adapter = session.get_adapter("http://127.0.0.1")
            self.assertIsInstance(adapter, HTTPAdapter)
            self.assertEqual(adapter._pool_connections, hexstrike_mcp.DEFAULT_POOL_CONNECTIONS)
            self.assertEqual(adapter._pool_maxsize, hexstrike_mcp.DEFAULT_POOL_MAXSIZE)
            self.assertEqual(adapter.max_retries.total, 0)
            https_adapter = session.get_adapter("https://example.com")
            self.assertIs(adapter, https_adapter)

            ConfigurableHandler.routes[("GET", "/health")] = (200, {}, {"status": "healthy"})
            client.check_health()
            client.check_health()
            self.assertIs(client.session, session)

        # Remote (non-loopback) host keeps trust_env=True
        remote = hexstrike_mcp.HexStrikeClient("https://example.com", lazy=True)
        try:
            self.assertTrue(remote.session.trust_env)
        finally:
            remote.close()

        # Context manager closes session
        with mock.patch.object(requests.Session, "close") as close_mock:
            with self._client():
                pass
            close_mock.assert_called_once()

    def test_http_error_400_preserves_server_json_and_sets_success_false(self):
        ConfigurableHandler.routes[("POST", "/api/files/create")] = (
            400,
            {},
            {"error": "Filename is required"},
        )
        with self._client() as client:
            res = client.safe_post("api/files/create", {})
        self.assertEqual(
            res,
            {"success": False, "status_code": 400, "error": "Filename is required"},
        )

    def test_http_error_401_includes_token_guidance_and_never_logs_secret(self):
        secret = "ultra-secret-bearer-token-9988"
        ConfigurableHandler.routes[("GET", "/api/telemetry")] = (
            401,
            {},
            {"error": "unauthorized"},
        )
        with self.assertLogs(hexstrike_mcp.logger, level=logging.DEBUG) as logs:
            with self._client(token=secret) as client:
                res = client.safe_get("api/telemetry")
        self.assertFalse(res["success"])
        self.assertEqual(res["status_code"], 401)
        self.assertIn("unauthorized", res["error"])
        self.assertIn("--token", res["error"])
        self.assertIn("HEXSTRIKE_TOKEN", res["error"])
        self.assertIn("HEXSTRIKE_API_TOKEN", res["error"])
        self.assertNotIn(secret, "\n".join(logs.output))

    def test_http_error_403_removed_and_disabled(self):
        ConfigurableHandler.routes[("POST", "/api/python/execute")] = (
            403,
            {},
            {"error": "/api/python/execute: arbitrary Python execution", "success": False},
        )
        ConfigurableHandler.routes[("POST", "/api/command")] = (
            403,
            {},
            {"error": "Shell execution disabled; start with --allow-shell", "success": False},
        )
        with self._client() as client:
            py_res = client.safe_post("api/python/execute", {"script": "print(1)"})
            cmd_res = client.safe_post("api/command", {"command": "echo hi"})
        self.assertEqual(py_res["status_code"], 403)
        self.assertFalse(py_res["success"])
        self.assertIn("arbitrary Python execution", py_res["error"])
        self.assertEqual(cmd_res["status_code"], 403)
        self.assertFalse(cmd_res["success"])
        self.assertIn("--allow-shell", cmd_res["error"])

    def test_http_error_404_preserves_unknown_tool_message(self):
        ConfigurableHandler.routes[("POST", "/api/tools/burpsuite")] = (
            404,
            {},
            {"error": "Unknown tool: burpsuite"},
        )
        with self._client() as client:
            res = client.safe_post("api/tools/burpsuite", {})
        self.assertEqual(res["status_code"], 404)
        self.assertFalse(res["success"])
        self.assertEqual(res["error"], "Unknown tool: burpsuite")

    def test_http_error_405_includes_allow_header(self):
        ConfigurableHandler.routes[("POST", "/api/error-handling/statistics")] = (
            405,
            {"Allow": "GET"},
            {"error": "Method not allowed", "success": False},
        )
        ConfigurableHandler.routes[("GET", "/api/tools/nmap")] = (
            405,
            {"Allow": "POST", "Content-Length": "0"},
            b"",
        )
        with self._client() as client:
            json_405 = client.safe_post("api/error-handling/statistics", {})
            empty_405 = client.safe_get("api/tools/nmap")
        self.assertEqual(json_405["status_code"], 405)
        self.assertFalse(json_405["success"])
        self.assertEqual(json_405["allow"], "GET")
        self.assertIn("GET", json_405["error"])
        self.assertEqual(empty_405["status_code"], 405)
        self.assertFalse(empty_405["success"])
        self.assertEqual(empty_405["allow"], "POST")
        self.assertIn("POST", empty_405["error"])

    def test_http_error_413_plain_text_body_clean_error(self):
        raw_text = "length limit exceeded " + ("X" * 500)
        ConfigurableHandler.routes[("POST", "/api/tools/nmap")] = (
            413,
            {"Content-Type": "text/plain; charset=utf-8"},
            raw_text,
        )
        with self._client() as client:
            res = client.safe_post("api/tools/nmap", {"target": "example.com"})
        self.assertEqual(res["status_code"], 413)
        self.assertFalse(res["success"])
        self.assertIn("Payload too large", res["error"])
        self.assertNotIn("XXXXXXXXXX", res["error"])
        self.assertNotIn("Traceback", res["error"])

    def test_http_error_415_unsupported_media_type(self):
        ConfigurableHandler.routes[("POST", "/api/tools/nmap")] = (
            415,
            {},
            {"error": "Content-Type must be application/json"},
        )
        with self._client() as client:
            res = client.safe_post("api/tools/nmap", {"target": "example.com"})
        self.assertEqual(res["status_code"], 415)
        self.assertFalse(res["success"])
        self.assertEqual(res["error"], "Content-Type must be application/json")

    def test_http_error_501_preserves_not_implemented_and_message(self):
        ConfigurableHandler.routes[("POST", "/api/intelligence/smart-scan")] = (
            501,
            {},
            {
                "error": "Not implemented in hexstrike-rs yet: /api/intelligence/smart-scan",
                "not_implemented": True,
                "success": False,
            },
        )
        with self._client() as client:
            res = client.safe_post("api/intelligence/smart-scan", {"target": "example.com"})
        self.assertEqual(res["status_code"], 501)
        self.assertFalse(res["success"])
        self.assertTrue(res["not_implemented"])
        self.assertIn("Not implemented in hexstrike-rs yet", res["error"])

    def test_non_json_200_and_500_bodies_handled_cleanly(self):
        ConfigurableHandler.routes[("GET", "/api/html200")] = (
            200,
            {"Content-Type": "text/html"},
            "<html><body>unexpected</body></html>",
        )
        ConfigurableHandler.routes[("GET", "/api/list200")] = (
            200,
            {},
            [1, 2, 3],
        )
        ConfigurableHandler.routes[("GET", "/api/text500")] = (
            500,
            {"Content-Type": "text/plain"},
            "internal boom",
        )
        with self._client() as client:
            r1 = client.safe_get("api/html200")
            r2 = client.safe_get("api/list200")
            r3 = client.safe_get("api/text500")
        self.assertFalse(r1["success"])
        self.assertEqual(r1["status_code"], 200)
        self.assertIn("invalid JSON", r1["error"])
        self.assertFalse(r2["success"])
        self.assertEqual(r2["status_code"], 200)
        self.assertIn("JSON object", r2["error"])
        self.assertFalse(r3["success"])
        self.assertEqual(r3["status_code"], 500)
        self.assertIn("500", r3["error"])
        self.assertIn("internal boom", r3["error"])

    def test_redirects_301_302_307_refused_with_status_code(self):
        target_hit = []

        def target_handler(*_args):
            target_hit.append(True)
            return 200, {}, {"status": "should-not-hit"}

        ConfigurableHandler.routes[("GET", "/redirect-target")] = target_handler
        for code in (301, 302, 307):
            ConfigurableHandler.routes[("GET", f"/r{code}")] = (
                code,
                {"Location": f"{self.url}/redirect-target"},
                b"",
            )
        with self._client() as client:
            for code in (301, 302, 307):
                res = client.safe_get(f"r{code}")
                self.assertFalse(res["success"])
                self.assertEqual(res["status_code"], code)
                self.assertIn("redirect refused", res["error"])
        self.assertEqual(target_hit, [])

    def test_retry_get_on_transient_connection_error_succeeds(self):
        sleeps = []
        ok_resp = mock.MagicMock(spec=requests.Response)
        ok_resp.status_code = 200
        ok_resp.content = b'{"ok": true}'
        ok_resp.json.return_value = {"ok": True}

        with self._client(max_retries=3, retry_backoff=0.1, sleep_fn=sleeps.append) as client:
            with mock.patch.object(
                client.session,
                "get",
                side_effect=[
                    requests.exceptions.ConnectionError("reset"),
                    requests.exceptions.ConnectTimeout("timed out"),
                    ok_resp,
                ],
            ) as get_mock:
                res = client.safe_get("api/telemetry")
        self.assertEqual(res, {"ok": True})
        self.assertEqual(get_mock.call_count, 3)
        self.assertEqual(sleeps, [0.1, 0.2])

    def test_retry_post_only_on_pre_send_connect_or_dns_failure(self):
        ok_resp = mock.MagicMock(spec=requests.Response)
        ok_resp.status_code = 200
        ok_resp.content = b'{"ok": true}'
        ok_resp.json.return_value = {"ok": True}

        cases = [
            ("ConnectionRefusedError", _make_pre_send_connection_error(ConnectionRefusedError("refused"))),
            (
                "NewConnectionError",
                _make_pre_send_connection_error(
                    urllib3_exceptions.NewConnectionError(mock.MagicMock(), "failed")
                ),
            ),
            (
                "ConnectTimeoutError",
                _make_pre_send_connection_error(
                    urllib3_exceptions.ConnectTimeoutError(mock.MagicMock(), "timeout")
                ),
            ),
            ("gaierror", _make_pre_send_connection_error(socket.gaierror("dns failed"))),
            ("ConnectTimeout", requests.exceptions.ConnectTimeout("connect timeout")),
        ]
        if hasattr(urllib3_exceptions, "NameResolutionError"):
            cases.append(
                (
                    "NameResolutionError",
                    _make_pre_send_connection_error(
                        urllib3_exceptions.NameResolutionError(
                            "bad.invalid", mock.MagicMock(), socket.gaierror("nope")
                        )
                    ),
                )
            )

        for label, exc in cases:
            with self.subTest(exc=label):
                sleeps = []
                with self._client(max_retries=3, retry_backoff=0.05, sleep_fn=sleeps.append) as client:
                    with mock.patch.object(
                        client.session, "post", side_effect=[exc, ok_resp]
                    ) as post_mock:
                        res = client.safe_post("api/tools/fake", {"target": "a"})
                self.assertEqual(res, {"ok": True})
                self.assertEqual(post_mock.call_count, 2)
                self.assertEqual(sleeps, [0.05])

    def test_never_retry_post_on_read_timeout_or_5xx_or_post_send_disconnect(self):
        # HTTP 500, 502, 503
        for code in (500, 502, 503):
            with self.subTest(status=code):
                ConfigurableHandler.recorded.clear()
                ConfigurableHandler.routes[("POST", f"/api/err/{code}")] = (
                    code,
                    {},
                    {"error": f"boom {code}"},
                )
                sleeps = []
                with self._client(max_retries=3, sleep_fn=sleeps.append) as client:
                    res = client.safe_post(f"api/err/{code}", {"a": 1})
                self.assertFalse(res["success"])
                self.assertEqual(res["status_code"], code)
                self.assertEqual(len(ConfigurableHandler.recorded), 1)
                self.assertEqual(sleeps, [])

        # ReadTimeout and post-send disconnects
        disconnect_cases = [
            ("ReadTimeout", requests.exceptions.ReadTimeout("read timed out")),
            (
                "RemoteDisconnected",
                requests.exceptions.ConnectionError(
                    urllib3_exceptions.ProtocolError(
                        "Connection aborted.", http.client.RemoteDisconnected("closed")
                    )
                ),
            ),
            (
                "ConnectionResetError",
                requests.exceptions.ConnectionError(
                    urllib3_exceptions.ProtocolError(
                        "Connection aborted.", ConnectionResetError("reset by peer")
                    )
                ),
            ),
        ]
        for label, exc in disconnect_cases:
            with self.subTest(exc=label):
                sleeps = []
                with self._client(max_retries=3, sleep_fn=sleeps.append) as client:
                    with mock.patch.object(client.session, "post", side_effect=exc) as post_mock:
                        res = client.safe_post("api/tools/fake", {"a": 1})
                self.assertFalse(res["success"])
                self.assertIsNone(res["status_code"])
                self.assertEqual(post_mock.call_count, 1)
                self.assertEqual(sleeps, [])

    def test_timeouts_health_vs_request(self):
        ok_resp = mock.MagicMock(spec=requests.Response)
        ok_resp.status_code = 200
        ok_resp.content = b'{"status": "healthy"}'
        ok_resp.json.return_value = {"status": "healthy"}

        with self._client(timeout=120, health_timeout=5) as client:
            with mock.patch.object(client.session, "get", return_value=ok_resp) as get_mock, \
                 mock.patch.object(client.session, "post", return_value=ok_resp) as post_mock:
                client.check_health()
                client.safe_get("api/telemetry")
                client.safe_post("api/cache/clear", {})
        self.assertEqual(get_mock.call_args_list[0].kwargs["timeout"], (5, 5))
        self.assertEqual(get_mock.call_args_list[1].kwargs["timeout"], (10, 120))
        self.assertEqual(post_mock.call_args_list[0].kwargs["timeout"], (10, 120))

    def test_cli_validation_and_token_precedence(self):
        bad_urls = [
            "ftp://127.0.0.1:8888",
            "http://:8888",
            "http://127.0.0.1:abc",
            "http://127.0.0.1:99999",
            "http://127.0.0.1:8888?foo=bar",
            "http://127.0.0.1:8888#frag",
            "http://127.0.0.1:8888 ",
            "http://127.0.0.1\n:8888",
        ]
        for url in bad_urls:
            with self.subTest(url=url):
                with self.assertRaises(ValueError):
                    hexstrike_mcp.validate_server_url(url)
                with contextlib.redirect_stderr(io.StringIO()):
                    with self.assertRaises(SystemExit):
                        hexstrike_mcp.parse_args(["--server", url])

        for flag in ("--timeout", "--health-timeout"):
            for bad in ("0", "-1", "nope"):
                with self.subTest(flag=flag, bad=bad):
                    with contextlib.redirect_stderr(io.StringIO()):
                        with self.assertRaises(SystemExit):
                            hexstrike_mcp.parse_args([flag, bad])

        args = hexstrike_mcp.parse_args(
            ["--server", "http://127.0.0.1:9000/", "--timeout", "42", "--health-timeout", "7", "--lazy", "--debug", "--token", "tok"]
        )
        self.assertEqual(args.server, "http://127.0.0.1:9000")
        self.assertEqual(args.timeout, 42)
        self.assertEqual(args.health_timeout, 7)
        self.assertTrue(args.lazy)
        self.assertTrue(args.debug)
        self.assertEqual(args.token, "tok")

        with mock.patch.dict(
            os.environ,
            {"HEXSTRIKE_TOKEN": "env-main", "HEXSTRIKE_API_TOKEN": "env-alt"},
            clear=False,
        ):
            self.assertEqual(hexstrike_mcp.resolve_token("cli"), "cli")
            self.assertEqual(hexstrike_mcp.resolve_token(None), "env-main")
        with mock.patch.dict(
            os.environ,
            {"HEXSTRIKE_TOKEN": "", "HEXSTRIKE_API_TOKEN": "env-alt"},
            clear=False,
        ):
            self.assertEqual(hexstrike_mcp.resolve_token(None), "env-alt")

    def test_stderr_only_logging_and_formatter_no_mutation(self):
        ConfigurableHandler.routes[("GET", "/health")] = (200, {}, {"status": "healthy", "version": "test"})
        ConfigurableHandler.routes[("GET", "/api/boom")] = (500, {}, {"error": "server error"})

        stdout_buf = io.StringIO()
        stderr_buf = io.StringIO()
        orig_level = hexstrike_mcp.logger.level
        stderr_handler = logging.StreamHandler(stderr_buf)
        formatter = hexstrike_mcp.ColoredFormatter("[MCP] %(levelname)s %(message)s")
        stderr_handler.setFormatter(formatter)

        record = logging.LogRecord(
            name="test",
            level=logging.INFO,
            pathname=__file__,
            lineno=1,
            msg="hello world",
            args=(),
            exc_info=None,
        )
        formatted = formatter.format(record)
        self.assertIn("hello world", formatted)
        self.assertEqual(record.msg, "hello world")

        with contextlib.redirect_stdout(stdout_buf), contextlib.redirect_stderr(stderr_buf):
            hexstrike_mcp.logger.addHandler(stderr_handler)
            try:
                hexstrike_mcp.logger.setLevel(logging.DEBUG)
                with self._client(lazy=False) as client:
                    client.safe_get("api/boom")
            finally:
                hexstrike_mcp.logger.removeHandler(stderr_handler)
                hexstrike_mcp.logger.setLevel(orig_level)

        self.assertEqual(stdout_buf.getvalue(), "")
        self.assertTrue(len(stderr_buf.getvalue()) > 0)

    def test_fastmcp_stub_recovers_tools_and_preserves_success_outputs(self):
        health_payload = {
            "status": "healthy",
            "version": "6.1.0",
            "total_tools_available": 10,
            "missing_essential_tools": ["sqlmap"],
        }
        ConfigurableHandler.routes[("GET", "/health")] = (200, {}, health_payload)
        ConfigurableHandler.routes[("GET", "/api/files/list")] = (
            200,
            {},
            {"success": True, "files": [{"name": "a.txt"}]},
        )
        ConfigurableHandler.routes[("POST", "/api/files/create")] = (
            200,
            {},
            {"success": True, "path": "/tmp/hexstrike_files/a.txt", "size": 3},
        )
        ConfigurableHandler.routes[("POST", "/api/command")] = (
            403,
            {},
            {"error": "Shell disabled", "success": False},
        )
        ConfigurableHandler.routes[("GET", "/api/error-handling/statistics")] = (
            200,
            {},
            {"success": True, "statistics": {"total_errors": 0}},
        )
        ConfigurableHandler.routes[("POST", "/api/error-handling/test-recovery")] = (
            501,
            {},
            {"error": "Not implemented in hexstrike-rs yet: /api/error-handling/test-recovery", "not_implemented": True},
        )
        ConfigurableHandler.routes[("POST", "/api/ai/generate_payload")] = (
            200,
            {},
            {"success": True, "ai_payload_generation": {"payload_count": 1, "test_cases": ["t"], "payloads": []}},
        )
        ConfigurableHandler.routes[("POST", "/api/tools/api_fuzzer")] = (
            200,
            {},
            {"success": True, "fuzzing_type": "endpoint_testing", "results": []},
        )
        ConfigurableHandler.routes[("POST", "/api/tools/paramspider")] = (
            200,
            {},
            {"success": True},
        )

        with self._client() as client:
            tools = _setup_tools(client)
            self.assertEqual(tools["server_health"](), health_payload)
            self.assertEqual(tools["list_files"](), {"success": True, "files": [{"name": "a.txt"}]})
            self.assertEqual(
                tools["create_file"]("a.txt", "abc"),
                {"success": True, "path": "/tmp/hexstrike_files/a.txt", "size": 3},
            )
            cmd_res = tools["execute_command"]("echo hi")
            self.assertFalse(cmd_res["success"])
            self.assertEqual(cmd_res["status_code"], 403)
            self.assertEqual(cmd_res["error"], "Shell disabled")
            self.assertEqual(
                tools["error_handling_statistics"](),
                {"success": True, "statistics": {"total_errors": 0}},
            )
            rec_res = tools["test_error_recovery"]("nmap")
            self.assertFalse(rec_res["success"])
            self.assertEqual(rec_res["status_code"], 501)
            self.assertTrue(rec_res["not_implemented"])

            # Previously broken self.<tool>() calls no longer raise NameError
            suite_res = tools["ai_generate_attack_suite"]("http://example.com", "xss")
            self.assertTrue(suite_res["success"])
            audit_res = tools["comprehensive_api_audit"]("http://example.com")
            self.assertTrue(audit_res["success"])

            # paramspider_discovery sends both output_file and output
            ConfigurableHandler.recorded.clear()
            tools["paramspider_discovery"]("example.com", output_file="out.txt")
            _, _, _, body = ConfigurableHandler.recorded[0]
            sent = json.loads(body.decode())
            self.assertEqual(sent["output_file"], "out.txt")
            self.assertEqual(sent["output"], "out.txt")

    def test_main_reuses_startup_health_without_double_probe(self):
        ConfigurableHandler.routes[("GET", "/health")] = (
            200,
            {},
            {
                "status": "healthy",
                "version": "6.1.0",
                "all_essential_tools_available": False,
                "missing_essential_tools": ["sqlmap"],
            },
        )
        fake_mcp = mock.MagicMock()
        with mock.patch.object(sys, "argv", ["hexstrike_mcp.py", "--server", self.url]), \
             mock.patch.object(hexstrike_mcp, "setup_mcp_server", return_value=fake_mcp):
            hexstrike_mcp.main()
        health_calls = [r for r in ConfigurableHandler.recorded if r[1] == "/health"]
        self.assertEqual(len(health_calls), 1)
        fake_mcp.run.assert_called_once()


if __name__ == "__main__":
    unittest.main()
