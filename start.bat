@echo off
setlocal
cd /d "%~dp0"

if exist collective-launcher.exe (
  start "" "%~dp0collective-launcher.exe" %*
  exit /b 0
)
if exist target\release\collective-launcher.exe (
  start "" "%~dp0target\release\collective-launcher.exe" %*
  exit /b 0
)

echo collective-launcher.exe not found. Run build.bat first.
pause
exit /b 1
