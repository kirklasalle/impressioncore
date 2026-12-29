# Changelog

**Created:** May 10, 2025  
**Updated:** December 29, 2025  
**Author:** Kirk LaSalle; GitHub Copilot  
**Tags:** #ids #standardized_header #docs\reference\CHANGELOG.md #docs\reference\changelog.md #documentation #gpu_optimization #memory_management #testing #transformer #web_interface  
**Category:** Reference Documentation  
**Status:** Active
**IDS Integration:** This document is indexed and searchable via the ImpressionCore Documentation System (IDS).

---

# Changelog


## [1.0.11] - 2026-12-29

### Passive Kinect Readiness Detection, Truthful Capture Lifecycle & Live NVML VRAM Telemetry

- **Passive Kinect/UVC Sensor Discovery & Truthful Standby State (`src/interfaces/routes/system.py`, `src/interfaces/routes/vision.py`, `src/orchestrator/orbcloud_vision.py`, `src/orchestrator/sensory_intelligence.py`):** Added passive `Kinect10.dll` (`NuiGetSensorCount`) and DirectShow sensor enumeration without calling `NuiInitialize` or opening streams so `/v1/system/status` and `/v1/hardware` report connected Kinect v1 / UVC sensors immediately on boot; added `operator_stopped` lifecycle tracking (`False` on boot, `True` only on explicit operator stop); initialized `OrbCloudVision._is_running = False` and guarded `/v1/system/debug`, `/v1/system/verify`, and `/v1/vision/trace`; suppressed virtual `Microsoft RemoteFX Synth3D VSP Driver` false-positive advisories.
- **System-Wide NVML VRAM Telemetry & UI Readiness Fixes (`src/core/utils/gpu_vram_telemetry.py`, `src/interfaces/telemetry_manager.py`, `src/orchestrator/unified_triad.py`, `pyproject.toml`, `src/interfaces/web_client/src/App.jsx`):** Replaced deprecated `pynvml` distribution with `nvidia-ml-py>=12.535.0`; added 1-second-cached `get_system_vram_snapshot()` measuring physical GPU VRAM across Python and external `llama-server.exe`; rendered **`VRAM Usage`** next to **`RAM Usage`** in `SystemStatusOverlay`; preserved `telemetry.system` across `/v1/vision/telemetry` polling; updated `Vision Subsystem` (`READY (STANDBY)`) and `Camera Detection` (`1 ready (Xbox 360 Kinect v1)`) checks so all 6 readiness items pass cleanly on boot.
- **Verification:** Added `src/tests/core/test_readiness_audit_and_vram.py` (`4 passed`), verified **39 passed** across readiness/Kinect/VRAM/launcher suites, `ruff check` **0 errors**, ESLint **0 warnings**, `vite build` **1417 modules**, and live `launch_living_avatar.bat --no-browser --no-pause --smoke-test` **passed** (`cameras_detected=1, kinect_detected=True, operator_stopped=False, vram=1.84/4.0 GB (46.0%)`).


## [1.0.10] - 2026-12-10

### Kinect FPS Recovery & GTX 1050 Ti VRAM Offload Optimization

- **Kinect HCEP Depth Guard & Recognition Throttle (`src/orchestrator/orbcloud_vision.py`):** Clamped zero/near-zero Kinect depth `fz` in `_buffer_loop` and `_update_hcep` (`max(abs(float(fz)), 0.3)`) to stop per-frame `ZeroDivisionError` tracebacks; throttled synchronous CPU `face_recognition` + emotion + liveness checks to a `2.0 s` interval with cached metadata propagation across intermediate frames to eliminate the `~435 ms/frame` pipeline stall.
- **External Local LLM Delegation & CPU Embedding Reuse (`src/orchestrator/unified_triad.py`, `src/orchestrator/vector_connector.py`, `src/interfaces/triad_api.py`, `src/dev_tools/scripts/launch_living_avatar.py`):** Added `IMPRESSIONCORE_EXTERNAL_LLM=1` delegation to local `llama-server` (`8081`) / Ollama (`11434`) via proxy-bypassing `_call_external_llm()`, skipping duplicate FP16 `InternVL2-1B` VRAM loading (`~1.9 GB`); defaulted `VectorMemoryConnector` embeddings to `cpu` (`IMPRESSIONCORE_EMBEDDING_DEVICE=cpu`); reused the existing `get_vector_provider()` instance in `triad_api.py` instead of instantiating a second `SentenceTransformer`.
- **Verification:** Added `src/tests/core/test_fps_and_vram_optimization.py` (`3 passed`), verified **52 passed** across Phase 0–6 + launcher + FPS/VRAM suites, and `ruff check` **0 errors**.


