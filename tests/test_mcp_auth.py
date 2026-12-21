#!/usr/bin/env python3
"""Verify Authorization: Bearer header handling and token secrecy in hexstrike_mcp.py."""
import json
import logging
import os
import sys
import threading
import types
import unittest
from http.server import BaseHTTPRequestHandler, HTTPServer
from unittest import mock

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


class RecordingHandler(BaseHTTPRequestHandler):
    recorded = []

    def _reply(self):
        length = int(self.headers.get("Content-Length", "0"))
        if length:
            self.rfile.read(length)
        self.__class__.recorded.append(
            (self.command, self.path, self.headers.get("Authorization"))
        )
        body = json.dumps({"status": "healthy", "version": "test"}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        self._reply()

    def do_POST(self):
        self._reply()

    def log_message(self, format, *args):
        pass


class McpAuthTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = HTTPServer(("127.0.0.1", 0), RecordingHandler)
        cls.url = f"http://127.0.0.1:{cls.server.server_port}"
        cls.thread = threading.Thread(target=cls.server.serve_forever, daemon=True)
        cls.thread.start()

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()

    def setUp(self):
        RecordingHandler.recorded.clear()

    def test_token_sent_on_health_get_and_post_and_never_logged(self):
        secret = "super-secret-token-value-12345"
        with self.assertLogs(hexstrike_mcp.logger, level=logging.DEBUG) as logs:
            client = hexstrike_mcp.HexStrikeClient(self.url, token=secret, lazy=False)
            client.safe_get("api/telemetry")
            client.safe_post("api/tools/fake", {"target": "example.com"})
        self.assertEqual(
            RecordingHandler.recorded,
            [
                ("GET", "/health", f"Bearer {secret}"),
                ("GET", "/api/telemetry", f"Bearer {secret}"),
                ("POST", "/api/tools/fake", f"Bearer {secret}"),
            ],
        )
        joined = "\n".join(logs.output)
        self.assertNotIn(secret, joined)

    def test_no_header_when_token_absent(self):
        client = hexstrike_mcp.HexStrikeClient(self.url, lazy=False)
        client.safe_get("api/telemetry")
        self.assertEqual(
            RecordingHandler.recorded,
            [
                ("GET", "/health", None),
                ("GET", "/api/telemetry", None),
            ],
        )

    def test_token_precedence_cli_then_hexstrike_token_then_api_token(self):
        env = {
            "HEXSTRIKE_TOKEN": "from-hexstrike-token",
            "HEXSTRIKE_API_TOKEN": "from-api-token",
        }
        with mock.patch.dict(os.environ, env, clear=False):
            self.assertEqual(hexstrike_mcp.resolve_token("from-cli"), "from-cli")
            self.assertEqual(hexstrike_mcp.resolve_token(None), "from-hexstrike-token")
            self.assertEqual(hexstrike_mcp.resolve_token(""), "from-hexstrike-token")
        with mock.patch.dict(os.environ, {"HEXSTRIKE_TOKEN": "", "HEXSTRIKE_API_TOKEN": "from-api-token"}, clear=False):
            self.assertEqual(hexstrike_mcp.resolve_token(None), "from-api-token")
        with mock.patch.dict(os.environ, {"HEXSTRIKE_TOKEN": "", "HEXSTRIKE_API_TOKEN": ""}, clear=False):
            self.assertIsNone(hexstrike_mcp.resolve_token(None))
        with mock.patch.object(sys, "argv", ["hexstrike_mcp.py", "--token", "cli-arg"]):
            args = hexstrike_mcp.parse_args()
            self.assertEqual(args.token, "cli-arg")


if __name__ == "__main__":
    unittest.main()
