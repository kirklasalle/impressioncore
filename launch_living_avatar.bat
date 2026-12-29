@echo off
setlocal EnableExtensions

for %%I in ("%~dp0.") do set "REPO_ROOT=%%~fI"
cd /d "%REPO_ROOT%"

if not exist "%REPO_ROOT%\logs\launcher" mkdir "%REPO_ROOT%\logs\launcher"

set "NO_PAUSE=0"
for %%A in (%*) do (
    if /I "%%~A"=="--no-pause" set "NO_PAUSE=1"
    if /I "%%~A"=="--check-only" set "NO_PAUSE=1"
)

set "PY_EXE="
if exist "%REPO_ROOT%\.venv310\Scripts\python.exe" (
    set "PY_EXE=%REPO_ROOT%\.venv310\Scripts\python.exe"
) else if exist "%REPO_ROOT%\.venv\Scripts\python.exe" (
    set "PY_EXE=%REPO_ROOT%\.venv\Scripts\python.exe"
) else if exist "G:\Program Files\Python310\python.exe" (
    set "PY_EXE=G:\Program Files\Python310\python.exe"
) else (
    for /f "delims=" %%p in ('where python 2^>nul') do if not defined PY_EXE set "PY_EXE=%%p"
)

if not defined PY_EXE (
    echo [ERROR] No Python 3.10+ interpreter found ^(.venv310, .venv, G:\Program Files\Python310\python.exe, or PATH^).
    >> "%REPO_ROOT%\logs\launcher\launcher_boot.log" echo [%DATE% %TIME%] [ERROR] No Python 3.10+ interpreter found.
    if "%NO_PAUSE%"=="0" pause
    exit /b 1
)

set "PYTHONUTF8=1"
set "PYTHONIOENCODING=utf-8"
if exist "G:\" (
    if not exist "G:\ImpressionCore_Runtime\temp" mkdir "G:\ImpressionCore_Runtime\temp"
    set "IMPRESSIONCORE_RUNTIME_ROOT=G:\ImpressionCore_Runtime"
    set "TEMP=G:\ImpressionCore_Runtime\temp"
    set "TMP=G:\ImpressionCore_Runtime\temp"
)

"%PY_EXE%" "%REPO_ROOT%\src\dev_tools\scripts\launch_living_avatar.py" %*
set "EXIT_CODE=%ERRORLEVEL%"

if not "%EXIT_CODE%"=="0" (
    echo.
    echo ============================================================================
    echo [FAILED] ImpressionCore launcher exited with code %EXIT_CODE%.
    echo          Session log : %REPO_ROOT%\logs\launcher\launcher_latest.log
    echo          JSONL trace : %REPO_ROOT%\logs\launcher\launcher_trace_latest.jsonl
    echo ============================================================================
    >> "%REPO_ROOT%\logs\launcher\launcher_boot.log" echo [%DATE% %TIME%] [ERROR] launch_living_avatar.py exited with code %EXIT_CODE%
    if "%NO_PAUSE%"=="0" pause
)

exit /b %EXIT_CODE%