## [1.0.9] - 2026-12-10

### Crash-Proof Living Avatar Launcher & Persistent JSONL Logtracing

- **Python Launcher & Structured Logtracing (`src/dev_tools/scripts/launch_living_avatar.py`, `launch_living_avatar.bat`):** Fixed multi-line `cmd.exe` syntax crash and stale `%ERRORLEVEL%` inside `launch_living_avatar.bat` by moving preflight (`enforce_data_drive()` + `PYTHONPATH` injection), port checks, CUDA `llama-server` / Ollama startup, service supervision, readiness probes (`_NO_PROXY_OPENER` + `NO_PROXY=127.0.0.1,localhost`), and shutdown into `launch_living_avatar.py`, leaving a 49-line pure-ASCII CRLF batch wrapper with crash pause and `logs/launcher/launcher_boot.log`. Added millisecond-timestamped `launcher_latest.log`, structured JSONL `launcher_trace_latest.jsonl`, and per-child `llama_server_latest.log`, `triad_api_latest.log`, `vite_latest.log`, `monitor_latest.log` with `IMPRESSIONCORE_API_KEY` / `Bearer` secret redaction plus `--smoke-test` and `--no-pause`.
- **Windows Console & Sidecar Hardening (`src/interfaces/triad_api.py`, `src/core/utils/vrgc_autonomous_monitor.py`, `src/dev_tools/scripts/run_local_runtime.py`):** Guarded `ConsoleLogger.write()` against `cp1252` `UnicodeEncodeError`, reconfigured stdio to UTF-8, skipped `os.system('cls')` when non-TTY or `IMPRESSIONCORE_NO_CLS=1`, replaced emoji in monitor crash handler, added `logs/launcher/local_runtime_latest.log`, and kept optional monitor exit non-fatal to API/UI.
- **Verification:** Added `src/tests/core/test_launcher_logtracing.py` (`7 passed`), verified **49 passed** across Phase 0–6 + launcher tests, `ruff check` **0 errors**, and live `cmd /c "launch_living_avatar.bat --no-browser --no-pause --smoke-test"` **passed** (`api=200`, `vite=200`, `llm=200`, clean teardown).


## [1.0.8] - 2026-12-10

### All-in-One Launcher, Run/Test Documentation & README Refresh

- **One-Click Living Avatar Launcher (`launch_living_avatar.bat`, `src/dev_tools/scripts/start_full_stack_with_monitor.bat`):** Added root Windows batch launcher performing environment/storage/binary preflight (`--check-only`), live hardware verification (`--verify-hardware`), automatic local CUDA `llama-server` (`8081`) or `--use-ollama` (`11434`) boot, supervised `run_local_runtime.py --monitor` startup (`8000`/`5173`), and automatic browser launch once Vite listens (`--no-browser` opt-out); added explicit `G:\Program Files\Python310\python.exe` fallback to `start_full_stack_with_monitor.bat`.
- **Run/Test Guide & README Sync (`docs/user/LIVING_AVATAR_RUN_AND_TEST_GUIDE.md`, `README.md`):** Documented end-to-end launch modes, browser walkthrough (`Start camera capture`, `Activate Living Avatar`, `3D Twin`/`Photoreal`/`Scan ID`/`Portrait`, `Start Full-Duplex`/`Barge-In`, 3-tab `Virtual ID & Voice` Studio), automated verification commands, and GTX 1050 Ti DisplayPort VRAM budgets; updated `README.md` quick-start, release banner (`v1.0.8`), and Documentation Portal.


## [1.0.7] - 2026-12-10

### Phase 6 Production Polish & Workstation Runtime Provisioning

