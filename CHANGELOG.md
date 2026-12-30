# Changelog

All notable changes to the ImpressionCore project are documented in this file.


## [1.3.0] - 2026-12-30

### Cloud Training Pipeline (Colab / GCP Spot L4) & `NOV-01` – `NOV-05` R&D Milestones

- **Unified Colab & GCP Spot L4 (`g2-standard-8`) Training Suite (`scripts/cloud_train_orchestrator.py`, `notebooks/cloud/`):**
  - Added shared cloud trainer CLI supporting automatic silicon capability gating (`sm_89` L4 `bf16` + FA2, `sm_75` T4 `fp16`, `sm_61` GTX 1050 Ti `fp32`), safe non-shell-interpolated `gcloud` Spot L4 VM launch/resume plans (`--provisioning-model=SPOT`, `--max-run-duration`), and preemptible `SIGTERM`-safe native B1/B2/B3 training with atomic `weights_only=True` checkpoint resume + SHA-256 provenance + `TurboQuant 3.5-bit` held-out evaluation.
  - Added 3 turnkey nbformat v4 Google Colab notebooks (`colab_qwen3_1_7b_lora_l4.ipynb`, `colab_piper_vits_voice_l4.ipynb`, `colab_b_series_training_l4.ipynb`) and `notebooks/cloud/README.md`.
- **`NOV-01` — Smooth Exponential `mHC` (`src/models/layers/mhc.py`):** Upgraded `MHCProjection` to smooth exponential `SinkhornKnopp(use_exp=True)` (`1.2e-7` FP32 / `9.15e-5` FP16 doubly-stochastic error, `spectral_norm=1.0`, **29% lower gradient-norm std** in 4-stream B3 ablation).
- **`NOV-02` — TurboQuant Bit-Packed Fidelity & Bias Harness (`src/benchmarks/rd_v130_benchmarks.py`):** Verified `3.368x` (`3.5-bit`, `0.97311` cos) and `4.267x` (`2.5-bit`) physical byte ratios, `0.0` zero-vector error, cached QJL projections (`1` cache entry), and end-to-end B3 logit cosine `0.999995` @ `4.571x` KV compression.
- **`NOV-03` — GPU WGSL 163-Bone Linear Blend Skinning (`native/impression-avatar/crates/avatar-renderer/`):** Moved 163-bone CC0 human vertex skinning from per-frame CPU rebuilds onto a WGSL read-only storage buffer (`@group(0) @binding(4) bone_mats`, `SkinnedPbrVertex`, `vs_skinned` + shared `fs_main`) with static rest-pose GPU caching and automatic CPU dual-path fallback for `.glb` morph targets and Photoreal Personas. Cut steady-state CC0 frame time on GTX 1050 Ti Vulkan to **`0.52 ms/frame`** (CPU pose solve **`0.018–0.020 ms/frame`**) vs. legacy CPU **`2.99–3.64 ms/frame`** (**`5.8x–7.1x` faster**, **>150x CPU reduction**, `< 1e-4` vertex parity).
- **`NOV-04` — Umeyama 5-Point ArcFace Alignment, Continuous-Mel Kaldi WeSpeaker & Shared DPAPI/AES-256-GCM SQLite Vault (`src/vision/biometric_encoders.py`, `native/impression-avatar/crates/media-onnx/`, `crates/avatar-app/`):**
  - Implemented closed-form orientation-preserving 2D Umeyama 5-point similarity alignment (`112x112`, `9e-06 px` max error, `0.9276` cosine under 21° rotation + 1.25x scale) and continuous-Mel Kaldi 80-fbank (`20 Hz` floor, `0.97` pre-emphasis, Povey window, CMVN; same-speaker `0.8942` vs impostor `0.7391`) identically across Python and Rust.
  - Added `SharedVirtualIdVault` (bundled SQLite + Win32 DPAPI + AES-256-GCM + Ed25519 W3C `did:key`) byte-compatible with Python `OfficialVirtualIDVault` (`static/virtual_id_vault/virtual_id_vault.db`, zero plaintext biometrics on disk), wired into Native Studio Section 5 and verified via bidirectional Python ↔ Rust vault interoperability tests.
- **`NOV-05` — Balanced Recursive `Nexus-L` Sandbox & Live Read-Only Dispatch (`native/impression-avatar/crates/duplex-engine/src/lib.rs`):** Replaced flat `find(')')` parsing with balanced recursive S-expression parsing (`<= 4096` bytes, depth `<= 8`, nested allowlist check) and wired live read-only `NexusLiveContext` dispatch (`SYS-STAT`, `CONTEXT-STATS`, `CONTEXT-LIST`, `MEMORY-SUMMARY`/`MEMORY-RECALL`, `MEMORY-SEARCH`/`CONTEXT-SEARCH` with bounded `.mcp` `ids` fallback, `LOG`) enforcing strict `<= 400`-char response and max-4-per-turn caps.
- **Verification:** Rust **21/21** workspace unit tests + `cargo clippy --workspace --all-targets -- -D warnings` **0 warnings**, release `bin/impression-avatar.exe --probe --headless-gpu-smoke` (`GTX 1050 Ti Vulkan`, `GPU-WGSL=0.52 ms/frame`) & `launch_native_avatar.bat --window-smoke` (**16 live Studio ↔ F11 Overlay frames**, `RC=0`), CI strict `ruff check` & `ruff format --check` **0 errors**, `root_script_guard` **Structure OK**, **29/29** pytest across `test_v130_cloud_and_rd.py` (including bidirectional Python ↔ Rust DPAPI/AES-256-GCM SQLite vault interop) + Phase 3 / Part A / Go-Live suites, and live `rd_v130_benchmarks.py --with-native-probe` **passed (`RC=0`)**.


## [1.2.1] - 2026-12-30

### Full Go-Live Production Hardening (Security, Native C++20/Rust, B3/TurboQuant & CI/Governance)

