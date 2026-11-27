@echo off
setlocal enabledelayedexpansion
cd /d "%~dp0"
set "CP=lib\gson-2.13.1.jar"
for %%f in (lib\imageio\*.jar lib\javafx\win\*.jar) do set "CP=!CP!;%%f"
call kotlinc src\Main.kt src\CollectiveUi.kt src\Modrinth.kt src\ModResultCell.kt src\JavaLocator.kt src\AnimatedTree.kt src\MicrosoftAuth.kt src\ThemeManager.kt -cp "!CP!" -include-runtime -d launcher.new.jar
if errorlevel 1 exit /b 1
java -cp "launcher.new.jar;!CP!" MainKt --self-test
if errorlevel 1 exit /b 1
move /y launcher.new.jar launcher.jar >nul