- **Kinect v1 4-Mic Auto-Init (`src/orchestrator/kinect_connector.py`):** Added `NUI_INITIALIZE_FLAG_USES_AUDIO = 0x10000000` (`Full (C+D+S+A)` primary init with automatic fallbacks), bound `InitAudioCapture(c_void_p)` / `ShutdownAudioCapture()`, initialized `INuiAudioBeam + DMO AEC` automatically on open, and enforced audio teardown prior to `NuiShutdown()`.
- **Persistent Warm Piper TTS & Local Runtime Polish (`src/intelligence/tts_service.py`, `agent0core/core/llm_backend.py`, `agent0core/core/llama_cpp_supervisor.py`):** Added lock-guarded persistent `--json-input` Piper stdio worker with bounded stdout reader queue and `atexit` cleanup (`151–323 ms` warm CPU synthesis vs `846.9 ms` cold, **`0 MiB` VRAM**); fixed `LlamaCppSupervisor` ready-line matching (`listening on http`), added `enable_thinking: False` handling for `LlamaCppBackend`, and added `OllamaBackend.list_models()`.
- **SOTA Biometric ONNX Weights (`src/vision/biometric_encoders.py`):** Installed InsightFace `w600k_mbf.onnx` (512-D) and WeSpeaker `voxceleb_resnet34_LM.onnx` (256-D, dynamic 80-mel input adaptation) in gitignored `static/biometrics/` with automatic `CPUExecutionProvider` discovery (`243.8 ms` combined encode, **`0 MiB` VRAM**).
- **Mode B Photoreal Video & Lip-Sync (`src/vision/photoreal_video_worker.py`, `living_avatar_controller.py`, `routes/avatar.py`, `LivingAvatarCanvas.jsx`):** Added `PhotorealVideoWorker` (`photoreal_portrait_cpu` @ `7.65 ms/frame` JPEG render + VRAM-guarded `MuseTalk` detection), `POST /v1/avatar/photoreal/reference`, `GET /v1/avatar/video/frame`, `GET /v1/avatar/video/stream`, and live Mode B portrait capture + MJPEG streaming in UI.
- **Turnkey GCP Voice & LoRA Studio (`src/interfaces/routes/lora.py`, `triad_api.py`, `VirtualIdVoiceModal.jsx`):** Added `/v1/lora/*` REST endpoints (`status`, `sample`, `gcp/plan`, `register`) enforcing `SAFE_LLM_NEXUS_COMMANDS` + Law 8 neutrality, integrated **Tab 3: Persona & LoRA Studio**, and added a **20-prompt phonetically balanced voice calibration deck** to Sovereign Voice Studio.
- **Verification & Live Benchmarks:** Added Section 13 in `docs/architecture/FULL_DUPLEX_LIVING_AVATAR_RD_2026.md`, `scripts/verify_workstation_live.py`, and `src/tests/core/test_phase6_production_polish.py` (**37 passed** across Phase 0–6 suites, **634 passed** in `src/tests/core/`, **0** ruff/ESLint errors, clean `vite v5.4.21` build across **1417 modules**).


## [1.0.6] - 2026-12-09

### End-to-End Frontend, Live Sensor/Viseme Bridge & Sovereign Virtual ID Studio (Phase 5)

- **Non-Contending Live Vision Sensor Bridge (`orbcloud_vision.py`, `sensor_provider.py`, `triad_api.py`, `routes/avatar.py`, `routes/identity.py`):** Cached latest Kinect Candide-3 121-vertex mesh, 6 Animation Units, normalized 20-joint skeleton, head pose, `raw_depth`, and spatial DOA under `OrbCloudVision._lock`; implemented `VisionLayerSensorProvider` reading strictly from buffered frames while operator capture is active (`_is_running=True`, never opening hardware unprompted); attached to `LivingAvatarController` on boot and added `use_live_sensor=True` support on `/v1/identity/enroll` and `/v1/identity/verify` preserving Kinect 3D depth anti-spoofing veto.
- **Server-Side Viseme & Barge-In Mirror (`full_duplex_pipeline.py`, `routes/audio.py`):** Wired `FullDuplexSession` in `/v1/audio/duplex` to drive `LivingAvatarController.ingest_viseme()` across TTS playback timelines and immediately halt via `set_speaking(False)` on `interrupt()` / `close()`.
- **Full Frontend Integration (`App.jsx`, `LivingAvatarCanvas.jsx`, `DuplexVoiceBar.jsx`, `VirtualIdVoiceModal.jsx`, `fullDuplexAudioClient.js`, `livingAvatarClient.js`):** Added zero-gain mic capture routing (eliminating loopback), bounded WebSocket reconnect, default `LivingAvatarCanvas` panel with Mode A/B toggle and viseme pulse, full-duplex AEC voice bar with instant **Barge-In** and TTFT HUD streaming into chat messages, and **Official Virtual ID & Sovereign Voice Studio** modal (`/v1/identity/*` + `/v1/voice/*`).
- **Verification & Architecture Record:** Added Section 12 in `docs/architecture/FULL_DUPLEX_LIVING_AVATAR_RD_2026.md` and `src/tests/core/test_phase5_end_to_end_integration.py` (**33 passed** across Phase 0–5 suites, **630 passed** in `src/tests/core/`, **20 passed** in `test_b3_native_inference.py` + `test_turboquant_kv_cache.py`, **1 pass** in `runtime-proxy.test.mjs`, **0** ruff/ESLint errors, clean `vite v5.4.21` build across **1417 modules**).


