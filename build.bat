@echo off
setlocal
cd /d "%~dp0"

cargo test --locked --offline
if errorlevel 1 exit /b 1

cargo build --release --locked --offline
if errorlevel 1 exit /b 1

start /wait /b "" target\release\collective-launcher.exe --self-test
if errorlevel 1 exit /b 1

copy /y target\release\collective-launcher.exe collective-launcher.new.exe >nul
if errorlevel 1 exit /b 1

move /y collective-launcher.new.exe collective-launcher.exe >nul
if errorlevel 1 exit /b 1

echo Build OK: collective-launcher.exe