- **Phase 1 — Critical Security & Clean-Clone Blockers (`SEC-01`–`SEC-05`, `ARCH-01`, `ARCH-02`, `CORR-07`):**
  - Isolated all 12 Flask Builder blueprint imports in `src/interfaces/web/server.py` so untracked/gitignored `src/deployment` no longer disables core Builder routes; enforced default-deny auth (`X-API-Key` or session) across `/api/*`, `/training/api/*`, `/tokenizer/*`, and all non-GET/HEAD/OPTIONS mutating routes (except `/login`, `/logout`); rejected weak placeholder `FLASK_SECRET_KEY` (`impressioncore-secret`).
  - Confined checkpoint load/delete (`training_visualization.py`), `/data_prep/upload` (`builder_views.py` via `secure_filename` + `.is_relative_to()`), and `/tokenizer/*` (`tokenizer_training.py` via strict `uuid.UUID` + `_confined_temp_path()`).
  - Hardened `src/core/utils/safe_load.py` to fail closed (removed silent `weights_only=False` fallback); enforced `weights_only=True` & path confinement in `agent0core/core/tools/training_tool.py`, `src/training/rlm/policy_network.py`, `src/interfaces/routes/rlm.py`, and `src/core/ai/inference/pipelines/multimodal_pipeline.py`; replaced `/v1/rlm/action` `torch.randn` mock state with deterministic SHA-256 query embeddings and drained `/v1/rlm/start` stdout to log file under Win32 kill-on-close job containment.
  - Hardened `/v1/identity/verify` (`src/interfaces/routes/identity.py`) with Base64 payload caps, mandatory visual media + passive liveness even with `challenge_id`, unconditional `require_enrolled_modalities=True` (blocking client MFA downgrade), and `IMPRESSIONCORE_VAULT_PASSPHRASE` env wiring; updated `docker-compose.yml` & `triad_api.py` (`IMPRESSIONCORE_RUNTIME_HOST`/`PORT`, loopback host ports, removed hardcoded secret); locked `src/services/sse/run_server.py` to loopback `debug=False`.
- **Phase 2 — Auxiliary Services, MCP Fleet, CLI, Docker & CI (`SEC-06`–`SEC-11`, `ARCH-04`):**
  - Replaced `allow_origins=["*"]` with `get_allowed_origins()`, added `RuntimeAccessMiddleware`, and defaulted to `127.0.0.1` across all 4 `src/services/` FastAPI apps (`api/app.py`, `api/app_v2.py`, `production_inference_server.py`, `text_generation/api.py`).
  - Added DNS-resolving SSRF guard (global IP check, per-hop redirect validation, 2 MiB cap) in `.mcp/web-search/`; removed all 8 `ssl.CERT_NONE` / `check_hostname = False` bypasses in `.mcp/ipa/`; migrated `.mcp/ids/` graph persistence from `pickle` to `networkx.readwrite.json_graph` JSON.
  - Replaced `os.system`/`eval`/`shell=True` in `src/interfaces/cli/main.py`, `src/tools/calculator_tool.py` (strict AST arithmetic sandbox with exponent cap), `src/training/distillation/teachers/ollama_generate.py`, and `src/core/utils/gpu_utils.py`.
  - Allowlisted MCP executables and confined `cwd` in `agent0core/core/tools/mcp_bridge.py`; confined `draft_model_path` in `llama_cpp_supervisor.py`; switched `docker/Dockerfile.frontend` to non-root `USER node`; repaired `.github/workflows/{ci,doc-checks,shim-expiry-reminder,structure-guard,tag_health}.yml` (fixed broken wildcard-CORS grep, explicit `permissions:`, `PYTHONPATH: src`, strict ruff ratchet).
- **Phase 2B — C++20 Native Bridges & Rust Avatar Engine (`CORR-01`–`CORR-04`, `PERF-01`, `HW-03`, `ARCH-03`, `DOC-02`):**
  - Rebuilt `bin/kinect_bridge_enhanced.dll` v3 (3-pass centered OLS 3D plane-residual `ComputeDepthReliefRmsMm`, balanced `CoUninitialize()`, dynamic `vswhere` build scripts) and `bin/ic_media_ort_bridge.dll` v2 (dedicated `UvcCaptureWorker` STA thread, thread-local `OrtBridgeGetVersion`/`OrtBridgeGetLastError` UAF fix, checked ORT tensor shape/dtype validation, `LoadLibraryExW` isolated DLL loading, bounded 30 s WASAPI PCM queue, Law-8 skin-tone-neutral UVC face detector).
  - Hardened and rebuilt `bin/impression-avatar.exe` (`kinect-ffi` `LoadLibraryExW`, `media-onnx` true bilinear ArcFace resizing, `duplex-engine` HTTP/1.1 status + `Transfer-Encoding: chunked` SSE decoder, clean barge-in Piper respawn preventing Turn-1 PCM bleed, Whisper child job containment + offline-by-default STT gate, MCP executable allowlist/cwd confinement/15s watchdog, `llama-server --parallel 1`, 32-turn history cap; `avatar-renderer` persistent zero-alloc `SubMeshGpuSlot` & persona quad GPU buffer reuse + env-configurable `IMPRESSIONCORE_OPENAVATAR_DIR`; `avatar-app` `ControlFlow::Wait` + 200-entry chat log cap + portable `.cargo/config.toml`).
- **Phase 3 — B3 Attention/KV-Cache, TurboQuant & Hardware Presets (`CORR-05`, `CORR-06`, `PERF-02`, `HW-02`, `DOC-01`):**
  - Unified `EfficientMultiHeadLatentAttention` training, eval, sliding-window, and KV-cached paths onto a single `q_proj`/`k_proj`/`v_proj`/`out_proj` parameter set (with legacy `local_attention` state-dict auto-migration); fixed `ImpressionCoreB3Model.generate()` to append incrementally with `position_offset` (`O(T)` KV growth); added causal denominator normalizer to `apply_linear_attention()`; rescaled `B3Config3B` from ~294.7B down to an authentic **`3.162B`** MoE (`embed_dim=1536, num_layers=20, num_heads=16, num_experts=8, expert_dim=2816, experts_per_token=2`).
  - Upgraded `src/core/quantization/turboquant.py` with per-vector residual L2 norms (`qjl_norms`, unbiased QJL scaling preserving exact zero-residual vectors), exact dtype-aware `numel_original()`, and cached orthogonal/Rademacher matrices.
  - Calibrated `OFFERING_PRESETS` (`b1_39m`/`b2_50m` Pascal `sm_61`-safe FP32; `b3_504m`/`b3_3b` Ampere+ `sm_80+`), added `resolve_hardware_precision_and_attention()`, and defaulted `GuardianAgent.config["flashAttn"] = False`.