## [1.0.5] - 2026-12-09

### Neural R&D: B3 Repairs, Physical Bit-Packed TurboQuant, 4x4 Residual mHC & GCP Spot LoRA (Phase 4)

- **True $4\times 4$ Residual mHC (`NOV-01`):** Extended `SinkhornKnopp` with exponential barrier stabilization (`use_exp=True`, float32 internal math) and implemented `ManifoldHyperConnection` (`H_pre`, `H_post`, doubly-stochastic `H_res`, RMS dynamic gating, expand/collapse) in `src/models/layers/mhc.py`, wired opt-in into `ImpressionCoreB3Model` via `B3Config.mhc_num_streams` (`1` preserves legacy checkpoints).
- **Physical Sub-Byte Bit-Packing (`NOV-02`):** Implemented vectorized `pack_bits()`/`unpack_bits()` (`1..8` bits per element, exact `uint8` storage for PolarQuant codes + 1-bit QJL signs + `float16` block scales/offsets) and `CompressedTensor.actual_bytes()` in `src/core/quantization/turboquant.py`, delivering real `>3.0x` allocated byte reduction vs FP16 while maintaining `>0.85` cosine similarity.
- **Native B3 Repairs (`CRIT-02`, `CRIT-03`, `CRIT-04`):** Fixed `DynamicPositionEmbedding` incremental `position_offset` RoPE slicing + device/dtype cache rebuild, replaced `AssemblyOfExperts` zero-grad `expert_usage` variance with differentiable Switch-Transformer router auxiliary load-balancing loss, and fixed batched EOS termination, `temperature <= 0.0` greedy decoding, deterministic seeding, and KV-cache clear in `ImpressionCoreB3Model.generate()`.
- **GCP Spot LoRA Adapter Pipeline & Local GGUF Registry:** Added `src/intelligence/lora_adapter_pipeline.py` (`AvatarLoRADatasetBuilder` enforcing `SAFE_LLM_NEXUS_COMMANDS` & Law 8 neutrality, `build_gcp_lora_training_plan()`, `LocalGGUFAdapterRegistry` GTX 1050 Ti VRAM guard) and `scripts/gcp_train_avatar_lora.py` CLI (`--dry-run` verified).
- **Verification & Architecture Record:** Added Section 11 to `docs/architecture/FULL_DUPLEX_LIVING_AVATAR_RD_2026.md` and `src/tests/core/test_phase4_neural_rd_and_lora.py` (**627 passed** in `src/tests/core/`, **30 passed** across Phase 0–4 suites, **20 passed** across `test_b3_native_inference.py` + `test_turboquant_kv_cache.py`, **0** ruff errors, clean `vite v5.4.21` build).


## [1.0.4] - 2026-12-09

### Sovereign Official Virtual ID Vault & GCP → Local Piper VITS Voice Cloning (Phase 3)

