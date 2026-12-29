@echo off
REM Build script for Kinect Enhanced Bridge v3.0 DLL (x64, C++20)
REM Scratch/object outputs pinned to G:\ImpressionCore_Runtime\cmake_build to preserve C:\ free space.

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

set "KINECT_SDK=C:\Program Files\Microsoft SDKs\Kinect\v1.8"
set "KINECT_TOOLKIT=C:\Program Files\Microsoft SDKs\Kinect\Developer Toolkit v1.8.0"
set "SRC_FILE=kinect_bridge_enhanced.cpp"
set "OUT_FILE=kinect_bridge_enhanced.dll"
set "OUT_DIR=d:\Projects\impressioncore\bin"

if not exist "%OUT_DIR%" mkdir "%OUT_DIR%"

echo [BUILD] Compiling %SRC_FILE% (v3.0 C++20) -> %OUT_DIR%\%OUT_FILE% ...
cl /std:c++20 /LD /EHsc /O2 /MD "%SRC_FILE%" ^
    /I"%KINECT_SDK%\inc" ^
    /I"%KINECT_TOOLKIT%\inc" ^
    /Fo"%BUILD_SCRATCH%\kinect_bridge_enhanced.obj" ^
    /Fe"%OUT_DIR%\%OUT_FILE%" ^
    /link /LIBPATH:"%KINECT_SDK%\lib\amd64" ^
          /LIBPATH:"%KINECT_TOOLKIT%\Lib\amd64" ^
    Kinect10.lib FaceTrackLib.lib ole32.lib oleaut32.lib

set "BUILD_RC=%ERRORLEVEL%"
if %BUILD_RC% EQU 0 (
    echo [BUILD] SUCCESS! DLL created at: %OUT_DIR%\%OUT_FILE%
) else (
    echo [BUILD] FAILED with error code: %BUILD_RC%
)

if /I NOT "%~1"=="--no-pause" pause
exit /b %BUILD_RC%
