# Builds everything into ./dist (Windows).
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

Write-Host "web..."
Push-Location web
npm ci
npm run build
Pop-Location

Write-Host "server..."
cargo build --release --manifest-path server/Cargo.toml

Write-Host "tray..."
dotnet publish tray/PulseTray.csproj -c Release -o dist/tray

New-Item -ItemType Directory -Force dist/web | Out-Null
Copy-Item server/target/release/pulse-server.exe dist/
Copy-Item -Recurse -Force web/dist/* dist/web/
Copy-Item cli/pulse_cli.py dist/

Write-Host "done. start with: cd dist; `$env:PULSE_WEB_DIR='web'; .\pulse-server.exe"
