@echo off
setlocal EnableExtensions EnableDelayedExpansion

for %%I in ("%~dp0.") do set "REPO_ROOT=%%~fI"
cd /d "%REPO_ROOT%"

set "CHECK_ONLY=0"
set "VERIFY_HW=0"
set "USE_OLLAMA=0"
set "NO_BROWSER=0"
set "NO_MONITOR=0"

:parse_args
if "%~1"=="" goto args_done
if /I "%~1"=="--check-only" set "CHECK_ONLY=1"
if /I "%~1"=="--verify-hardware" set "VERIFY_HW=1"
if /I "%~1"=="--use-ollama" set "USE_OLLAMA=1"
if /I "%~1"=="--no-browser" set "NO_BROWSER=1"
if /I "%~1"=="--no-monitor" set "NO_MONITOR=1"
shift
goto parse_args

:args_done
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

echo.
echo ============================================================================
echo   ImpressionCore Living Avatar ^& Official Virtual ID -- All-in-One Launcher
echo ============================================================================
echo Repo Root: %REPO_ROOT%
echo.

set "FAIL=0"
if defined PY_EXE (
    echo [OK] Python 3.10+ interpreter: "%PY_EXE%"
) else (
    echo [MISSING] Python 3.10+ interpreter ^(.venv310, .venv, or G:\Program Files\Python310\python.exe^)
    set "FAIL=1"
)

where node >nul 2>nul && (echo [OK] Node.js found) || (echo [MISSING] Node.js & set "FAIL=1")
if exist "%REPO_ROOT%\src\interfaces\web_client\node_modules\vite\bin\vite.js" (
    echo [OK] Frontend Vite dependency
) else (
    echo [MISSING] Frontend Vite ^(%REPO_ROOT%\src\interfaces\web_client\node_modules\vite\bin\vite.js^)
    set "FAIL=1"
)

"%PY_EXE%" -c "import fastapi, uvicorn, cv2" >nul 2>nul && (
    echo [OK] Core Python runtime ^(fastapi, uvicorn, cv2^)
) || (
    echo [MISSING] Core Python runtime packages ^(fastapi / uvicorn / cv2^)
    set "FAIL=1"
)

"%PY_EXE%" -m src.core.config.data_paths >nul 2>nul && (
    echo [OK] Storage data paths verified
) || (
    echo [MISSING] Required data storage paths failed check
    set "FAIL=1"
)

if exist "%REPO_ROOT%\bin\llama\llama-server.exe" (
    echo [OK] CUDA llama-server binary ^(bin\llama\llama-server.exe^)
) else (
    echo [INFO] CUDA llama-server not present ^(will fall back to Ollama if available^)
)

if exist "%REPO_ROOT%\models\Qwen3-1.7B-Q4_K_M.gguf" (
    echo [OK] Local GGUF brain ^(models\Qwen3-1.7B-Q4_K_M.gguf^)
) else (
    echo [INFO] models\Qwen3-1.7B-Q4_K_M.gguf not present
)

if exist "%REPO_ROOT%\bin\piper\piper\piper.exe" (
    echo [OK] Zero-VRAM Piper TTS binary ^(bin\piper\piper\piper.exe^)
) else (
    echo [INFO] Piper binary not present ^(TTS falls back to Windows SAPI^)
)

if exist "%REPO_ROOT%\static\biometrics\w600k_mbf.onnx" (
    echo [OK] SOTA Biometric ONNX weights ^(static\biometrics\^)
) else (
    echo [INFO] Biometric ONNX weights not present ^(using built-in CPU descriptors^)
)

if not "%FAIL%"=="0" (
    echo.
    echo [ERROR] Preflight checks failed. Fix missing prerequisites above before launching.
    exit /b 1
)

if "%CHECK_ONLY%"=="1" (
    echo.
    echo [OK] All preflight checks passed ^(--check-only^). Exiting cleanly.
    exit /b 0
)

if "%VERIFY_HW%"=="1" (
    echo.
    echo [HW VERIFY] Running live Kinect, Piper, ONNX Biometrics, and CUDA LLM check...
    "%PY_EXE%" "%REPO_ROOT%\scripts\verify_workstation_live.py"
    exit /b %ERRORLEVEL%
)