- **Phase 4 — Governance, Attribution & Verification (`ARCH-05`, `DOC-03`):**
  - Added [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md), clarified Tier 1 MIT vs. out-of-tree Tier 2 commercial scope in [`docs/COMMERCIAL_LICENSING.md`](docs/COMMERCIAL_LICENSING.md), synced version `1.2.1` across `pyproject.toml` / `README.md` / `avatar-app`, fixed broken `README.md` covenant link, and untracked `kinect_bridge_enhanced.obj` with `.gitignore` binary/sqlite guards.
  - **Verification:** **677 passed, 0 failed** across `src/tests/core/` + `test_turboquant_kv_cache.py` (including **9/9** new tests in `src/tests/core/test_golive_v121_hardening.py`), CI strict `ruff check` & `ruff format --check` **0 errors**, `root_script_guard` **Structure OK**, C++20 `kinect_bridge_enhanced.dll` & `ic_media_ort_bridge.dll` rebuilt cleanly, Rust **17/17** unit tests + `cargo clippy --workspace --all-targets -- -D warnings` **0 warnings** + GTX 1050 Ti Vulkan GPU probe (`91.33 ms`) & live 10-frame Kinect v1 poll **passed**, `launch_native_avatar.bat --window-smoke` rendered **16 live Win32 Studio <-> F11 DWM Transparent Overlay frames cleanly**, `scripts/verify_workstation_live.py` **passed** (Kinect v1 `Full C+D+S+A` + 4-mic AEC, Piper TTS `272.27 ms` warm / `0 MiB` VRAM delta, InsightFace 512-D + WeSpeaker 256-D CPU, Photoreal `1.65 ms`, CUDA `Qwen3-1.7B-Q4_K_M` `TTFT 445.31 ms`), `launch_living_avatar.bat --no-browser --no-pause --smoke-test` **passed** (`17.28s` ready, `api=200, ready=200, vite=200, llm=200`, clean teardown), `web_client` ESLint **0 warnings** + `vite build` (`1417` modules) + `runtime-proxy.test.mjs` **1/1**, and `builder_client` `vite build` (`1466` modules).


## [1.2.0] - 2026-12-29

### OpenAvatarStudio 163-Bone CC0 Human PBR+SSS, 60 FPS Photoreal Personas & Multi-Mic Voice HUD

- **Cinema PBR + 163-Bone CC0 Human & Photoreal Personas (`native/impression-avatar/crates/avatar-renderer/`, `crates/avatar-core/`):** Replaced the placeholder procedural mannequin with OpenAvatarStudio's pre-fitted **163-Bone + 60-FACS CC0 MakeHuman Skeletal Human PBR+SSS** (`cc0_rig.rs` + `pbr_shader.wgsl`: pre-integrated skin subsurface scattering, micro-pores, two-layer refracted scanned eyes + wet cornea catchlights, teeth/tongue oral-cavity AO, Kajiya-Kay/Marschner hair, Charlie cloth sheen, and live `Male`/`Female` skin, `Blue`/`Green`/`Brown` eye, `Short`/`SidePart`/`Bob`/`Afro` hair, and `Full Body` controls), **60+ FPS Multi-Expression Photoreal Personas** (`photoreal_persona.rs`: `Marcus`, `KristaNexus` 12-state keyframe bank, `Elena`, and live Kinect/UVC Official Virtual ID portrait capture via `NativeSensorCopyColorBGRA`), and **Multi-Primitive Textured 52-ARKit `.glb` Importer** (`gltf_pbr.rs`).
- **WASAPI Multi-Mic Enumeration, Offline `tiny.en` STT Fix & Live VU/Stage HUD (`src/dev_tools/tools/ic_media_ort_bridge.*`, `crates/media-onnx/`, `crates/duplex-engine/`, `crates/avatar-app/`):**
  - Fixed silent offline STT failure where `faster_whisper` requested uncached `"tiny"` under `HF_HUB_OFFLINE=1`; now probes offline cached models (`"tiny.en"` first) with background pre-warming at launch and visible UI status/error reporting.
  - Added `WasapiMicGetCount`, `WasapiMicGetNameUtf8`, `WasapiMicGetActiveNameUtf8`, and `WasapiMicOpenDevice` to `bin/ic_media_ort_bridge.dll`, automatically preferring `Microphone Array (Kinect USB Audio)` and skipping `Stereo Mix` while exposing a hot-swappable **Microphone Dropdown**.
  - Added a live **Mic VU Meter Bar + Adaptive VAD Threshold Line**, color-coded **Pipeline Stage Banner** (`MIC OFF` -> `WARMING STT` -> `LISTENING — SPEAK NOW` -> `HEARING YOU...` -> `TRANSCRIBING` -> `THINKING` -> `SPEAKING`), **Hands-Free VAD + Push-to-Talk (`Hold Space`)** toggle, and 1-click **`Test Voice`** verification.
- **Verification:** `cargo clippy --workspace --all-targets -- -D warnings` **0 warnings**, **15/15** Rust unit tests passed, GTX 1050 Ti `960x768` CC0 PBR offscreen render verified, live Win32 `launch_native_avatar.bat --window-smoke` rendered **16 live frames** across Studio & `F11` DWM Transparent Overlay, and live zero-disk Piper -> 16 kHz -> offline `faster-whisper` `tiny.en` STT round-trip transcribed cleanly.


## [1.1.0] - 2026-12-29

### Standalone Native Rust + C++20 Living Avatar (`bin/impression-avatar.exe`, Milestones 1–4) & Baseline Audit Hardening

