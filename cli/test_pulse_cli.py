import io
import json
import threading
import unittest
from contextlib import redirect_stdout
from http.server import BaseHTTPRequestHandler, HTTPServer

import pulse_cli as cli


class FormatTests(unittest.TestCase):
    def test_percent(self):
        self.assertEqual(cli.fmt_percent(None), "-")
        self.assertEqual(cli.fmt_percent(100), "100%")
        self.assertEqual(cli.fmt_percent(99.456), "99.46%")
        self.assertEqual(cli.fmt_percent(87.25), "87.2%")

    def test_ago(self):
        self.assertEqual(cli.fmt_ago(None), "never")
        self.assertEqual(cli.fmt_ago(100, now=130), "30s ago")
        self.assertEqual(cli.fmt_ago(0, now=7200), "2h ago")

    def test_duration(self):
        self.assertEqual(cli.fmt_duration(252), "4m 12s")
        self.assertEqual(cli.fmt_duration(90061), "1d 1h")

    def test_table_ignores_color_codes_for_width(self):
        style = cli.Style(True)
        out = cli.table([[style.green("UP"), "a"]], ["STATUS", "NAME"])
        first, second = out.splitlines()
        self.assertEqual(first.index("NAME"), 8)
        self.assertIn("\033[32mUP\033[0m" + " " * 6 + "a", second)


MONITORS = [
    {"id": 1, "name": "site", "status": "up", "uptime_24h": 100.0, "last_latency_ms": 120, "last_check_at": None},
    {"id": 2, "name": "db", "status": "down", "uptime_24h": 80.0, "last_latency_ms": None, "last_check_at": None},
]


class FakeServer(BaseHTTPRequestHandler):
    requests: list = []

    def log_message(self, *args):
        pass

    def _send(self, code, body=None):
        raw = b"" if body is None else json.dumps(body).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def do_GET(self):
        FakeServer.requests.append(("GET", self.path, self.headers.get("Authorization")))
        if self.path == "/api/monitors":
            self._send(200, MONITORS)
        else:
            self._send(404, {"error": "monitor not found"})

    def do_POST(self):
        length = int(self.headers.get("Content-Length", 0))
        body = json.loads(self.rfile.read(length))
        FakeServer.requests.append(("POST", self.path, body))
        self._send(201, {"id": 7, **body})


class ClientTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = HTTPServer(("127.0.0.1", 0), FakeServer)
        cls.url = f"http://127.0.0.1:{cls.server.server_address[1]}"
        threading.Thread(target=cls.server.serve_forever, daemon=True).start()

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()

    def run_cli(self, *args):
        buf = io.StringIO()
        with redirect_stdout(buf):
            code = cli.main(["--url", self.url, *args])
        return code, buf.getvalue()

    def test_status_exits_1_when_something_is_down(self):
        code, out = self.run_cli("status")
        self.assertEqual(code, 1)
        self.assertIn("site", out)
        self.assertIn("1 down", out)

    def test_add_sends_only_given_fields(self):
        FakeServer.requests.clear()
        code, out = self.run_cli("add", "SSH", "example.com:22", "--tcp")
        self.assertEqual(code, 0)
        method, path, body = FakeServer.requests[-1]
        self.assertEqual((method, path), ("POST", "/api/monitors"))
        self.assertEqual(body, {"name": "SSH", "kind": "tcp", "target": "example.com:22"})
        self.assertIn("added #7", out)

    def test_token_is_sent_as_bearer(self):
        FakeServer.requests.clear()
        self.run_cli("--token", "abc", "status")
        self.assertEqual(FakeServer.requests[-1][2], "Bearer abc")

    def test_server_error_message_is_shown(self):
        client = cli.Client(self.url)
        with self.assertRaisesRegex(cli.PulseError, "monitor not found"):
            client.checks(99, 5)

    def test_unreachable_server(self):
        client = cli.Client("http://127.0.0.1:1", timeout=2)
        with self.assertRaisesRegex(cli.PulseError, "can't reach"):
            client.monitors()


if __name__ == "__main__":
    unittest.main()
