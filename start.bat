@echo off
setlocal
cd /d "%~dp0"
set "JAVA=java"
if defined JAVA_HOME if exist "%JAVA_HOME%\bin\java.exe" set "JAVA=%JAVA_HOME%\bin\java.exe"
set "ARCH="
for /f "tokens=3" %%a in ('"%JAVA%" -XshowSettings:properties -version 2^>^&1 ^| findstr /r /c:"os.arch ="') do set "ARCH=%%a"
if /I not "%ARCH%"=="amd64" if /I not "%ARCH%"=="x86_64" (
  echo Windows x64 Java 21 or later is required. Detected Java architecture: %ARCH%
  pause
  exit /b 1
)
"%JAVA%" -cp "launcher.jar;lib\gson-2.13.1.jar;lib\imageio\*;lib\javafx\win\*" MainKt %*
if errorlevel 1 pause
