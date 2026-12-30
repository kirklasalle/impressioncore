# ImpressionCore Living Avatar & Official Virtual ID — Run & Test Guide

Complete operational manual for launching, using, and verifying ImpressionCore's full-duplex Living Avatar (`3D Twin` & `Photoreal`), Xbox 360 Kinect v1 RGB-D + 4-mic array, universal UVC RGB cameras, zero-VRAM Piper neural TTS, and Official Virtual ID Vault on Windows.

---

## 0. Recommended: Standalone Native 60 FPS Rust + C++20 Living Avatar (`launch_native_avatar.bat`)

For maximum frame rate and minimal RAM/VRAM overhead on the GTX 1050 Ti workstation (zero browser/Node/FastAPI overhead in the real-time loop), run [launch_native_avatar.bat](../../launch_native_avatar.bat):

```powershell
cd d:\Projects\impressioncore
.\launch_native_avatar.bat
```
*(Note: make sure there is no space before `.bat`.)*

- **Sensors Stay OFF Until Explicit Consent:** Passive inventory lists your connected Xbox 360 Kinect v1, UVC RGB webcams, and WASAPI microphones in `STANDBY` at boot (`faster-whisper tiny.en` pre-warms silently on CPU with `0 MiB` VRAM). Click **Xbox 360 Kinect v1** / **UVC** or **Start Full-Duplex Mic** inside the Studio Dock when ready.
- **Cinema PBR Dual Avatar Engine (Powered by OpenAvatarStudio):**
  - **Mode A (`CC0 3D Human PBR`):** Boots directly into the **163-Bone + 60-FACS CC0 MakeHuman PBR+SSS** character (customize `Male`/`Female` scanned skin, `Blue`/`Green`/`Brown` eyes, `Short`/`Side Part`/`Bob`/`Afro` hair, `Full Body`, drag to orbit, scroll to zoom, or load any textured 52-ARKit `.glb` such as `avatar-arkit52.glb`).
  - **Mode B (`Photoreal / Virtual ID`):** Switch in 1 click between **60 FPS Multi-Expression Photoreal Personas** (`Marcus`, `KristaNexus` 12-state bank, `Elena`) or click **Capture Live Kinect / Camera Virtual ID Portrait** to animate your own face at 60+ FPS.
- **Dual Window Modes (`F11`):** Press **`F11`** anytime to toggle between the **Desktop Studio Window** and the **Borderless DWM Transparent Desktop Companion Overlay** (drag anywhere on your desktop; press `F11` or `Esc` to return).
- **Zero-Disk Full-Duplex Voice + Live VU Meter + CUDA `Qwen3-1.7B`:**
  - Auto-selects **`Microphone Array (Kinect USB Audio)`** (skipping `Stereo Mix`) with a hot-swappable **Mic Dropdown**, **Hands-Free VAD** or **Push-to-Talk (`Hold Space`)**, a **Live Green VU Meter Bar + Amber VAD Threshold Line**, color-coded stage badges (`LISTENING — SPEAK NOW` -> `HEARING YOU...` -> `TRANSCRIBING` -> `THINKING` -> `SPEAKING`), and a 1-click **`Test Voice`** button.
- **CLI Diagnostics:**
  - `.\launch_native_avatar.bat --probe --headless-gpu-smoke` — Headless hardware, DLL, ONNX, Piper, and Vulkan offscreen render check.
  - `.\launch_native_avatar.bat --window-smoke` — Automated Win32 `OleInitialize` + `wgpu` + `egui` Studio <-> `F11` DWM Transparent Overlay verification.
  - `.\launch_native_avatar.bat --probe --mcp-call vrgc vrgc_verify_covenant` — Test confined `.mcp` JSON-RPC 2.0 stdio dispatch.

---

## 1. Web Stack All-in-One Launch (`launch_living_avatar.bat`)

From Explorer or any terminal in the repository root, run [launch_living_avatar.bat](../../launch_living_avatar.bat):

```powershell
cd d:\Projects\impressioncore
.\launch_living_avatar.bat
```