- **Part A Pre-Build Audit Hardening (`src/core/utils/runtime_env.py`, `src/vision/biometric_encoders.py`, `src/core/security/identity/virtual_id_vault.py`, `src/interfaces/routes/identity.py`, `src/intelligence/voice_cloning_pipeline.py`, `src/intelligence/lora_adapter_pipeline.py`, `agent0core/core/llama_cpp_supervisor.py`):** Routed runtime temp/scratch/Cargo directories to `G:\ImpressionCore_Runtime` (`HW-01`), added 50-file TTS ring-buffer pruning, added Win32 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` child containment (`ARCH-01`), pinned `LlamaCppSupervisor.max_slots = 1`, banned `"."`/`".."` slugs + enforced directory/extension confinement (`SEC-01`), cropped ArcFace `112x112` tightly to `bbox` face ROI (`CORR-02`), and enforced server-only liveness + `sovereign_multimodal` Face+Voice verification (`SEC-02`, **14/14** pytest in `test_part_a_audit_hardening.py`).
- **Milestones 1–3 Native C++20 DLLs & 60 FPS `wgpu`/`egui` Dual-Avatar Engine (`src/dev_tools/tools/kinect_bridge_enhanced.*`, `src/dev_tools/tools/ic_media_ort_bridge.*`, `native/impression-avatar/`):**
  - Built `bin/kinect_bridge_enhanced.dll` v3 (`1936`-byte `KinectNativeFrameV3` ABI, dynamic resolution stride, atomic 20-joint skeleton + 121-pt Candide-3 linkage, pure `INuiSensor` COM lifecycle, and `ReadAudioSamplesPCM16` 16 kHz hardware-AEC 4-mic DMO stream).
  - Built `bin/ic_media_ort_bridge.dll` v2 (MediaFoundation universal UVC RGB camera discovery/capture, RGB 52-blendshape analyzer, dynamic `OrtGetApiBase()->GetApi(14)` CPU inference for 512-D `w600k_mbf.onnx` + 256-D `voxceleb_resnet34_LM.onnx`, and dedicated-thread Win32 WASAPI speaker/microphone streaming).
  - Fixed Win32 main-thread `OleInitialize` `RPC_E_CHANGED_MODE` conflict by replacing caller-thread `COINIT_MULTITHREADED` with balanced `STA` `ScopedComApartment` while isolating WASAPI inside dedicated `MTA` audio threads.
  - Built standalone Rust workspace (`avatar-core`, `kinect-ffi`, `media-onnx`, `avatar-renderer`, `duplex-engine`, `avatar-app`) with biological `TrueGaze` (`HCEP` / `SkyrimTrueGaze` Law-8-neutral solver), FP32 `wgpu` Vulkan Dual-Avatar rendering (**Mode A** `.glb`/`.vrm` 3D Digital Twin + **Mode B** 32x32 3D UV Official Virtual ID Likeness Mesh), Windows DPAPI vault helpers, and one-key **`F11`** toggle between **Desktop Studio** and **Borderless DWM Transparent Companion Overlay** (strictly zero purple/violet palette; sensors OFF at boot).
- **Milestone 4 Zero-Disk Full-Duplex Speech, CUDA `llama-server` SSE & Confined `.mcp` Dispatch (`crates/duplex-engine`, `crates/avatar-app`, `launch_native_avatar.bat`):** Added persistent zero-disk `piper.exe --output_raw` (`22,050 Hz` PCM16 piped directly to Win32 WASAPI shared-mode speaker output with `< 2 ms` `AudioOutFlushBargeIn` hardware flush and RMS-locked viseme clock), streaming VAD + warm CPU `faster_whisper` int8 worker, `Qwen3-1.7B-Q4_K_M` HTTP/1.1 SSE token streamer with `<think>` filter + clause chunker, `SAFE_LLM_NEXUS_COMMANDS` allowlist sandbox, and `.mcp`-confined JSON-RPC 2.0 stdio client.
- **Verification:** `cargo clippy --workspace --all-targets -- -D warnings` **0 warnings**, **15/15** Rust unit tests passed, GTX 1050 Ti Vulkan headless Dual-Avatar smoke rendered 4 passes in **2.28 ms**, and live Win32 `launch_native_avatar.bat --window-smoke` (`OleInitialize` + `wgpu` + `egui` Studio <-> `F11` DWM Transparent Overlay) rendered **16 live frames** cleanly.


## [1.0.11] - 2026-12-29

### Passive Kinect Readiness Detection, Truthful Capture Lifecycle & Live NVML VRAM Telemetry

- **Passive Kinect v1 & Camera Readiness Probe (`src/interfaces/routes/system.py`, `src/interfaces/routes/vision.py`, `src/orchestrator/orbcloud_vision.py`, `src/orchestrator/sensory_intelligence.py`):** Added zero-capture `Kinect10.dll` (`NuiGetSensorCount`) + DirectShow passive sensor detection so connected Xbox 360 Kinect v1 / UVC sensors appear immediately on boot (`cameras_detected: 1`, `kinect_detected: True`) while capture stays safely in standby. Added `operator_stopped` tracking so initial standby never misreports `"Capture stopped by operator"`, initialized `OrbCloudVision._is_running = False` to fix `/v1/system/debug` & `/v1/vision/trace`, and ignored virtual Hyper-V `Microsoft RemoteFX Synth3D VSP Driver` false advisories.
- **NVML Physical VRAM Telemetry & `pynvml` Deprecation Fix (`src/core/utils/gpu_vram_telemetry.py`, `src/interfaces/telemetry_manager.py`, `src/orchestrator/unified_triad.py`, `pyproject.toml`, `src/interfaces/web_client/src/App.jsx`):** Replaced deprecated `pynvml` with `nvidia-ml-py` (eliminating `torch.cuda` `FutureWarning`), added cached system-wide NVML VRAM telemetry across all processes (including C++ `llama-server.exe`), added **`VRAM Usage`** right next to **`RAM Usage`** in the ORBOS System Readiness Audit header bar, fixed `App.jsx` `/v1/vision/telemetry` polling clobbering `telemetry.system`, and updated the checklist to show `READY (STANDBY)` / `1 ready (Xbox 360 Kinect v1)` (`6 PASS`).
- **Verification:** **39 passed** in `test_readiness_audit_and_vram.py` + `test_kinect_audio_health.py` + `test_hardware_suppression.py` + `test_fps_and_vram_optimization.py` + `test_launcher_logtracing.py`, `ruff check` **0 errors**, ESLint **0 warnings**, `vite build` **1417 modules**, and live `launch_living_avatar.bat --no-browser --no-pause --smoke-test` **passed** (`cameras_detected=1, kinect_detected=True, operator_stopped=False, vram=1.84/4.0 GB (46.0%)`).


## [1.0.10] - 2026-12-10

### Kinect FPS Recovery & GTX 1050 Ti VRAM Offload Optimization

- **Kinect HCEP Divide-by-Zero & CPU Face Recognition Throttling (`src/orchestrator/orbcloud_vision.py`):** Fixed `ZeroDivisionError: float division by zero` when Kinect pose depth `fz == 0.0` in `_buffer_loop` and `_update_hcep`, and throttled heavy synchronous CPU `face_recognition` (`engine.process_frame`) to once every `2.0 s` while reapplying cached metadata on intermediate frames (removing the `~435 ms/frame` stall).
- **External Local LLM Mode & CPU Embeddings (`src/orchestrator/unified_triad.py`, `src/orchestrator/vector_connector.py`, `src/interfaces/triad_api.py`, `src/dev_tools/scripts/launch_living_avatar.py`):** Added `IMPRESSIONCORE_EXTERNAL_LLM=1` loopback delegation to local `llama-server`/Ollama (skipping redundant PyTorch FP16 `InternVL2-1B` CUDA allocation), defaulted `VectorMemoryConnector` to CPU (`IMPRESSIONCORE_EMBEDDING_DEVICE=cpu`), and reused `wire_agent0core`'s single `VectorMemoryConnector` inside `triad_api.py` (reclaiming `~2.0 GB` VRAM on GTX 1050 Ti for Windows DWM and WebGL).
- **Verification:** **52 passed** across Phase 0–6 suites + `test_launcher_logtracing.py` + `test_fps_and_vram_optimization.py`, and `ruff check` **0 errors**.


## [1.0.9] - 2026-12-10

### Crash-Proof Living Avatar Launcher & Persistent JSONL Logtracing

- **Python Launcher & Structured Logtracing (`src/dev_tools/scripts/launch_living_avatar.py`, `launch_living_avatar.bat`):** Replaced fragile multi-line `cmd.exe` inline Python and `%ERRORLEVEL%` logic with a pure-ASCII CRLF wrapper delegating all preflight, port checks, LLM boot, API/UI/monitor supervision, loopback HTTP proxy bypass (`_NO_PROXY_OPENER` + `NO_PROXY=127.0.0.1,localhost`), and crash pause to `launch_living_avatar.py`. Added gitignored persistent logs (`logs/launcher/launcher_latest.log`, `launcher_trace_latest.jsonl`, per-service `*_latest.log`, and `launcher_boot.log`) with strict `IMPRESSIONCORE_API_KEY` / `Bearer` secret redaction and `--smoke-test` / `--no-pause` modes.
- **Windows UTF-8 & Non-Fatal Monitor Hardening (`src/interfaces/triad_api.py`, `src/core/utils/vrgc_autonomous_monitor.py`, `src/dev_tools/scripts/run_local_runtime.py`):** Added `UnicodeEncodeError` safe fallback in `ConsoleLogger.write()`, `UTF-8` stream reconfiguration, `IMPRESSIONCORE_NO_CLS=1` / non-TTY guard on `clear_screen()`, ASCII-safe monitor crash handler, `local_runtime_latest.log`, and non-fatal optional monitor supervision.
- **Verification:** **49 passed** across Phase 0–6 suites + `src/tests/core/test_launcher_logtracing.py` (`7` new logtracing/redaction/proxy/encoding tests), `ruff check` **0 errors**, and live `cmd /c "launch_living_avatar.bat --no-browser --no-pause --smoke-test"` **passed** (`api=200`, `vite=200`, `llm=200`, clean teardown).


## [1.0.8] - 2026-12-10

### All-in-One Launcher, Run/Test Documentation & README Refresh

- **All-in-One Launcher ([`launch_living_avatar.bat`](launch_living_avatar.bat)) & Batch Hardening:** Added single-command launcher validating Python 3.10+, Node/Vite, storage paths, CUDA `llama-server`, `Qwen3-1.7B-Q4_K_M`, Piper TTS, and ONNX biometrics; launching local LLM (`8081` or `--use-ollama`), `run_local_runtime.py --monitor` (`8000`/`5173`), and auto-opening `http://127.0.0.1:5173/` (`--check-only`, `--verify-hardware`, `--no-browser`, `--no-monitor` supported). Added `G:\Program Files\Python310\python.exe` fallback to `src/dev_tools/scripts/start_full_stack_with_monitor.bat`.
- **Documentation & README Sync:** Created [LIVING_AVATAR_RUN_AND_TEST_GUIDE.md](docs/user/LIVING_AVATAR_RUN_AND_TEST_GUIDE.md) and updated [README.md](README.md) (Phase 0–6 Living Avatar overview, quick-start launcher, and Documentation Portal links).


