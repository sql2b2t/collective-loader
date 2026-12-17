@echo off
setlocal
cd /d "%~dp0"

if exist target\release\collective-loader.exe goto built
if exist collective-loader.exe goto installed
echo collective-loader.exe not found. Run "cargo build --release" first.
pause
exit /b 1

:installed
start /wait "" "%~dp0collective-loader.exe" %*
exit /b %errorlevel%

:built
start /wait "" "%~dp0target\release\collective-loader.exe" %*
exit /b %errorlevel%
