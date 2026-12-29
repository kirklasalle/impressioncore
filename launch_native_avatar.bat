@echo off
setlocal EnableExtensions

for %%I in ("%~dp0.") do set "REPO_ROOT=%%~fI"
cd /d "%REPO_ROOT%"

if exist "G:\" (
    if not exist "G:\ImpressionCore_Runtime\temp" mkdir "G:\ImpressionCore_Runtime\temp"
    set "IMPRESSIONCORE_RUNTIME_ROOT=G:\ImpressionCore_Runtime"
    set "TEMP=G:\ImpressionCore_Runtime\temp"
    set "TMP=G:\ImpressionCore_Runtime\temp"
)
set "IMPRESSIONCORE_PROJECT_ROOT=%REPO_ROOT%"

if not exist "%REPO_ROOT%\bin\impression-avatar.exe" (
    echo [BOOT] Compiling standalone native Living Avatar executable...
    call "%REPO_ROOT%\native\impression-avatar\build_native_avatar.bat"
    if errorlevel 1 (
        echo [ERROR] Failed to build native impression-avatar.exe
        pause
        exit /b 1
    )
)

echo [BOOT] Launching ImpressionCore Native Living Avatar (60 FPS wgpu + C++20)...
"%REPO_ROOT%\bin\impression-avatar.exe" %*
exit /b %ERRORLEVEL%