- **Hard 3D Depth Anti-Spoofing Veto & Multimodal Encoders:** Upgraded `src/orchestrator/liveness_detector.py` with proportional bbox-to-depth rescaling, Kinect `D13P3` decoding, least-squares 2D plane-residual curvature checks (`residual_rms_mm < 5.0` hard veto blocking both flat photos and tilted flat monitors), and `ActiveChallengeManager` single-use webcam challenges. Added `src/vision/biometric_encoders.py` providing **512-D** `FaceBiometricEncoder` (InsightFace ONNX / local fallback) and **192-D** `VoiceprintEncoder` (WeSpeaker ONNX / `C1..C32` MFCC stats).
- **Windows DPAPI + AES-256-GCM + Ed25519 W3C `did:key` Vault:** Added `src/core/security/identity/virtual_id_vault.py` sealing vault master keys via Win32 `CryptProtectData`/`CryptUnprotectData` (`WindowsDPAPISealer`), encrypting biometric templates & Ed25519 seeds via AES-256-GCM inside SQLite with DID-bound AAD, issuing verifiable `impressioncore.virtual_id.v1` manifests, supporting provenance hash re-signing, and enforcing Law 6 right-to-erasure (`revoke_identity()`).
- **GCP → Local Zero-VRAM Piper VITS Voice Cloning Pipeline:** Added `src/intelligence/voice_cloning_pipeline.py` (`VoiceDatasetCurator` with DOA gating and 22.05 kHz LJSpeech export, `build_gcp_piper_training_plan()`, `SovereignVoiceRegistry`) and `scripts/gcp_train_piper_voice.py` CLI (`--dry-run` verified).
- **Identity & Voice REST API & Protections:** Added `/v1/identity/*` and `/v1/voice/*` routes in `src/interfaces/routes/identity.py` (mounted in `triad_api.py`), declared vault/voice fields in `api_state.py`, and ignored `static/voices/`, `static/virtual_id_vault/`, and `data/voice_datasets/` in `.gitignore`.
- **Verification & Architecture Record:** Added Section 10 to `docs/architecture/FULL_DUPLEX_LIVING_AVATAR_RD_2026.md` and `src/tests/core/test_phase3_virtual_id_and_voice_cloning.py` (**623 passed** in `src/tests/core/`, **26 passed** across Phase 0–3 suites, **0** ruff errors, clean `vite v5.4.21` build).


## [1.0.3] - 2026-12-09

### Native Kinect Bridge v2.0, Spatial Audio DOA, TrueGaze & Dual-Mode Living Avatar (Phase 2)

- **Native Kinect Bridge v2.0 Compiled Live (`src/dev_tools/tools/kinect_bridge_enhanced.cpp` -> `bin/kinect_bridge_enhanced.dll`):** Added `std::mutex` COM locking, full Candide-3 121-vertex `GetFaceMesh()` combining both 11 Shape Units (`GetShapeUnits`) and 6 Animation Units (`GetAUCoefficients`), new exports `GetFaceAnimationUnits()`, `GetFaceShapeUnits()`, `GetFullSkeleton()` (20 joints), `SetBeamAngle()`, and live `INuiAudioBeam` + DMO AEC property configuration (`GetBeamAngle`, `GetSoundSourceAngle`). Updated `build_kinect_bridge.bat --no-pause` and Python ctypes bindings in `src/orchestrator/kinect_connector.py`.
- **Unified Sensor Provider & 4-Mic Spatial DOA:** Added `src/vision/sensor_provider.py` (`ARKIT_52_BLENDSHAPES`, `kinect_au_to_arkit_52()`, `KinectV1SensorProvider` depth liveness, `GenericCameraSensorProvider` OpenCV webcam fallback, `SimulatedSensorProvider`, `SensorProviderManager`) and `src/intelligence/spatial_audio.py` (4-mic Kinect FFT GCC-PHAT SRP azimuth estimation + `fuse_audio_visual_target()`).
- **`TrueGaze` & Dual-Mode Living Avatar Controller:** Implemented biological VOR, main-sequence ballistic saccades, micro-saccadic drift, blinks, and Law 8 cognitive modulation in `src/vision/true_gaze.py`; extended `KinectFusionAdapter.capture_3d_head_mesh()` (`.json` + `.obj` + SHA-256) in `src/orchestrator/kinect_fusion_adapter.py`; built `LivingAvatarController` (`src/orchestrator/living_avatar_controller.py`) with strict `<3.0 GiB` GTX 1050 Ti VRAM guard and ROS2 telemetry `impressioncore.robotics.hcep.v1`.
- **Avatar API, Proxy & Browser Dual-Mode Canvas:** Added `GET /v1/avatar/state`, `POST /v1/avatar/mode`, `POST /v1/avatar/fusion/capture`, `GET /v1/avatar/robotics/telemetry`, `WS /v1/avatar/stream`, and `/avatar_meshes` mount in `src/interfaces/routes/avatar.py` + `triad_api.py` + `runtime-proxy.mjs`; updated `NeuralFaceMesh.jsx` (121-pt support) and added `LivingAvatarCanvas.jsx` + `livingAvatarClient.js`.
- **Verification & Architecture Record:** Updated `docs/architecture/FULL_DUPLEX_LIVING_AVATAR_RD_2026.md` (Section 9) and added `src/tests/core/test_phase2_kinect_and_living_avatar.py` (**618 passed** in `src/tests/core/`, **21 passed** across Phase 0+1+2 suites including compiled x64 DLL ABI checks, **0** ruff/ESLint errors, clean `vite v5.4.21` build).


