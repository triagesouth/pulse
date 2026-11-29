"""Command line client for a Pulse server.

Only uses the standard library, so it runs anywhere Python 3.9+ is installed.

    pulse status                 # exit code 1 if something is down
    pulse add "My site" https://example.com --every 60
    pulse add "SSH" myserver.com:22 --tcp
    pulse pause 3
    pulse checks 3 -n 50
    pulse watch
"""

from __future__ import annotations

import argparse
import json
import os
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from typing import Any

__version__ = "0.1.0"

DEFAULT_URL = "http://127.0.0.1:7070"


class PulseError(Exception):
    pass


class Client:
    def __init__(self, base_url: str, token: str | None = None, timeout: float = 10.0) -> None:
        self.base_url = base_url.rstrip("/")
        self.token = token
        self.timeout = timeout

    def request(self, method: str, path: str, body: dict[str, Any] | None = None) -> Any:
        data = None if body is None else json.dumps(body).encode()
        req = urllib.request.Request(self.base_url + path, data=data, method=method)
        req.add_header("Accept", "application/json")
        if data is not None:
            req.add_header("Content-Type", "application/json")
        if self.token:
            req.add_header("Authorization", f"Bearer {self.token}")
        try:
            with urllib.request.urlopen(req, timeout=self.timeout) as resp:
                raw = resp.read()
        except urllib.error.HTTPError as e:
            raise PulseError(_error_message(e)) from None
        except (urllib.error.URLError, TimeoutError, ConnectionError) as e:
            reason = getattr(e, "reason", e)
            raise PulseError(f"can't reach {self.base_url} ({reason})") from None
        return json.loads(raw) if raw else None

    def monitors(self) -> list[dict[str, Any]]:
        return self.request("GET", "/api/monitors")

    def incidents(self, limit: int) -> list[dict[str, Any]]:
        return self.request("GET", f"/api/incidents?limit={limit}")

    def checks(self, monitor_id: int, limit: int) -> list[dict[str, Any]]:
        return self.request("GET", f"/api/monitors/{monitor_id}/checks?limit={limit}")

    def add(self, **fields: Any) -> dict[str, Any]:
        return self.request("POST", "/api/monitors", {k: v for k, v in fields.items() if v is not None})

    def update(self, monitor_id: int, **fields: Any) -> dict[str, Any]:
        return self.request("PATCH", f"/api/monitors/{monitor_id}", fields)

    def delete(self, monitor_id: int) -> None:
        self.request("DELETE", f"/api/monitors/{monitor_id}")


def _error_message(e: urllib.error.HTTPError) -> str:
    try:
        return json.loads(e.read()).get("error") or f"HTTP {e.code}"
    except (ValueError, AttributeError):
        return f"HTTP {e.code}"


# ---------- output ----------

class Style:
    def __init__(self, enabled: bool) -> None:
        self.enabled = enabled

    def _wrap(self, code: str, text: str) -> str:
        return f"\033[{code}m{text}\033[0m" if self.enabled else text

    def green(self, t: str) -> str:
        return self._wrap("32", t)

    def red(self, t: str) -> str:
        return self._wrap("31", t)

    def yellow(self, t: str) -> str:
        return self._wrap("33", t)

    def dim(self, t: str) -> str:
        return self._wrap("2", t)

    def bold(self, t: str) -> str:
        return self._wrap("1", t)


def use_color(stream: Any) -> bool:
    if os.environ.get("NO_COLOR") or not hasattr(stream, "isatty") or not stream.isatty():
        return False
    if os.name == "nt":
        os.system("")  # turns on ANSI escape handling in older Windows consoles
    return True


def fmt_percent(value: float | None) -> str:
    if value is None:
        return "-"
    if value == 100:
        return "100%"
    return f"{value:.2f}%" if value >= 99 else f"{value:.1f}%"


def fmt_ms(value: float | None) -> str:
    return "-" if value is None else f"{round(value)} ms"


def fmt_ago(ts: int | None, now: float | None = None) -> str:
    if ts is None:
        return "never"
    secs = max(0, int((now if now is not None else time.time()) - ts))
    for unit, size in (("d", 86400), ("h", 3600), ("m", 60)):
        if secs >= size:
            return f"{secs // size}{unit} ago"
    return f"{secs}s ago"