## [1.0.7] - 2026-12-10

### Phase 6 Production Polish & Workstation Runtime Provisioning

- **Kinect 4-Mic Auto-Init & Mode B Photoreal Video Worker:** Added `NUI_INITIALIZE_FLAG_USES_AUDIO` + automatic `InitAudioCapture` / `ShutdownAudioCapture` lifecycle in `src/orchestrator/kinect_connector.py`; added `src/vision/photoreal_video_worker.py` (`photoreal_portrait_cpu` @ `7.65 ms`/frame + `MuseTalk` VRAM-guarded support), `/v1/avatar/photoreal/reference`, `/v1/avatar/video/frame`, `/v1/avatar/video/stream`, and live Mode B video view in `LivingAvatarCanvas.jsx`.
- **Persistent Warm Piper TTS & SOTA Biometric ONNX:** Provisioned `bin/piper/`, `bin/llama/`, `models/Qwen3-1.7B-Q4_K_M.gguf`, and `static/biometrics/` (`w600k_mbf.onnx` + `voxceleb_resnet34_LM.onnx`); added persistent warm Piper stdio worker (`151–323 ms` warm synthesis, `0 MiB` VRAM), dynamic 80-mel WeSpeaker + InsightFace 512-D auto-discovery in `biometric_encoders.py`, `enable_thinking=False` + `listening on http` fixes in `llm_backend.py` / `llama_cpp_supervisor.py`, and `scripts/verify_workstation_live.py`.
- **Turnkey GCP Voice & LoRA Studio + Verification:** Added `/v1/lora/*` REST routes (`src/interfaces/routes/lora.py`), 20-prompt calibration deck & Persona/LoRA Studio tab in `VirtualIdVoiceModal.jsx`, Section 13 in `FULL_DUPLEX_LIVING_AVATAR_RD_2026.md`, and `test_phase6_production_polish.py` (**37 passed** across Phase 0–6 suites, **634 passed** in `src/tests/core/`, clean ESLint & `vite v5.4.21` build).