## [1.0.2] - 2026-12-09

### Security, Law 8 & Full-Duplex Avatar Foundation (Phase 0 + Phase 1)

- **Biometric History Purge & Media Containment (`SEC-02`):** Purged 45 JPEG captures and 22 `.webm` voice recordings from local `main`, `v1.0.0`, and `v1.0.1` git history via `git filter-branch` + `git gc --prune=now --aggressive`; updated `.gitignore`; moved `/audio` static mounts and TTS outputs out of `logs/` to `static/audio_cache/`; gated Triad snapshot persistence behind `IMPRESSIONCORE_PERSIST_CAPTURES=1`; added streaming 10 MiB / container-header validation to `/v1/audio/upload` and `/v1/audio/upload_file`.
- **Sandbox, Auth, Safe Deserialization & Dependency Hardening (`SEC-01`, `SEC-03`..`SEC-06`, `CRIT-05`):** Confined `NexusInterpreter._get_safe_path()` (`is_relative_to`), defaulted `allow_file_ops=False`, and enforced `SAFE_LLM_NEXUS_COMMANDS` in `unified_triad.py`; closed auth gaps in `agent0core/api.py`, `src/interfaces/web/server.py`, and `hcep_avatar_server.py`; constrained `LlamaCppSupervisor` GGUF paths; replaced `pickle` face stores with `.json`; enforced `weights_only=True` in `B3NativeInference`; fixed `int16` RMS overflow and removed silent `recognize_google()` exfiltration in `orbcloud_audio.py`; extracted `_resolve_trust_remote_code()`; raised `src/interfaces/web_client/package.json` floors to `axios ^1.13.2` and `vite ^5.4.21`.
- **Law 8 Compliance & Triad Fixes (`NOV-03`, `ARCH-01`, `ARCH-04`):** Removed `CognitiveState.DECEPTIVE` in `src/vision/hcep.py` (neutral `REFLECTIVE`/`NEUTRAL`), preserved `current_hcep_prompt` on visual turns and unified `GENERATE-IMAGE` execution in `unified_triad.py`, and bounded session/audio buffers (`HCEPSession.readings`, `AvatarEngine.history`, `STTService.audio_queue`).
- **Real Async JSON-RPC 2.0 MCP Client (`ARCH-02`):** Upgraded `agent0core/core/tools/mcp_bridge.py` with `MCPStdioSession` (`initialize`, `notifications/initialized`, `tools/list`, `tools/call`, bounded stderr capture, `.mcp/` path confinement) and aligned `.mcp/mcp-settings.json` canonical server keys (`goliath`, `ids`, `eds`, `ipa`, `vrgc`, `dpa`, `web-search`, `loc`).
- **Phase 1 Full-Duplex Voice Pipeline:** Added `src/intelligence/streaming_text.py` (`ThinkingTagFilter`, `SentenceChunker`), SSE/NDJSON `generate_stream()` (`cache_prompt`, `think: False`, cancellation) and Pascal `sm_61` `q8_0` KV-cache flags in `agent0core/core/llm_backend.py` & `llama_cpp_supervisor.py`, stateful CPU `SileroVADBackend` (`silero_vad_v6.onnx`) + `StreamingVADDetector` in `src/intelligence/vad_engine.py`, `STTService.transcribe_pcm16()`, pluggable Piper/Kokoro/`pyttsx3`/PCM `TTSService.synthesize_chunk()` + `estimate_viseme_timeline()`, `FullDuplexSession` (`src/orchestrator/full_duplex_pipeline.py`), `/v1/audio/duplex` + `/v1/audio/duplex/status` routes (`src/interfaces/routes/audio.py`), and browser `FullDuplexAudioClient` (`src/interfaces/web_client/src/services/fullDuplexAudioClient.js`).
- **Architecture & Tests:** Authored `docs/architecture/FULL_DUPLEX_LIVING_AVATAR_RD_2026.md` and added `src/tests/core/test_phase0_avatar_security.py` + `src/tests/core/test_phase1_full_duplex_and_mcp.py` (**612 passed** in `src/tests/core/`, **5 passed** in `test_b3_native_inference.py`, **1 pass** in `runtime-proxy.test.mjs`, clean Vite v5.4.21 build).