def fmt_duration(secs: float) -> str:
    s = max(0, int(secs))
    d, h, m = s // 86400, s % 86400 // 3600, s % 3600 // 60
    if d:
        return f"{d}d {h}h"
    if h:
        return f"{h}h {m}m"
    if m:
        return f"{m}m {s % 60}s"
    return f"{s}s"


def status_badge(status: str, style: Style) -> str:
    label = status.upper().ljust(7)
    return {
        "up": style.green,
        "down": style.red,
        "pending": style.yellow,
    }.get(status, style.dim)(label)


def table(rows: list[list[str]], headers: list[str]) -> str:
    """Left-aligned plain-text table. Width is measured without ANSI codes."""

    def visible(s: str) -> int:
        out, skip = 0, False
        for ch in s:
            if ch == "\033":
                skip = True
            elif skip and ch == "m":
                skip = False
            elif not skip:
                out += 1
        return out

    widths = [max(visible(r[i]) for r in [headers, *rows]) for i in range(len(headers))]
    lines = []
    for r in [headers, *rows]:
        cells = [c + " " * (w - visible(c)) for c, w in zip(r, widths)]
        lines.append("  ".join(cells).rstrip())
    return "\n".join(lines)


def render_status(monitors: list[dict[str, Any]], style: Style) -> str:
    if not monitors:
        return "No monitors yet. Add one with: pulse add NAME TARGET"
    rows = [
        [
            str(m["id"]),
            status_badge(m["status"], style),
            m["name"],
            fmt_percent(m.get("uptime_24h")),
            fmt_ms(m.get("last_latency_ms")),
            style.dim(fmt_ago(m.get("last_check_at"))),
        ]
        for m in monitors
    ]
    down = sum(1 for m in monitors if m["status"] == "down")
    footer = style.red(f"\n{down} down") if down else style.green("\nall good")
    return table(rows, ["ID", "STATUS", "NAME", "24H", "LATENCY", "CHECKED"]) + footer


# ---------- commands ----------

def cmd_status(client: Client, args: argparse.Namespace, style: Style) -> int:
    monitors = client.monitors()
    if args.json:
        print(json.dumps(monitors, indent=2))
    else:
        print(render_status(monitors, style))
    return 1 if any(m["status"] == "down" for m in monitors) else 0


def cmd_watch(client: Client, args: argparse.Namespace, style: Style) -> int:
    try:
        while True:
            try:
                out = render_status(client.monitors(), style)
            except PulseError as e:
                out = style.red(str(e))
            stamp = time.strftime("%H:%M:%S")
            sys.stdout.write("\033[2J\033[H" if style.enabled else "\n")
            print(style.dim(f"pulse watch · {client.base_url} · {stamp} · Ctrl+C to quit\n"))
            print(out)
            time.sleep(args.interval)
    except KeyboardInterrupt:
        return 0


def cmd_add(client: Client, args: argparse.Namespace, style: Style) -> int:
    m = client.add(
        name=args.name,
        kind="tcp" if args.tcp else "http",
        target=args.target,
        interval_secs=args.every,
        timeout_ms=args.timeout,
        keyword=args.keyword,
        expected_status=args.expect,
    )
    print(f"{style.green('added')} #{m['id']} {m['name']} ({m['target']})")
    return 0


def cmd_remove(client: Client, args: argparse.Namespace, style: Style) -> int:
    if not args.yes:
        answer = input(f"Delete monitor #{args.id} and its history? [y/N] ").strip().lower()
        if answer not in ("y", "yes"):
            print("cancelled")
            return 1
    client.delete(args.id)
    print(f"{style.red('deleted')} #{args.id}")
    return 0


def cmd_pause(client: Client, args: argparse.Namespace, style: Style) -> int:
    paused = args.command == "pause"
    m = client.update(args.id, paused=paused)
    print(f"{style.yellow('paused') if paused else style.green('resumed')} #{m['id']} {m['name']}")
    return 0


