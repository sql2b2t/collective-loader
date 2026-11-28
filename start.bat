@echo off
setlocal
cd /d "%~dp0"

if exist collective-launcher.exe (
  collective-launcher.exe %*
  exit /b %errorlevel%
)
if exist target\release\collective-launcher.exe (
  target\release\collective-launcher.exe %*
  exit /b %errorlevel%
)

echo collective-launcher.exe not found. Run build.bat first.
pause
exit /b 1