echo.
echo [1/3] Checking local LLM server...
set "LLAMA_UP=0"
"%PY_EXE%" -c "import socket, sys; s = socket.socket(); s.settimeout(1.0); sys.exit(0 if s.connect_ex(('127.0.0.1', 8081)) == 0 else 1)"
if %ERRORLEVEL%==0 set "LLAMA_UP=1"

set "OLLAMA_UP=0"
"%PY_EXE%" -c "import socket, sys; s = socket.socket(); s.settimeout(1.0); sys.exit(0 if s.connect_ex(('127.0.0.1', 11434)) == 0 else 1)"
if %ERRORLEVEL%==0 set "OLLAMA_UP=1"

if "%USE_OLLAMA%"=="0" if "%LLAMA_UP%"=="0" if exist "%REPO_ROOT%\bin\llama\llama-server.exe" if exist "%REPO_ROOT%\models\Qwen3-1.7B-Q4_K_M.gguf" (
    echo [LLM] Starting CUDA llama-server ^(Qwen3-1.7B-Q4_K_M on 127.0.0.1:8081^)...
    start "ImpressionCore LLM - Qwen3-1.7B CUDA" /min "%REPO_ROOT%\bin\llama\llama-server.exe" --model "%REPO_ROOT%\models\Qwen3-1.7B-Q4_K_M.gguf" --host 127.0.0.1 --port 8081 --ctx-size 4096 --cache-type-k q8_0 --cache-type-v q8_0 --n-gpu-layers 99 --jinja
    "%PY_EXE%" -c "import time, urllib.request, sys; deadline = time.time() + 15.0; ok = False
while time.time() < deadline:
    try:
        if urllib.request.urlopen('http://127.0.0.1:8081/health', timeout=1).status == 200:
            ok = True; break
    except Exception:
        time.sleep(0.5)
sys.exit(0 if ok else 1)"
    if %ERRORLEVEL%==0 (
        echo [OK] llama-server is healthy on http://127.0.0.1:8081
        set "LLAMA_UP=1"
    ) else (
        echo [WARN] llama-server is still warming up on 127.0.0.1:8081
    )
) else if "%LLAMA_UP%"=="1" (
    echo [OK] Existing llama-server detected on 127.0.0.1:8081
) else if "%OLLAMA_UP%"=="1" (
    echo [OK] Existing Ollama server detected on 127.0.0.1:11434
) else (
    where ollama >nul 2>nul && (
        echo [LLM] Starting Ollama fallback server on 127.0.0.1:11434...
        start "ImpressionCore LLM - Ollama" /min cmd /c "ollama serve"
        timeout /t 2 /nobreak >nul
    )
)

echo.
echo [2/3] Client browser auto-open...
if "%NO_BROWSER%"=="0" (
    start "" /b powershell -NoProfile -WindowStyle Hidden -Command "$d=(Get-Date).AddSeconds(60); while((Get-Date)-lt $d){ try{ $c=New-Object Net.Sockets.TcpClient('127.0.0.1',5173); $c.Close(); Start-Process 'http://127.0.0.1:5173/'; break } catch { Start-Sleep -Milliseconds 500 } }"
    echo [OK] Browser will open http://127.0.0.1:5173/ automatically once Vite is ready.
) else (
    echo [INFO] Browser auto-open disabled ^(--no-browser^).
)

echo.
echo [3/3] Starting ImpressionCore API ^(8000^), React Dashboard ^(5173^), and Monitor...
echo       Camera/Kinect and Microphone remain OFF until you click Start in the UI.
echo       Press Ctrl+C in this window to stop the API/UI runtime.
echo.

if "%NO_MONITOR%"=="1" (
    "%PY_EXE%" "%REPO_ROOT%\src\dev_tools\scripts\run_local_runtime.py"
) else (
    "%PY_EXE%" "%REPO_ROOT%\src\dev_tools\scripts\run_local_runtime.py" --monitor
)
exit /b %ERRORLEVEL%
