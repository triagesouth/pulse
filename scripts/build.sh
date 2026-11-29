#!/usr/bin/env sh
# Builds server, dashboard and CLI into ./dist (Linux / macOS).
# The tray app is Windows-only and skipped here.
set -eu
cd "$(dirname "$0")/.."

echo "web..."
(cd web && npm ci && npm run build)

echo "server..."
cargo build --release --manifest-path server/Cargo.toml

mkdir -p dist/web
cp server/target/release/pulse-server dist/
cp -r web/dist/. dist/web/
cp cli/pulse_cli.py dist/

echo "done. start with: cd dist && PULSE_WEB_DIR=web ./pulse-server"
