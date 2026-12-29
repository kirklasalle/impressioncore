@echo off
REM Build & test script for standalone Rust + C++20 `impression-avatar.exe`
REM Strictly pins CARGO_HOME, CARGO_TARGET_DIR, and TEMP to G:\ImpressionCore_Runtime (0 bytes on C:\).

setlocal EnableExtensions
cd /d "%~dp0"

if exist "G:\" (
    set "RUNTIME_ROOT=G:\ImpressionCore_Runtime"
) else (
    set "RUNTIME_ROOT=d:\Projects\impressioncore\.runtime_scratch"
)

if not exist "%RUNTIME_ROOT%\cargo_home" mkdir "%RUNTIME_ROOT%\cargo_home"
if not exist "%RUNTIME_ROOT%\cargo_target" mkdir "%RUNTIME_ROOT%\cargo_target"
if not exist "%RUNTIME_ROOT%\temp" mkdir "%RUNTIME_ROOT%\temp"

set "IMPRESSIONCORE_RUNTIME_ROOT=%RUNTIME_ROOT%"
set "CARGO_TARGET_DIR=%RUNTIME_ROOT%\cargo_target"
set "TEMP=%RUNTIME_ROOT%\temp"
set "TMP=%RUNTIME_ROOT%\temp"

echo [NATIVE-BUILD] Scratch and Cargo target pinned to: %CARGO_TARGET_DIR%
cargo test --workspace
if %ERRORLEVEL% NEQ 0 (
    echo [NATIVE-BUILD] cargo test FAILED with code %ERRORLEVEL%
    exit /b %ERRORLEVEL%
)

cargo build --release -p impression-avatar
if %ERRORLEVEL% NEQ 0 (
    echo [NATIVE-BUILD] cargo build --release FAILED with code %ERRORLEVEL%
    exit /b %ERRORLEVEL%
)

copy /Y "%CARGO_TARGET_DIR%\release\impression-avatar.exe" "d:\Projects\impressioncore\bin\impression-avatar.exe" >nul
echo [NATIVE-BUILD] SUCCESS! Standalone executable installed at: d:\Projects\impressioncore\bin\impression-avatar.exe
exit /b 0