## [1.0.6] - 2026-12-09

### End-to-End Frontend, Live Sensor/Viseme Bridge & Sovereign Virtual ID Studio (Phase 5)

- **Non-Contending Live Vision Bridge:** Added `VisionLayerSensorProvider` (`src/vision/sensor_provider.py`), `OrbCloudVision.latest_kinect_snapshot` / `latest_raw_depth` buffering, boot wiring in `src/interfaces/triad_api.py` + `routes/avatar.py`, and `use_live_sensor=True` support in `/v1/identity/enroll` & `/v1/identity/verify` (`routes/identity.py`) without auto-opening cameras.
- **Server-Side Duplex Viseme & Barge-In Mirror:** Connected `FullDuplexSession` (`src/orchestrator/full_duplex_pipeline.py`) to `LivingAvatarController` inside `routes/audio.py` (`/v1/audio/duplex`) for real-time lip-sync viseme timelines and instant `barge_in` mouth cancellation.
- **UI Wiring (`App.jsx`, `LivingAvatarCanvas.jsx`, `DuplexVoiceBar.jsx`, `VirtualIdVoiceModal.jsx`):** Fixed `fullDuplexAudioClient.js` zero-gain monitor mute, added bounded WebSocket auto-reconnect in `livingAvatarClient.js`, mounted dual-mode `LivingAvatarCanvas` in `AvatarPanel`, added `DuplexVoiceBar` full-duplex mic/barge-in HUD in chat, and added `VirtualIdVoiceModal` for DID enrollment/verification/revocation and sovereign Piper voice recording.
- **Verification:** **33 passed** across Phase 0–5 suites (`test_phase5_end_to_end_integration.py` added), **630 passed** in `src/tests/core/`, **20 passed** in `test_b3_native_inference.py` + `test_turboquant_kv_cache.py`, **1 pass** in `runtime-proxy.test.mjs`, clean ESLint (`0 warnings`), and clean `vite v5.4.21` build (**1417 modules**).


## [1.0.5] - 2026-12-09

### Neural R&D: B3 Repairs, Bit-Packed TurboQuant, 4x4 mHC & GCP Spot LoRA (Phase 4)

- **True $4\times 4$ mHC & Physical Bit-Packed TurboQuant (`NOV-01`, `NOV-02`):** Added `ManifoldHyperConnection` in `src/models/layers/mhc.py` (opt-in `B3Config.mhc_num_streams=4`) and vectorized sub-byte `pack_bits`/`unpack_bits` (`uint8` real byte packing + `float16` scales/offsets) in `src/core/quantization/turboquant.py`.
- **Native B3 Fixes (`CRIT-02`–`CRIT-04`):** Fixed `DynamicPositionEmbedding` incremental `position_offset` RoPE, `AssemblyOfExperts` differentiable Switch-Transformer router auxiliary loss, and batched/greedy/seeded `ImpressionCoreB3Model.generate()`.
- **GCP Spot LoRA Pipeline & Complete Verification:** Added `src/intelligence/lora_adapter_pipeline.py`, `scripts/gcp_train_avatar_lora.py`, Section 11 in `FULL_DUPLEX_LIVING_AVATAR_RD_2026.md`, and `test_phase4_neural_rd_and_lora.py` (**627 passed** in `src/tests/core/`, **20 passed** in `test_b3_native_inference.py` + `test_turboquant_kv_cache.py`).


## [1.0.4] - 2026-12-09

### Sovereign Official Virtual ID Vault & GCP → Local Piper VITS Voice Cloning (Phase 3)

- **Hard 3D Depth Veto & Biometric Encoders:** Upgraded `liveness_detector.py` (`D13P3` plane-residual curvature check rejecting flat/tilted surfaces + `ActiveChallengeManager`) and added `src/vision/biometric_encoders.py` (512-D face + 192-D voiceprint encoders).
- **Windows DPAPI + AES-256-GCM + Ed25519 W3C `did:key` Vault:** Added `src/core/security/identity/virtual_id_vault.py` binding sovereign biometrics, avatar mesh & voice hashes into signed `did:key` provenance manifests with Law 6 right-to-erasure.
- **GCP Spot Piper VITS Voice Cloning & Routes:** Added `src/intelligence/voice_cloning_pipeline.py`, `scripts/gcp_train_piper_voice.py`, `/v1/identity/*` + `/v1/voice/*` routes (`src/interfaces/routes/identity.py`), Section 10 in `FULL_DUPLEX_LIVING_AVATAR_RD_2026.md`, and `test_phase3_virtual_id_and_voice_cloning.py` (**623 passed** in `src/tests/core/`).


## [1.0.3] - 2026-12-09

### Native Kinect Bridge v2.0, Spatial Audio DOA, TrueGaze & Dual-Mode Living Avatar (Phase 2)

