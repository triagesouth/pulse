# Pulse

A small self-hosted uptime monitor. It checks your websites and servers every few seconds or minutes, keeps the history in SQLite and pings you on Discord when something goes down (and again when it's back).

![Pulse dashboard](docs/screenshot.png)

One binary and a SQLite file, no extra database or containers needed. Runs fine on a spare machine or a small VPS.

## Quick start (Windows)

Double-click `start.bat`. The first run builds everything, which takes a few minutes.

It asks for a password. You need it to add, pause or delete monitors (in the dashboard under "Token", or as `PULSE_TOKEN` for the CLI). Press Enter to skip it if you're the only one using the PC.

## What's in here

| Folder | Language | What it does |
| --- | --- | --- |
| `server/` | Rust | Runs the checks, stores results, opens/closes incidents, sends Discord alerts and serves the REST API + dashboard |
| `web/` | TypeScript | Dashboard: status, uptime bars for 1h / 24h / 7d, latency, incidents, add/pause/delete monitors |
| `cli/` | Python | `pulse` command for the terminal and for scripts (exit code 1 if something is down) |
| `tray/` | C# | Windows tray icon that turns red when a monitor is down |

## Checks

- **HTTP(S)**: any status 2xx/3xx counts as up, or a specific status you set. Optionally the page has to contain a keyword.
- **TCP**: can a connection to `host:port` be opened (databases, SSH, game servers...).

A monitor only counts as down after 2 failed checks in a row, so a single dropped request doesn't wake you up.

## Running it

You need Rust, Node.js and (for the tray app) the .NET 10 SDK.

```powershell
./scripts/build.ps1     # Windows
./scripts/build.sh      # Linux / macOS (without tray app)
```

Then start the server from the `dist` folder:

```powershell
cd dist
$env:PULSE_WEB_DIR = "web"
./pulse-server.exe
```

Open http://127.0.0.1:7070 and add your first monitor.

### Settings

Everything is configured with environment variables:

| Variable | Default | |
| --- | --- | --- |
| `PULSE_ADDR` | `127.0.0.1:7070` | address to listen on, use `0.0.0.0:7070` to reach it from other devices |
| `PULSE_DB` | `pulse.db` | SQLite file |
| `PULSE_WEB_DIR` | `web/dist` | folder with the built dashboard |
| `PULSE_TOKEN` | - | if set, adding/changing/deleting monitors needs `Authorization: Bearer <token>` |
| `PULSE_DISCORD_WEBHOOK` | - | Discord webhook URL for alerts |
| `PULSE_RETENTION_DAYS` | `30` | how long check results are kept |
| `PULSE_LOG` | `info` | log level |

Set a token as soon as the server is reachable from outside your machine.

## CLI

```sh
python cli/pulse_cli.py status
python cli/pulse_cli.py add "Website" https://example.com --every 60 --keyword "Welcome"
python cli/pulse_cli.py add "Database" db.local:5432 --tcp
python cli/pulse_cli.py incidents
python cli/pulse_cli.py watch
```

`pip install ./cli` installs it as `pulse`. It reads `PULSE_URL` and `PULSE_TOKEN` from the environment.

Because `status` exits with 1 when a monitor is down, it works in cron jobs or CI:

```sh
pulse status > /dev/null || echo "something is down"
```

## Tray app

```powershell
PulseTray.exe http://127.0.0.1:7070
```

Green dot = all up, red = something is down, grey = server not reachable. Left click opens the dashboard, right click has "Start with Windows".

## API

| Method | Path | |
| --- | --- | --- |
| GET | `/api/summary` | counts of up/down/pending/paused |
| GET | `/api/monitors` | all monitors with status and uptime |
| POST | `/api/monitors` | `{ "name", "kind": "http" \| "tcp", "target", "interval_secs"?, "timeout_ms"?, "expected_status"?, "keyword"? }` |
| GET / PATCH / DELETE | `/api/monitors/{id}` | PATCH takes `name`, `interval_secs`, `timeout_ms`, `paused` |
| GET | `/api/monitors/{id}/checks?limit=50` | latest check results |
| GET | `/api/monitors/{id}/history?hours=24&buckets=48` | results grouped into time buckets |
| GET | `/api/incidents?limit=20` | outages, newest first |

## Tests

```sh
cd server && cargo test
cd cli && python -m unittest
cd web && npm run typecheck
```

## License

MIT