What this launcher automates safely:
1. Validates Python 3.10 (`fastapi`, `uvicorn`, `cv2`), Node/Vite, storage paths (`enforce_data_drive()`), CUDA `llama-server.exe`, `Qwen3-1.7B-Q4_K_M.gguf`, zero-VRAM `piper.exe`, and `static/biometrics/*.onnx` inside the Python orchestrator ([launch_living_avatar.py](../../src/dev_tools/scripts/launch_living_avatar.py)).
2. Starts local CUDA `llama-server.exe` on `127.0.0.1:8081` (unless already running or `--use-ollama` is passed) with loopback proxy bypass (`_NO_PROXY_OPENER` + `NO_PROXY=127.0.0.1,localhost`).
3. Supervises `triad_api.py` (`127.0.0.1:8000`), Vite React UI (`127.0.0.1:5173`), and non-fatal `vrgc_autonomous_monitor.py` with an ephemeral `IMPRESSIONCORE_API_KEY` (never written to logs).
4. Automatically opens **`http://127.0.0.1:5173/`** once both API (`/health/live`) and Vite (`/`) return HTTP `200` (cameras & microphones stay OFF until you explicitly enable them in the browser). On any non-zero failure, the console pauses and points directly to `logs/launcher/launcher_latest.log` instead of closing silently.

| Flag | Purpose |
| --- | --- |
| *(no flags)* | Preflight check → launch CUDA LLM (`8081`) → launch API/UI (`8000`/`5173`) → auto-open browser |
| `--check-only` | Verify Python, Vite, LLM, Piper, ONNX biometrics, and storage paths without starting servers |
| `--smoke-test` | Boot real LLM (`8081`), API (`8000`), Vite (`5173`), and monitor, assert HTTP `200` on all endpoints, then tear down spawned children cleanly |
| `--verify-hardware` | Run `scripts\verify_workstation_live.py` live Kinect + Piper + ONNX + GPU LLM test (teed to `logs/launcher/verify_hardware_latest.log`) |
| `--use-ollama` | Use `ollama serve` (`127.0.0.1:11434`) instead of `llama-server.exe` |
| `--no-browser` | Skip auto-opening `http://127.0.0.1:5173/` |
| `--no-monitor` | Omit `vrgc_autonomous_monitor.py` sidecar |
| `--no-pause` | Skip `pause` on non-zero batch exit (for CI / automated invocations) |

### Logtracing & Crash Diagnostics (`logs/launcher/`)

Every invocation of `launch_living_avatar.bat` writes gitignored session + `*_latest.*` logs under `logs/launcher/` (all secrets such as `IMPRESSIONCORE_API_KEY` and `Bearer` headers are automatically replaced with `[REDACTED]`):

| File | Contents |
| --- | --- |
| `logs/launcher/launcher_latest.log` | Millisecond-timestamped human-readable session log (`launcher_<session_id>.log` archived alongside) |
| `logs/launcher/launcher_trace_latest.jsonl` | Structured JSONL lifecycle events (`boot`, `preflight_item`, `ports_clear`, `llm_ready`, `service_started`, `vite_ready`, `api_ready`, `stack_ready`, `smoke_test_passed`, `crash_traceback`, `service_stopped`) |
| `logs/launcher/llama_server_latest.log` | Live stdout/stderr from `llama-server.exe` |
| `logs/launcher/triad_api_latest.log` | Live stdout/stderr from `src/interfaces/triad_api.py` (in addition to `logs/triad_api_console.log`) |
| `logs/launcher/vite_latest.log` | Live stdout/stderr from Vite dev server |
| `logs/launcher/monitor_latest.log` | Live telemetry output from `vrgc_autonomous_monitor.py` |
| `logs/launcher/launcher_boot.log` | Pre-Python batch bootstrap and non-zero exit records |
| `logs/launcher/local_runtime_latest.log` | Child supervisor log when launching via `run_local_runtime.py` directly |

---

## 2. Manual Two-Terminal Launch (For Debugging)