- **Kinect Bridge v2.0 (`bin/kinect_bridge_enhanced.dll`):** Rebuilt x64 C++ DLL with `std::mutex` COM locking, 121-vertex Candide-3 `GetFaceMesh()` (`GetShapeUnits` + `GetAUCoefficients`), `GetFaceAnimationUnits()`, `GetFaceShapeUnits()`, 20-joint `GetFullSkeleton()`, and live `INuiAudioBeam` AEC/DOA steering (`SetBeamAngle`).
- **Unified Sensing, Spatial Audio & `TrueGaze`:** Added `src/vision/sensor_provider.py` (`KinectV1SensorProvider`, `GenericCameraSensorProvider`, `kinect_au_to_arkit_52`), `src/intelligence/spatial_audio.py` (4-mic GCC-PHAT DOA + AV fusion), and `src/vision/true_gaze.py` (VOR, ballistic saccades, blinks, Law 8 neutrality).
- **Dual-Mode Living Avatar & Endpoints:** Added `LivingAvatarController`, `KinectFusionAdapter.capture_3d_head_mesh()`, `/v1/avatar/*` REST + `WS /v1/avatar/stream`, ROS2 `impressioncore.robotics.hcep.v1` telemetry, `LivingAvatarCanvas.jsx`, `livingAvatarClient.js`, 121-pt `NeuralFaceMesh.jsx`, Section 9 in `FULL_DUPLEX_LIVING_AVATAR_RD_2026.md`, and `test_phase2_kinect_and_living_avatar.py` (**618 passed** in `src/tests/core/`).


## [1.0.2] - 2026-12-09

### Security, Law 8 & Full-Duplex Avatar Foundation (Phase 0 + Phase 1)

- **Biometric History Purge & Media Containment (`SEC-02`):** Purged previously tracked captures and voice recordings from local `main`, `v1.0.0`, and `v1.0.1` history via `git filter-branch` + `git gc`; updated `.gitignore`; moved `/audio` mounts and TTS cache from `logs/` to `static/audio_cache/`; enforced streaming 10 MiB + container-header checks on audio uploads.
- **Security & Stability Hardening (`SEC-01`, `SEC-03`..`SEC-06`, `CRIT-05`, `NOV-03`, `ARCH-01`..`ARCH-04`):** Sandboxed `NexusInterpreter` (`allow_file_ops=False`, `SAFE_LLM_NEXUS_COMMANDS`), closed auth/traversal gaps across Agent0Core/Builder/HCEP/LlamaCppSupervisor, replaced `pickle` face stores with JSON, defaulted `B3NativeInference` to `weights_only=True`, fixed `orbcloud_audio` `int16` RMS overflow and removed `recognize_google()` fallback, removed `CognitiveState.DECEPTIVE` per Law 8, preserved visual `current_hcep_prompt`, and tightened `axios ^1.13.2` / `vite ^5.4.21` floors.
- **Phase 1 Full-Duplex Voice + Streaming LLM + Real Async MCP Client:** Replaced `MCPBridge` stub with real JSON-RPC 2.0 `MCPStdioSession`, added `SileroVADBackend` (`silero_vad_v6.onnx`, 0 MiB VRAM), `ThinkingTagFilter` & `SentenceChunker`, SSE/NDJSON LLM streaming with cancellation, viseme-synchronized pluggable TTS (`Piper`/`Kokoro`/`pyttsx3`), `/v1/audio/duplex` WebSocket orchestrator, browser `FullDuplexAudioClient`, `docs/architecture/FULL_DUPLEX_LIVING_AVATAR_RD_2026.md`, and regression suites (`612 passed` in `src/tests/core/`).


## [1.0.1] - 2026-11-16

### Security & Immediate Blockers Fixed

- **Builder Server Hardening (`SEC-01`):** Updated `src/interfaces/web/server.py` to bind `127.0.0.1` by default (`IMPRESSIONCORE_BUILDER_HOST`), disable Flask/Werkzeug debug mode unless `IMPRESSIONCORE_DEBUG=1`, replace wildcard CORS with `src.core.config.cors_config.get_allowed_origins()`, omit raw query parameters from request trace logs, and enforce constant-time `X-API-Key` (`IMPRESSIONCORE_API_KEY`) or authenticated session checks on `/api/*` routes.
- **Safe Checkpoint Loading (`SEC-02`):** Enforced `weights_only=True` on active `torch.load` calls in `src/interfaces/web/routes/builder.py`, `src/core/assembly_of_experts.py`, and `src/core/models/impressioncore_b3_architecture.py` (`MemoryOptimizedCheckpointing`), and confined `builder.get_model_tokenizer()` `.pt` file loading to allowed project/data/checkpoint roots.
- **Workbench File-Read Confinement (`SEC-03`):** Added `_allowed_local_roots()` path confinement (`Path.resolve().is_relative_to(...)`) in `src/interfaces/web/routes/workbench.py` (`bounded_file`) to block arbitrary local file reads via dataset/tokenizer preflight paths.
- **B3 Causal Attention & Sliding-Window Fixes (`CRIT-01`):** Updated `EfficientMultiHeadLatentAttention` and `AssemblyOfExperts` in `src/core/models/impressioncore_b3_architecture.py` to apply upper-triangular causal masks across standard, cached, sliding-window, and prefix-cumsum linear attention paths, fixed per-sample 2D batch padding masks (eliminating `mask[0]` batch broadcast), and fixed `recombine_windows()` overlap-add broadcasting and span tracking.
- **TurboQuant Invertibility & Passthrough (`CRIT-02`):** Updated `RandomRotation` in `src/core/quantization/turboquant.py` to use exact QR random orthogonal matrices for non-power-of-2 dimensions (preventing truncated Hadamard inversion error) and fixed `TurboQuantCompressor.compress()` when `enabled=False` to preserve original tensors without `int8` truncation.
- **Quantization Scale & Zero-Tensor Safety (`CRIT-03`):** Replaced unscaled `int8`/`int4` casts in `src/interfaces/web/routes/builder.py` with symmetric per-tensor quantization storing `.__scale__` tensors, and clamped `scale >= 1e-8` in `src/core/export/export_production_model.py` to prevent `NaN` division on all-zero tensors.
- **Regression Tests:** Added `src/tests/core/test_immediate_blockers.py` covering `SEC-01`, `SEC-02`, `SEC-03`, `CRIT-01`, `CRIT-02`, and `CRIT-03`.
- **Phase 2 & 3 Security, Governance & Portability Hardening:**
  - `SEC-04`: Removed repeating-key XOR fallbacks from `src/core/security/identity/cryptographic_core.py`, implemented real `ChaCha20Poly1305` and `AESGCM` encrypt/decrypt, disabled simulated Kyber/Dilithium keygen unless `allow_simulated_pqc=True` (with `quantum_resistant=False`), and fixed an EOF infinite-loop/unbounded-memory DoS in `src/core/security/encryption/aes_encryption.py` (`decrypt_file`).
  - `SEC-05`: Replaced `eval()` in `src/core/knowledge/rule_engine.py` with an AST allowlist evaluator (`_safe_eval_formula`), replaced `eval()` in `src/interfaces/cli/cli_tokenizer_utils.py` with `ast.literal_eval()`, and replaced `os.system()` in `.mcp/vrgc/tools/covenant_guardian.py` with `subprocess.run(..., shell=False)`.
  - `SEC-06`: Gated `trust_remote_code` and added optional `model_revision` pinning in `src/orchestrator/unified_triad.py`.
  - `ARCH-01`: Replaced hardcoded `"status": "success"` stubs in `agent0core/core/guardian_agent.py` with live socket, covenant hash, tool contract, supervisor slot, MCP config, and telemetry inspections.
  - `CRIT-05`: Fixed FAISS memory reconstruction in `src/core/models/impressioncore_b3_architecture.py` (`BrainInspiredTransformerLayer.forward`) to reconstruct retrieved `mem_indices` rather than index `0`.
  - `ARCH-02 / ARCH-03`: Fixed `docker/Dockerfile.python` (`COPY run_server.py ./` + non-root `appuser`), cleaned duplicate/invalid entries and added `websockets>=12.0` + `cryptography>=42.0.0` in `requirements.txt` and `pyproject.toml`, fixed `src/core/security/tests/test_integration_security.py` imports, fixed `src/interfaces/routes/rlm.py` path/interpreter portability, and added local checkpoint directory fallback in `src/interfaces/web/routes/builder.py`.
  - `NOV-01 / DOC-01`: Restricted `MHCProjection` Sinkhorn-Knopp projection in `src/models/layers/mhc.py` to square matrices, and documented preset dimension variance in `README.md`.
  - **Regression Tests:** Added `src/tests/core/test_phase2_phase3_hardening.py`.

