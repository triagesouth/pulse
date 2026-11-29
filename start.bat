@echo off
setlocal
cd /d "%~dp0"
title Pulse

if not exist "dist\pulse-server.exe" (
    echo First start: building Pulse, this takes a few minutes...
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build.ps1 || goto :fail
)

rem Asks for a password without showing it. Empty means no password.
set "PULSE_TOKEN="
echo.
echo Choose a password for making changes (press Enter for none):
for /f "usebackq delims=" %%p in (`powershell -NoProfile -Command "$s = Read-Host 'Password' -AsSecureString; [Runtime.InteropServices.Marshal]::PtrToStringBSTR([Runtime.InteropServices.Marshal]::SecureStringToBSTR($s))"`) do set "PULSE_TOKEN=%%p"
if defined PULSE_TOKEN (echo Password set.) else (echo No password, anyone on this PC can make changes.)

set "PULSE_WEB_DIR=web"
cd dist

rem Open the dashboard and the tray icon once the server is up.
start "" /b powershell -NoProfile -Command "Start-Sleep 2; Start-Process 'http://127.0.0.1:7070'"
if exist "tray\PulseTray.exe" start "" "tray\PulseTray.exe" http://127.0.0.1:7070

echo.
echo Dashboard: http://127.0.0.1:7070
echo Close this window to stop Pulse.
echo.
.\pulse-server.exe
goto :eof

:fail
echo.
echo Something went wrong, see the messages above.
pause
