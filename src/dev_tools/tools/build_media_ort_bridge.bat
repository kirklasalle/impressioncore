@echo off
REM Build script for ImpressionCore Universal UVC Camera & ONNX Runtime Bridge v1.0 (x64, C++20)
REM Scratch/object outputs pinned to G:\ImpressionCore_Runtime\cmake_build (0 bytes on C:\).

setlocal EnableExtensions
cd /d "%~dp0"

if exist "G:\" (
    set "BUILD_SCRATCH=G:\ImpressionCore_Runtime\cmake_build"
    set "TEMP=G:\ImpressionCore_Runtime\temp"
    set "TMP=G:\ImpressionCore_Runtime\temp"
) else (
    set "BUILD_SCRATCH=d:\Projects\impressioncore\.runtime_scratch\cmake_build"
)
if not exist "%BUILD_SCRATCH%" mkdir "%BUILD_SCRATCH%"
if not exist "%TEMP%" mkdir "%TEMP%"

echo [BUILD] Setting up Visual Studio 2022 x64 environment...
call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat"

set "SRC_FILE=ic_media_ort_bridge.cpp"
set "OUT_FILE=ic_media_ort_bridge.dll"
set "OUT_DIR=d:\Projects\impressioncore\bin"

if not exist "%OUT_DIR%" mkdir "%OUT_DIR%"

echo [BUILD] Compiling %SRC_FILE% (C++20) -> %OUT_DIR%\%OUT_FILE% ...
cl /std:c++20 /LD /EHsc /O2 /MD "%SRC_FILE%" ^
    /Fo"%BUILD_SCRATCH%\ic_media_ort_bridge.obj" ^
    /Fe"%OUT_DIR%\%OUT_FILE%" ^
    /link mfplat.lib mf.lib mfreadwrite.lib mfuuid.lib ole32.lib oleaut32.lib

set "BUILD_RC=%ERRORLEVEL%"
if %BUILD_RC% EQU 0 (
    echo [BUILD] SUCCESS! DLL created at: %OUT_DIR%\%OUT_FILE%
) else (
    echo [BUILD] FAILED with error code: %BUILD_RC%
)

if /I NOT "%~1"=="--no-pause" pause
exit /b %BUILD_RC%