## [Unreleased] - 2026-08-26

### Added & Governance

- **10 Laws Authoritative Alignment:** Unified and standardized Kirk LaSalle's 10 Permanent Active Directives across all core governance, covenant, and architecture files (`COPILOT_SACRED_COVENANT.md`, `COPILOT_PRIME_DIRECTIVE.md`, `Permanent_Active_Directives.txt`, `src/interfaces/api_state.py`, `docs/developer/ARCHITECTURE.md`, `docs/reference/Permanent_Active_Directives.md`).
- **Canonical Model Offering Presets:** Added full architecture and training definitions for `b1_39m` (B1 Hope 39M), `b2_50m` (B2 Insight 50M), `b3_504m` (B3 Apex 504M), and `b3_3b` (B3 Ultra 3B MoE) in `src/core/config/presets.py` and frontend `src/interfaces/builder_client/src/lib/constants.js`.
- **Model Definition Auto-Population:** Enhanced React Builder client (`ModelDefinitionPage.jsx`) to auto-populate all architectural and training defaults dynamically when any preset profile is chosen.
- **Model Building & Profile Walkthrough Guide:** Appended comprehensive 10-step model building walkthrough to `docs/user/user_guide.md` and `docs/user_guide.md`, detailing full pipeline instructions from GPU preflight to quantized production deployment.
- **Model Developer Guide:** Authored complete architectural, mathematical, and implementation guide for all models in `docs/developer/model_developer_guide.md`.
- **Model User Guide & Operator Manual:** Authored canonical operator and user manual for building, tuning, and packaging models in `docs/user/model_user_guide.md`.
- **Models Deep Technical Audit & 2026-2027 Roadmap:** Authored comprehensive architectural audit across B1 (39M), B2 (50M), B3 Apex (504M), B3 Ultra (3B MoE), and C1 Triad Plane with production GGUF, INT8/FP16 mixed precision, GQA, and MCP roadmap in `docs/analysis_reports/impressioncore_models_deep_audit_and_roadmap_2026.md`.
- **README & User Guide Overhaul with Detailed Illustrations & Clean Live UI Galleries:** Completely revised `README.md`, `docs/user/user_guide.md`, and `docs/user_guide.md` to incorporate the 2026 canonical model lineup (`b1_39m`, `b2_50m`, `b3_504m`, `b3_3b`, `c1_triad`), Kirk LaSalle's 10 Permanent Active Directives, Unified Model Builder & Live Visualizer features, Agent0Core GGUF supervision, 4 high-detail technical illustrations, and complete galleries of pristine live screenshots from the running ImpressionCore Builder (`builder_live_*`), clean vision tracking (`screenshot53-frontend-kinect.png`), and hardware validation (`TaskManager-GPU_Performance_Screenshot.png`), while purging debug error-annotated images (`screenshot30-snapshot-LLMresponse.png`).
- **Automated Builder Verification Suite:** Authored `src/dev_tools/exercise_builder_site.py` for automated end-to-end exercising of all 9 builder site functions and real model build verification.

### Fixed & Security

- Fixed sparse attention temporary module import in `src/core/attention/attention_manager.py`.
- Enforced API key middleware authentication on `/v1/system/status` in `src/interfaces/triad_api.py`.
- Updated Fourth Law enforcement phrasing across API state and reference directives.

## [Unreleased] - 2026-07-19

### Added

- Integrated GGUF supervisor (`LlamaCppSupervisor`) and 22-task background periodic monitoring agent (`GuardianAgent`) into Python core (`agent0core/core/`).
- Upgraded `agent0core/ui/index.html` to a space-themed Glassmorphism dashboard.
- Created unit test suite in `src/tests/test_agent0_guardian.py`.