## [1.0.1] - 2026-11-16

### Security & Immediate Blockers Fixed

- **Builder Server Hardening (`SEC-01`):** `src/interfaces/web/server.py` now binds `127.0.0.1` by default (`IMPRESSIONCORE_BUILDER_HOST`), disables Werkzeug debug mode unless `IMPRESSIONCORE_DEBUG=1`, replaces wildcard CORS with `get_allowed_origins()`, strips query parameter dumps from trace logs, and enforces `X-API-Key` (`IMPRESSIONCORE_API_KEY`) or session authentication on `/api/*`.
- **Safe Checkpoint Loading (`SEC-02`):** Enforced `weights_only=True` on active checkpoint loads in `src/interfaces/web/routes/builder.py`, `src/core/assembly_of_experts.py`, and `src/core/models/impressioncore_b3_architecture.py`, with allowed-root path confinement in `builder.get_model_tokenizer()`.
- **Workbench File-Read Confinement (`SEC-03`):** Confined `workbench.bounded_file()` in `src/interfaces/web/routes/workbench.py` to resolved project/data/checkpoint/configured roots.
- **B3 Causal Attention & Sliding-Window Fixes (`CRIT-01`):** Enforced causal masking and per-sample 2D padding masks across `EfficientMultiHeadLatentAttention` (standard, cached, sliding-window, and prefix-cumsum linear attention) and `AssemblyOfExperts.routing_attention`, and fixed `recombine_windows()` span tracking and `(1, seq_len, 1)` normalization.
- **TurboQuant Invertibility & Passthrough (`CRIT-02`):** Fixed `RandomRotation` in `src/core/quantization/turboquant.py` to use exact QR orthogonal matrices on non-power-of-2 dimensions and preserved float tensors when `enabled=False`.
- **Quantization Scale & Zero-Tensor Safety (`CRIT-03`):** Replaced destructive `int8`/`int4` casts in `builder.py` with scale-preserving symmetric quantization (`__scale__`) and clamped `scale >= 1e-8` in `src/core/export/export_production_model.py`.
- **Verification:** Added `src/tests/core/test_immediate_blockers.py`.
- **Phase 2 & 3 Security, Governance & Portability Hardening:** Hardened `cryptographic_core.py` (real `ChaCha20Poly1305` / `AESGCM`, removed XOR fallback, gated simulated PQC `SEC-04`), replaced `eval()`/`os.system()` (`SEC-05`), gated `trust_remote_code` in `unified_triad.py` (`SEC-06`), replaced `GuardianAgent` stubs with real runtime checks (`ARCH-01`), fixed FAISS index reconstruction (`CRIT-05`), repaired `Dockerfile.python` / `requirements.txt` / `pyproject.toml` / `test_integration_security.py` / `rlm.py` / `builder.py` checkpoint fallback (`ARCH-02`, `ARCH-03`), restricted `MHCProjection` Sinkhorn-Knopp to square matrices (`NOV-01`), and added `README.md` preset matrix alignment note (`DOC-01`) with regression tests in `src/tests/core/test_phase2_phase3_hardening.py`.

## [Unreleased] - 2026-11-02

### Fixed

- Repaired local sensory browser/API authentication with a guarded loopback
  same-origin gateway, server-only credentials, HTTP/media/WebSocket coverage,
  CORS-correct errors and owned-child supervision.
