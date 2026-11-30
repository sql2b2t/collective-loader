@echo off
setlocal
cd /d "%~dp0"

if exist collective-launcher.exe (
  start /wait "" "%~dp0collective-launcher.exe" %*
  exit /b %errorlevel%
)
if exist target\release\collective-launcher.exe (
  start /wait "" "%~dp0target\release\collective-launcher.exe" %*
  exit /b %errorlevel%
)

echo collective-launcher.exe not found. Run "cargo build --release" first.
pause
exit /b 1
