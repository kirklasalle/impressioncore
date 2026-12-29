# Changelog

## Source of Truth Notice

This file is a mirror. Canonical changelog: docs/reference/CHANGELOG.md.
Sync policy: docs/process/DOCUMENTATION_CANONICALIZATION_PLAN_20260718.md.


## [1.0.11] - 2026-12-29

See the [canonical changelog](reference/CHANGELOG.md#1011---2026-12-29) and
[Living Avatar Run & Test Guide](user/LIVING_AVATAR_RUN_AND_TEST_GUIDE.md#3-using-everything-live-in-the-browser-http1270015173)
for passive `Kinect10.dll` boot readiness detection (`1 ready (Xbox 360 Kinect v1)`), truthful
`READY (STANDBY)` capture lifecycle state, `nvidia-ml-py` migration (zero `pynvml` `FutureWarning`),
live NVML **`VRAM Usage`** next to **`RAM Usage`** (`1.84 / 4.0 GB · 46%`), clean Vite build, and
live full-stack `--smoke-test` verification.


## [1.0.10] - 2026-12-10

See the [canonical changelog](reference/CHANGELOG.md#1010---2026-12-10) and
[Living Avatar Run & Test Guide](user/LIVING_AVATAR_RUN_AND_TEST_GUIDE.md#5-workstation-hardware--vram-budget-profile)
for the `orbcloud_vision.py` `ZeroDivisionError` fix + `2.0 s` CPU face-recognition throttle,
`IMPRESSIONCORE_EXTERNAL_LLM=1` CUDA VRAM offload, single CPU `VectorMemoryConnector` reuse,
`ruff check` **0 errors**, and **52/52** passing tests.


## [1.0.9] - 2026-12-10

See the [canonical changelog](reference/CHANGELOG.md#109---2026-12-10) and
[Living Avatar Run & Test Guide](user/LIVING_AVATAR_RUN_AND_TEST_GUIDE.md#logtracing--crash-diagnostics-logslauncher)
for the crash-proof Python launcher orchestrator (`launch_living_avatar.py`), persistent
`logs/launcher/` JSONL + per-service logtracing with secret redaction, Windows UTF-8/non-TTY
hardening, loopback proxy bypass, `--smoke-test` live stack verification, and **49/49** passing tests.


## [1.0.8] - 2026-12-10

See the [canonical changelog](reference/CHANGELOG.md#108---2026-12-10) and
[Living Avatar Run & Test Guide](user/LIVING_AVATAR_RUN_AND_TEST_GUIDE.md) for the one-click
`launch_living_avatar.bat` orchestrator, `start_full_stack_with_monitor.bat` Python 3.10 path
fallback, full operator/test guide, and `README.md` updates.


## [1.0.7] - 2026-12-10

See the [canonical changelog](reference/CHANGELOG.md#107---2026-12-10) and
[Factored R&D Architecture](architecture/FULL_DUPLEX_LIVING_AVATAR_RD_2026.md#13-phase-6-production-polish-kinect-4-mic-auto-init-persistent-piper-sota-biometric-onnx-mode-b-photoreal-video--lora-studio)
for Kinect 4-mic `INuiAudioBeam` auto-init, persistent warm Piper TTS worker (`151–323 ms`),
InsightFace 512-D + WeSpeaker 256-D ONNX auto-discovery, Mode B `PhotorealVideoWorker` + MJPEG
stream, turnkey `/v1/lora/*` Studio UI + 20-prompt Voice Calibration deck, and live workstation
verification (**634 passed** in `src/tests/core/`, **37 passed** across Phase 0–6 suites,
`vite v5.4.21` build **1417 modules**).


## [1.0.6] - 2026-12-09

See the [canonical changelog](reference/CHANGELOG.md#106---2026-12-09) and
[Factored R&D Architecture](architecture/FULL_DUPLEX_LIVING_AVATAR_RD_2026.md#12-phase-5-end-to-end-frontend-live-sensorviseme-bridge--sovereign-virtual-id-studio)
for non-contending `VisionLayerSensorProvider`, server-side `/v1/audio/duplex` ->
`LivingAvatarController` viseme/barge-in bridging, `use_live_sensor` Virtual ID capture,
and full React UI integration (`LivingAvatarCanvas`, `DuplexVoiceBar`, `VirtualIdVoiceModal`)
(**630 passed** in `src/tests/core/`, **33 passed** across Phase 0–5 suites, `vite v5.4.21` build
**1417 modules**).


## [1.0.5] - 2026-12-09

See the [canonical changelog](reference/CHANGELOG.md#105---2026-12-09) and
[Factored R&D Architecture](architecture/FULL_DUPLEX_LIVING_AVATAR_RD_2026.md#11-phase-4-neural-rd-b3-repairs-crit-02crit-04-bit-packed-turboquant-nov-02-4times-4-residual-mhc-nov-01--gcp-spot-lora-record)
for true $4\times 4$ residual `ManifoldHyperConnection` (`NOV-01`), physical sub-byte bit-packed
TurboQuant (`NOV-02`), native B3 repairs (`CRIT-02`–`CRIT-04`), and the GCP Spot LoRA pipeline
(`627 passed` in `src/tests/core/`, `20 passed` in `test_b3_native_inference.py` + `test_turboquant_kv_cache.py`).


## [1.0.4] - 2026-12-09

See the [canonical changelog](reference/CHANGELOG.md#104---2026-12-09) and
[Factored R&D Architecture](architecture/FULL_DUPLEX_LIVING_AVATAR_RD_2026.md#10-phase-3-sovereign-official-virtual-id-vault--gcp--local-piper-vits-voice-cloning-record)
for hard 3D depth anti-spoofing veto (`liveness_detector.py`), 512-D/192-D biometric encoders,
Windows DPAPI + AES-256-GCM + Ed25519 W3C `did:key` Virtual ID Vault, GCP → local zero-VRAM
Piper VITS voice cloning (`voice_cloning_pipeline.py`), and `/v1/identity/*` + `/v1/voice/*`
(`623 passed` in `src/tests/core/`).


## [1.0.3] - 2026-12-09

See the [canonical changelog](reference/CHANGELOG.md#103---2026-12-09) and
[Factored R&D Architecture](architecture/FULL_DUPLEX_LIVING_AVATAR_RD_2026.md#9-phase-2-native-kinect-bridge-v20-spatial-audio-doa-truegaze-and-dual-mode-living-avatar-record)
for compiled `bin/kinect_bridge_enhanced.dll` v2.0 (121-vertex Candide-3 + live `INuiAudioBeam`),
`ISensorProvider`, 4-mic GCC-PHAT spatial DOA, `TrueGazeSolver`, `LivingAvatarController`,
`/v1/avatar/*` + `WS /v1/avatar/stream`, and `LivingAvatarCanvas.jsx` (`618 passed` in `src/tests/core/`).


## [1.0.2] - 2026-12-09

See the [canonical changelog](reference/CHANGELOG.md#102---2026-12-09) and
[Factored R&D Architecture](architecture/FULL_DUPLEX_LIVING_AVATAR_RD_2026.md#8-phase-0-sec-02-sec-06-and-phase-1-implementation--protocol-record)
for `SEC-01`..`SEC-06` (including `git filter-branch` biometric history purge and
`axios ^1.13.2` / `vite ^5.4.21` floors), Law 8 neutrality (`CognitiveState.DECEPTIVE`
removed), real JSON-RPC 2.0 `MCPStdioSession`, and Phase 1 Full-Duplex `/v1/audio/duplex`
(Silero VAD v6 + SSE/NDJSON LLM streaming + viseme TTS + barge-in cancellation).


## [1.0.1] - 2026-11-16

See the [canonical changelog](reference/CHANGELOG.md#101---2026-11-16) and
[remediation addendum](analysis_reports/BUILDER_PLATFORM_AUDIT_20261102.md#immediate-blockers-remediation-addendum--november-16-2026)
for Builder server hardening (`SEC-01`), safe checkpoint loading (`SEC-02`),
Workbench path confinement (`SEC-03`), B3 causal attention fixes (`CRIT-01`),
TurboQuant/export quantization fixes (`CRIT-02`, `CRIT-03`), and Phase 2/3
cryptographic, AST evaluator, Guardian, FAISS, Docker, and portability hardening
(`SEC-04`..`SEC-06`, `ARCH-01`..`ARCH-03`, `CRIT-05`, `NOV-01`, `DOC-01`).

## [Unreleased] - 2026-11-02

See the [canonical repair changelog](reference/CHANGELOG.md#unreleased---2026-11-02)
for local authentication/readiness, real browser chat, explicit Kinect lifecycle,
optional speech readiness, native experiment provenance and verification.
This transitional mirror retains older entries below; current results and
remaining limits are in the [repair addendum](analysis_reports/BUILDER_PLATFORM_AUDIT_20261102.md#repair-addendum--november-2-2026).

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

## [Unreleased] - 2026-07-18

### Added

- Added canonical execution backlog: `docs/process/EXECUTION_APPENDIX_2026_2027.md`.
- Added roadmap execution extensions in `docs/development_roadmap.md` and `docs/process/development_roadmap.md`.
- Added PRD delivery addenda in `docs/prd.md` and `docs/reference/prd.md`.
- Added user/developer guide execution alignment updates.
- Added next-steps execution addenda in `docs/next_steps.md` and `docs/process/next_steps.md`.

### Documentation

- Added documentation index and IDS MCP synchronization requirements for major doc changes.
- Updated `docs/analysis_reports/B_SERIES_BUILDER_DASHBOARD_SECOND_DRAFT_20260718_191233.md` alignment references.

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