- Real model failures, missing/mock readiness and empty/failed generation now
  fail explicitly. Existing InternVL2-1B produced a real browser reply; external
  pretrained identity is distinguished from native B-series execution.
- Added explicit camera Start/Stop and stream health. Fixed SDK frame-release
  buffer starvation, truthful RGB/IR and physical/logical identity, and normal
  stopped-state health polling.
- Added optional `speech` dependency setup and verified cached CPU Whisper
  readiness without enabling microphone listening.

### Added

- Native measured run identity, explicit prefix objective, schema-2 checkpoint
  identity and hashed export manifest; unsupported offering executions remain
  unavailable/uncertified rather than silently relabelled.
- Focused runtime/auth/sensor/native regressions, local gateway boundary tests,
  scoped frontend lint configuration and successful real browser checks.
- [Repair evidence and remaining release gates](../analysis_reports/BUILDER_PLATFORM_AUDIT_20261102.md#repair-addendum--november-2-2026),
  synchronized operator guidance, status notices and prioritized backlog.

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

- WS1: Added `src/core/config/offering_manifest.py` — offering preset schema validator with startup validation.
- WS1: Added 43 new tests for offering preset schema and manifest validation (`test_offering_presets.py`, `test_offering_manifest.py`).
- WS5: Ratcheted coverage gate from 9% to 10% — M1 quality gate target reached. 649+ tests collected.
- WS4: Integrated GGUF model supervisor (`LlamaCppSupervisor`) and 22-task background periodic monitoring agent (`GuardianAgent`) into Python core (`agent0core/core/`).
- WS4: Exposed supervisor and guardian routes via FastAPI server in `agent0core/api.py`, including slots management, model loading/unloading, and task control (run/toggle).
- WS4: Upgraded `agent0core/ui/index.html` to a premium space-themed Glassmorphism dashboard featuring real-time telemetry, model load controls, task controls, and real-time logs.
- WS5: Created unit test suite in `src/tests/test_agent0_guardian.py` verifying slots config, task toggling, and direct self-healing. Passed all 5 tests.

### Security

- WS6: Replaced placeholder API key verification in `src/services/text_generation/api.py` with `hmac.compare_digest` constant-time comparison.
- WS6: Added development/production mode split — auth bypassed when `IMPRESSIONCORE_API_KEY` env var is not set.
- WS6: Integrated directive integrity self-healing in GuardianAgent to restore active directives from backups on detection of modification or missing files.

### Documentation

- Updated SAP Status Audit with current session progress.
- Updated canonical changelog with M1 execution deliverables.

## [Unreleased] - 2026-07-18

### Added

- Added canonical execution backlog: `docs/process/EXECUTION_APPENDIX_2026_2027.md`.
- Added roadmap execution extensions in `docs/development_roadmap.md` and `docs/process/development_roadmap.md`.
- Added PRD delivery addenda in `docs/prd.md` and `docs/reference/prd.md`.
- Added user/developer guide execution alignment updates.
- Added next-steps execution addenda in `docs/next_steps.md` and `docs/process/next_steps.md`.

### Documentation

- Added documentation index and IDS MCP synchronization requirements for major doc changes.
- Added immediate execution window alignment in canonical roadmap, next-steps, and PRD documents.
- Converted roadmap, next-steps, and PRD mirror files to pointer-only mode.
- Updated mirror synchronization checklist status for pointer-only transitions.

## [Unreleased] - 2025-05-17

### Fixed

- Resolved multiple import errors in `src/core/utils/memory_optimization/__init__.py` and `src/tests/test_memory.py`.
- Corrected `MockModule` output shape in `src/tests/test_memory.py` to pass `test_optimize_memory_usage`.
- Added missing `fetch_layer_to_gpu` function to `src/core/utils/memory_optimization/cpu_offload.py`.
- Created `cpu_offload.py` module in `src/core/utils/memory_optimization/`.
- Fixed relative import paths in `src/web/tests/conftest.py` and `src/user_data/web/tests/conftest.py`.
- Created `src/models/diffusion/diffusion_layers.py` and `src/models/transformer_layer.py`.

### Added

- Comments to `MockModule` and `test_optimize_memory_usage` in `src/tests/test_memory.py` for clarity after power outage incident.
