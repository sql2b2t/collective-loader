@echo off
setlocal
cd /d "%~dp0"

if exist collective-launcher.exe goto installed
if exist target\release\collective-launcher.exe goto built
echo collective-launcher.exe not found. Run "cargo build --release" first.
pause
exit /b 1

:installed
start /wait "" "%~dp0collective-launcher.exe" %*
exit /b %errorlevel%

:built
start /wait "" "%~dp0target\release\collective-launcher.exe" %*
exit /b %errorlevel%