### Terminal 1 — Start the Local GPU Brain
```powershell
cd d:\Projects\impressioncore
& ".\bin\llama\llama-server.exe" `
  --model ".\models\Qwen3-1.7B-Q4_K_M.gguf" `
  --host 127.0.0.1 --port 8081 --ctx-size 4096 `
  --cache-type-k q8_0 --cache-type-v q8_0 --n-gpu-layers 99 --jinja
```
*(Alternative: run `ollama serve` instead if you prefer `llama3.2:3b`, `qwen3-vl:2b`, `gemma3:1b`, or other cached Ollama models — ImpressionCore auto-detects whichever backend is online.)*

### Terminal 2 — Start ImpressionCore API + React Dashboard
```powershell
cd d:\Projects\impressioncore
& "G:\Program Files\Python310\python.exe" .\src\dev_tools\scripts\run_local_runtime.py --monitor
```
Then open **`http://127.0.0.1:5173/`** in Chrome or Edge.

---

## 3. Using Everything Live in the Browser (`http://127.0.0.1:5173/`)

1. **Enable Kinect / Camera (Explicit Consent):**
   - On initial boot, **ORBOS System Readiness Audit** passively detects your connected Xbox 360 Kinect v1 (`Kinect10.dll` `NuiGetSensorCount`, zero stream capture) so **Vision Subsystem** shows `READY (STANDBY)` (`PASS`), **Camera Detection** shows `1 ready (Xbox 360 Kinect v1)` (`PASS`), and live physical **VRAM Usage** (`~46% · 1.8/4G` via `nvidia-ml-py`) is displayed right next to **RAM Usage** at the top of the audit panel.
   - Click **INITIALIZE SYSTEM** (or **Start camera capture**) whenever you want to open live streaming (`Full C+D+S+A`: `640x480` color, `320x240` depth, 20-joint skeleton, and `INuiAudioBeam` + DMO AEC 4-mic array), or fall back seamlessly to any standard UVC webcam.
2. **Dual-Mode Living Avatar (Right Sidebar):**
   - Click **Activate Living Avatar** (defaults to `Living Avatar (3D / Photoreal)`).
   - Switch anytime between:
     - **`3D Twin`:** 60 Hz WebGL stylized avatar with biological `TrueGaze` (VOR + ballistic saccades + blinks), acoustic DOA arc, and synchronized visemes.
     - **`Photoreal`:** Click **`Scan ID`** to capture a 121-vertex Candide-3 / Kinect Fusion 3D head mesh, or click **`Portrait`** while camera capture is active to stream live Mode B lip-synced, blinking, head-tracked portrait video (`GET /v1/avatar/video/stream`, `0 MiB` extra GPU VRAM).
3. **Full-Duplex Voice + Instant Barge-In (Chat Composer):**
   - Click **Start Full-Duplex** above the message bar and allow microphone access (WebRTC AEC/NS/AGC + `16 kHz` binary PCM16 WebSocket).
   - Speak normally — Silero VAD v6 (`0 MiB` VRAM) detects speech onset/end, Whisper (`tiny.en` CPU) transcribes, `Qwen3-1.7B` streams tokens via CUDA, and persistent warm **Piper TTS** (`151–323 ms`, `0 MiB` VRAM) speaks back with synchronized avatar mouth movement.
   - Interrupt naturally mid-sentence by speaking or clicking **Barge-In**.
4. **Official Virtual ID, Sovereign Voice & Persona LoRA (`Virtual ID & Voice` Header Button):**
   - **Official Virtual ID:** Click **Issue Liveness Challenge** → check **Use Live Backend Sensor** (or use **Browser Cam Fallback**) → **Enroll Virtual ID** (seals Ed25519 `did:key` + InsightFace 512-D / WeSpeaker 256-D AES-256-GCM templates via Windows DPAPI under hard Kinect depth anti-spoofing veto) → **Verify Active DID** & **Verify Signed Provenance Manifest**.
   - **Sovereign Voice Studio:** Step through the **20-prompt phonetically balanced deck** (`Record Clip` → `Next`) to build your personal voice dataset, generate your GCP Spot Piper VITS training command, and activate custom `.onnx` voices.
   - **Persona & LoRA Studio:** Add validated Persona / sandboxed `Nexus-L` (`SAFE_LLM_NEXUS_COMMANDS` + Law 8 neutral) / MCP training examples, generate GCP Spot QLoRA commands, and validate/register `.gguf` adapters.