def cmd_checks(client: Client, args: argparse.Namespace, style: Style) -> int:
    checks = client.checks(args.id, args.n)
    if args.json:
        print(json.dumps(checks, indent=2))
        return 0
    rows = [
        [
            time.strftime("%Y-%m-%d %H:%M:%S", time.localtime(c["ts"])),
            style.green("ok") if c["ok"] else style.red("fail"),
            fmt_ms(c.get("latency_ms")),
            c.get("error") or (f"HTTP {c['status_code']}" if c.get("status_code") else ""),
        ]
        for c in checks
    ]
    print(table(rows, ["TIME", "RESULT", "LATENCY", "DETAILS"]) if rows else "No checks yet.")
    return 0


def cmd_incidents(client: Client, args: argparse.Namespace, style: Style) -> int:
    incidents = client.incidents(args.n)
    if args.json:
        print(json.dumps(incidents, indent=2))
        return 0
    if not incidents:
        print("No incidents.")
        return 0
    now = time.time()
    rows = []
    for i in incidents:
        ongoing = i["ended_at"] is None
        length = fmt_duration((now if ongoing else i["ended_at"]) - i["started_at"])
        rows.append(
            [
                time.strftime("%Y-%m-%d %H:%M", time.localtime(i["started_at"])),
                i["monitor_name"],
                style.red(f"ongoing ({length})") if ongoing else length,
                i["reason"],
            ]
        )
    print(table(rows, ["STARTED", "MONITOR", "DURATION", "REASON"]))
    return 0


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(prog="pulse", description="Talk to a Pulse uptime server.")
    p.add_argument("--url", default=os.environ.get("PULSE_URL", DEFAULT_URL), help="server URL (env: PULSE_URL)")
    p.add_argument("--token", default=os.environ.get("PULSE_TOKEN"), help="API token (env: PULSE_TOKEN)")
    p.add_argument("--version", action="version", version=f"%(prog)s {__version__}")
    sub = p.add_subparsers(dest="command")

    s = sub.add_parser("status", help="show all monitors (exit code 1 if one is down)")
    s.add_argument("--json", action="store_true")
    s.set_defaults(func=cmd_status)

    w = sub.add_parser("watch", help="live status in the terminal")
    w.add_argument("--interval", type=float, default=5, help="seconds between refreshes")
    w.set_defaults(func=cmd_watch)

    a = sub.add_parser("add", help="add a monitor")
    a.add_argument("name")
    a.add_argument("target", help="URL for http, host:port for tcp")
    a.add_argument("--tcp", action="store_true", help="check a TCP port instead of a URL")
    a.add_argument("--every", type=int, metavar="SECONDS", help="check interval (default 60)")
    a.add_argument("--timeout", type=int, metavar="MS", help="timeout in milliseconds (default 10000)")
    a.add_argument("--keyword", help="page must contain this text")
    a.add_argument("--expect", type=int, metavar="CODE", help="expected HTTP status")
    a.set_defaults(func=cmd_add)

    r = sub.add_parser("rm", help="delete a monitor")
    r.add_argument("id", type=int)
    r.add_argument("-y", "--yes", action="store_true", help="don't ask")
    r.set_defaults(func=cmd_remove)

    for name in ("pause", "resume"):
        x = sub.add_parser(name, help=f"{name} a monitor")
        x.add_argument("id", type=int)
        x.set_defaults(func=cmd_pause)

    c = sub.add_parser("checks", help="recent checks of a monitor")
    c.add_argument("id", type=int)
    c.add_argument("-n", type=int, default=20)
    c.add_argument("--json", action="store_true")
    c.set_defaults(func=cmd_checks)

    i = sub.add_parser("incidents", help="recent outages")
    i.add_argument("-n", type=int, default=10)
    i.add_argument("--json", action="store_true")
    i.set_defaults(func=cmd_incidents)

    return p


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    if args.command is None:
        args = parser.parse_args([*(argv or sys.argv[1:]), "status"])

    style = Style(use_color(sys.stdout))
    client = Client(args.url, args.token)
    try:
        return args.func(client, args, style)
    except PulseError as e:
        print(f"{style.red('error:')} {e}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
