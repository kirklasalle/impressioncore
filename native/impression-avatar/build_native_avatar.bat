@echo off
REM Build & test script for standalone Rust + C++20 `impression-avatar.exe`
REM Strictly pins CARGO_HOME, CARGO_TARGET_DIR, TEMP, RUSTC, and RUSTDOC to prevent any C:\ writes.

setlocal EnableExtensions
cd /d "%~dp0"
for %%I in ("%~dp0..\..") do set "REPO_ROOT=%%~fI"

if exist "G:\" (
    set "RUNTIME_ROOT=G:\ImpressionCore_Runtime"
) else (
    set "RUNTIME_ROOT=%REPO_ROOT%\.runtime_scratch"
)

if not exist "%RUNTIME_ROOT%\cargo_home" mkdir "%RUNTIME_ROOT%\cargo_home"
if not exist "%RUNTIME_ROOT%\cargo_target" mkdir "%RUNTIME_ROOT%\cargo_target"
if not exist "%RUNTIME_ROOT%\temp" mkdir "%RUNTIME_ROOT%\temp"

set "CARGO_EXE="
for /f "delims=" %%C in ('rustup which cargo 2^>nul') do if not defined CARGO_EXE set "CARGO_EXE=%%C"
for /f "delims=" %%R in ('rustup which rustc 2^>nul') do if not defined RUSTC set "RUSTC=%%R"
for /f "delims=" %%D in ('rustup which rustdoc 2^>nul') do if not defined RUSTDOC set "RUSTDOC=%%D"
if not defined CARGO_EXE set "CARGO_EXE=cargo"

set "IMPRESSIONCORE_RUNTIME_ROOT=%RUNTIME_ROOT%"
set "CARGO_HOME=%RUNTIME_ROOT%\cargo_home"
set "CARGO_TARGET_DIR=%RUNTIME_ROOT%\cargo_target"
set "TEMP=%RUNTIME_ROOT%\temp"
set "TMP=%RUNTIME_ROOT%\temp"

echo [NATIVE-BUILD] Scratch and Cargo target pinned to: %CARGO_TARGET_DIR%
"%CARGO_EXE%" test --workspace
if %ERRORLEVEL% NEQ 0 (
    echo [NATIVE-BUILD] cargo test FAILED with code %ERRORLEVEL%
    exit /b %ERRORLEVEL%
)

"%CARGO_EXE%" build --release -p impression-avatar
if %ERRORLEVEL% NEQ 0 (
    echo [NATIVE-BUILD] cargo build --release FAILED with code %ERRORLEVEL%
    exit /b %ERRORLEVEL%
)

if not exist "%REPO_ROOT%\bin" mkdir "%REPO_ROOT%\bin"
copy /Y "%CARGO_TARGET_DIR%\release\impression-avatar.exe" "%REPO_ROOT%\bin\impression-avatar.exe" >nul
echo [NATIVE-BUILD] SUCCESS! Standalone executable installed at: %REPO_ROOT%\bin\impression-avatar.exe
exit /b 0