---

## 4. Automated Hardware & Test Commands

- **Live Workstation Hardware Probe** *(sit in front of the Kinect to also record live 121-vertex Candide-3 & skeleton joints)*:
  ```powershell
  & "G:\Program Files\Python310\python.exe" d:\Projects\impressioncore\scripts\verify_workstation_live.py
  ```
- **Phase 0–6 Regression Suites (37 tests):**
  ```powershell
  & "G:\Program Files\Python310\python.exe" -m pytest `
    src/tests/core/test_phase0_avatar_security.py `
    src/tests/core/test_phase1_full_duplex_and_mcp.py `
    src/tests/core/test_phase2_kinect_and_living_avatar.py `
    src/tests/core/test_phase3_virtual_id_and_voice_cloning.py `
    src/tests/core/test_phase4_neural_rd_and_lora.py `
    src/tests/core/test_phase5_end_to_end_integration.py `
    src/tests/core/test_phase6_production_polish.py -v
  ```
- **Full Core Suite (634 tests):**
  ```powershell
  & "G:\Program Files\Python310\python.exe" -m pytest src/tests/core/ -m "not slow and not integration" -q
  ```
- **Frontend Lint, Build & Proxy Security Tests:**
  ```powershell
  npm --prefix d:\Projects\impressioncore\src\interfaces\web_client run lint
  npm --prefix d:\Projects\impressioncore\src\interfaces\web_client run build
  node --test d:\Projects\impressioncore\src\interfaces\web_client\runtime-proxy.test.mjs
  ```

---

## 5. Workstation Hardware & VRAM Budget Profile

- **Workstation:** Windows 10 Pro 64-bit · Intel Core i5-4460 (4C/4T Haswell AVX2) · 32 GB DDR3-1560 · NVIDIA GeForce GTX 1050 Ti (`4,096 MiB` VRAM, DisplayPort monitor output — *no HDMI*).
- **Memory Allocation:**
  - `Qwen3-1.7B-Q4_K_M` CUDA (`q8_0` KV cache, `2048–4096` ctx): **`~1,682–1,743 MiB` VRAM** (`~1.8 GB / 4.0 GB`, leaving `> 2 GB` free headroom for Windows DWM and 60 FPS WebGL). `launch_living_avatar.bat` automatically sets `IMPRESSIONCORE_EXTERNAL_LLM=1` and `IMPRESSIONCORE_EMBEDDING_DEVICE=cpu` so `triad_api.py` skips loading a duplicate FP16 `InternVL2-1B` (`~1.9 GB`) onto CUDA and keeps the single `VectorMemoryConnector` (`all-MiniLM-L6-v2`) on CPU.
  - Silero VAD v6 + Whisper `tiny.en` + Persistent Piper TTS + InsightFace `w600k_mbf.onnx` + WeSpeaker `voxceleb_resnet34_LM.onnx` + Mode B `PhotorealVideoWorker`: **`0 MiB` VRAM** (all CPU-bound).
  - Kinect `orbcloud_vision.py` throttles heavy synchronous CPU `face_recognition` to once every `2.0 s` while reusing cached metadata across intermediate frames, keeping native FaceTrackLib + Candide-3 tracking smooth.
- **Optional Future Unlock:** Moving the HP Z24x DisplayPort cable onto the motherboard Intel HD 4600 iGPU via Lenovo BIOS (*Devices → Video Setup → Active Video: `IGD`, Multi-Monitor: `Enabled`*) reclaims an additional `+450–650 MiB` CUDA VRAM whenever desired, without affecting ImpressionCore today.
