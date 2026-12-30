# ImpressionCore Full-Duplex Living Avatar & Official Virtual ID — Factored R&D Architecture (2026)

**Status:** Active R&D & Engineering Architecture Contract (Post-Audit Factored Plan)  
**Target Objective:** Real-time, full-duplex, living 3D/Video AI Avatar & sovereign Official Virtual ID using Xbox 360 Kinect v1 (`G:\Kinect`) or any generic camera, local LLM, Agent0Core harness, and 8-server MCP fleet.  
**Reference Hardware Profile:** Windows 10 Pro 64-bit · Intel Core i5-4460 @ 3.20 GHz (Haswell, 4C/4T, AVX2) · 32 GB Dual-Channel DDR3-1560 (~24.9 GB/s) · NVIDIA GeForce GTX 1050 Ti 4 GB (Pascal GP107, `sm_61`, 6 SMs, 3.28–3.40 GiB usable free VRAM with display attached, 112 GB/s GDDR5, no Tensor Cores) · SATA SSDs · Realtek HD Audio · Xbox 360 Kinect v1.

---

## 1. GTX 1050 Ti (Pascal GP107, `sm_61`) Hardware "Unlocking" R&D: Myth vs. Engineering Reality

### 1.1 Hardware Claims Evaluated Against Measured Silicon Physics

| Claimed "Unlock" | Technical Reality on GTX 1050 Ti (GP107) | Verdict for ImpressionCore |
|---|---|---|
| **Physical BGA 4 GB → 8 GB VRAM mod** | Requires BGA rework station desoldering, sourcing higher-density GDDR5 chips, and custom VBIOS strap patching. Still bottlenecked by a narrow 128-bit bus (112 GB/s) and 6 SMs. | **Reject** — high bricking risk, impractical for reproducible user hardware. |
| **Software SM / CUDA Core / Tensor Core unlock** | GP107 on the GTX 1050 Ti is already the full uncut 6-SM (768 CUDA core) silicon die, has **zero Tensor Cores**, and executes native FP16 at 1:64 rate. Live benchmark (`torch 2.5.1+cu121`) measured **FP32 2048² GEMM = 1.561 TFLOPS (11.01 ms)** vs. **FP16 = 1.353 TFLOPS (12.70 ms)** — FP16 compute is **15.3% slower** than FP32. Community `gpu-unlock`/`nvdriver` tools target RTX 20/30/40 Tensor/P2P limits, not Pascal GP107. | **Reject (Impossible)** — no hidden SMs or Tensor units exist to unlock. |
| **`vgpu_unlock` (Linux/KVM)** | Spoofs consumer Pascal PCI IDs as Tesla P4/Quadro for Proxmox/KVM `mdev` VM slicing. Adds zero VRAM or FLOPS and does not apply to bare-metal Windows 10. | **N/A** — virtualization slicing only. |
| **NVENC Concurrent Session Patch** | Unlocks consumer GeForce concurrent NVENC stream cap (>3–8 streams). ImpressionCore's single-user local avatar needs only 1 WebRTC stream. | **Optional / Not needed** for single-user avatar. |
| **Haswell iGPU (HD Graphics 4600) AI compute offload** | Limited to WDDM 1.3 and DDR3-1560 (~24.9 GB/s); lacks Intel Shared GPU Memory Override (Core Ultra / Arc only). OpenCL/Vulkan inference on HD 4600 stalls severely behind GDDR5. | **Reject for compute** — use HD 4600 strictly for display output. |

### 1.2 Verified Zero-Risk Hardware "Unlocks" Recommended for This Rig

1. **Display-on-iGPU VRAM Recovery (+450–650 MiB Free CUDA VRAM):**
   - Windows DWM and the 1920×1200 HP Z24x desktop currently consume **521–739 MiB** of the 4,096 MiB GTX 1050 Ti VRAM before ImpressionCore launches, leaving **3,357–3,484 MiB (~3.28 GiB)** free.
   - **Action:** Enable *IGPU Multi-Monitor* in the Lenovo BIOS and connect the primary monitor to the motherboard HD 4600 output while keeping the GTX 1050 Ti dedicated exclusively to CUDA/compute. Desktop composition and browser UI move to the 32 GB DDR3 pool, recovering usable CUDA VRAM to **~3.85–3.95 GiB**.
2. **Pascal `DP4A` INT8 Acceleration via `llama.cpp` CUDA (`sm_61`):**
   - While Pascal lacks Tensor Cores, GP107 (`sm_61`) supports hardware **INT8 `DP4A`** (`__dp4a`) instructions. Serving **GGUF `Q4_K_M` / `Q8_0`** via `llama.cpp` achieves **3–5× faster token throughput** and **3–4× lower VRAM** than PyTorch FP16 `transformers`.
   - **CUDA Sunset Guardrail:** PyTorch 2.8+ (CUDA 12.8 wheels) and NVIDIA CUDA 13.0 **dropped Pascal (`sm_61`)**. Pin local PyTorch environments to **`torch>=2.5.1,<2.8` (`cu121`/`cu126`)**. Build `llama.cpp` locally with the installed CUDA 12.8 toolkit targeting compute capability 6.1:
     ```powershell
     cmake -B build -DGGML_CUDA=ON -DCMAKE_CUDA_ARCHITECTURES=61
     ```
   - Benchmark `GGML_CUDA_DISABLE_FUSION=1` (mitigates known Pascal `MMVQ` kernel fusion regressions) and keep `flash_attn=False` by default on `sm_61`.
3. **Modest GDDR5 Memory Clock Tuning (+500–800 MHz):**
   - Autoregressive LLM decode is memory-bandwidth-bound on GTX 1050 Ti's 112 GB/s bus; conservative GDDR5 overclocking yields ~8–12% direct tok/s improvement without modifying silicon/VBIOS.
4. **Hybrid Google Cloud (GCP) Train-Cloud / Run-Local Pipeline:**
   - Pretraining a competitive conversational LLM from scratch requires $10^{11}$–$10^{13}$ tokens; even a Chinchilla-optimal 300M model (6B tokens) at 1.56 TFLOPS FP32 takes ~30+ continuous GPU-days.
   - **Architecture Split:** Offload heavy training—LoRA persona/style adapters, `Nexus-L`/MCP tool-calling fine-tunes on Qwen3/Qwen2.5, native B3 architectural experiments, and custom **Piper VITS / Chatterbox** voice-cloning training—to **GCP Spot GPUs (L4 24 GB / T4 / A100)**, then export quantized **`GGUF Q4_K_M`** + **`ONNX`** artifacts back to the local GTX 1050 Ti for sovereign, zero-cloud-latency execution.

---

## 2. Continued Local LLM Usability Matrix (3.28 GiB Stock vs. ~3.85 GiB iGPU-Offload)

| Model (GGUF `Q4_K_M`) | Disk / Cache Status | Est. VRAM (Weights + 4k Q8_0 KV) | Est. Speed (`sm_61`) | Tool Calling & Modes | Role in ImpressionCore Avatar |
|---|---|---|---|---|---|
| **`Qwen3-1.7B`** (`Q4_K_M`) | Pull/quantize GGUF (~1.15 GB) | **~1.6 GB** | **18–22 tok/s** | Native `--jinja` tool calling; `/no_think` yields sub-200 ms TTFT *(handle thinking tags cleanly in parser)* | **Primary Full-Duplex Speech Brain** (leaves ~1.7–2.2 GiB VRAM for avatar/TTS). |
| **`Qwen2.5-3B-Instruct`** (`Q4_K_M`) | Pull GGUF (~1.93 GB) | **~2.4–2.6 GB** | **12–16 tok/s** | Strongest sub-4B structured JSON / MCP tool calling | **Primary Conversational + Tool Brain** (ideal with 8k Q8_0 KV cache once iGPU display offload frees ~3.85 GiB). |
| **`qwen3-vl:2b`** | **Installed** (Ollama, 1.9 GB) | **~2.2–2.8 GB** *(res-dependent)* | **14–19 tok/s** (text) | Multimodal vision-language | **Async Scene Observer** (0.5–1 Hz bounded-resolution background thread; never blocks speech turns). |
| **`llama3.2:3b`** | **Installed** (Ollama, 2.0 GB) | **~2.5 GB** | **12–15 tok/s** | Mature chat + function calling | Drop-in 3B conversational fallback. |
| **`driaforall/tiny-agent-a:1.5b`** | **Installed** (Ollama, 1.6 GB) | **~1.8 GB** | **18–22 tok/s** | Tuned for agentic tool dispatch | Lightweight Agent0Core / MCP router fallback. |
| **`gemma3:1b`** | **Installed** (Ollama, 815 MB) | **~1.2 GB** | **25+ tok/s** | Ultra-fast text synthesis | Ultra-low-latency conversational fallback. |
| **`qwen3-embedding:0.6b`** | **Installed** (Ollama, 639 MB) | **CPU / ~0.7 GB** | Fast | Dense embeddings | **UKS / FAISS CPU RAG** (<15 ms pre-turn memory recall). |
| **`GPT-2` (124M–1.5B)** | Cached (`F:\models\base\gpt2_small`) | <1 GB | Fast | Pre-instruct 2019 baseline | **Retired** from conversational serving; smoke-test fixture only. |
| **7B+ S2S / `gemma4:e2b` (7.2 GB) / `qwen3-vl:4b` (3.3 GB)** | Installed / External | **4.5–8+ GB** | **<4 tok/s** (PCIe/DDR3 spill) | OOM / swap thrash | **Hard Excluded from GPU Duplex Path** (DDR3-1560 ~24.9 GB/s collapses real-time latency >2–5 s). |

### Prompt-Cache Preservation Strategy for Multi-Turn Tool Loops
When `llama-server` executes multi-turn `Nexus-L` or MCP tool loops, keep the static system prompt + tool definitions as an invariant prefix and append tool outputs strictly at the tail without mutating earlier system context. This preserves `llama.cpp` KV slot prefix caching so TTFT remains <200 ms across back-and-forth tool calls.

---

## 3. HCEP (`HCEP` & `SkyrimTrueGaze`) → ImpressionCore Avatar & Robotics Integration

*References:* [`github.com/kirklasalle/HCEP`](https://github.com/kirklasalle/HCEP) · [`github.com/kirklasalle/SkyrimTrueGaze`](https://github.com/kirklasalle/SkyrimTrueGaze)

HCEP is a production multimodal perception and oculomotor kinematics framework whose first deployed product (`SkyrimTrueGaze`) models biological eye mechanics—**ballistic saccades, vestibulo-ocular reflex (VOR), micro-saccadic drift, and cognitive gaze behaviors**. ImpressionCore and Robotics are its next two target domains:

1. **Upgraded HCEP Sensor & Oculomotor Loop:**
   - Replace coarse head-pose-only gaze estimation with **true iris/pupil gaze vectors** (MediaPipe Iris / Kinect FaceTrackLib) fused with 6-DoF head pose, blink dynamics, and Action Units (AUs).
   - Output **continuous probabilistic conversational signals** (`eye_contact_prob`, `turn_yield_prob`, `engagement_score`, `affect_valence_arousal`) to drive the WebGL/Video Avatar's `TrueGaze` eye solver (mirroring VOR when head moves, natural saccadic micro-drift during speech, and gaze aversion during `THINKING`/`REMEMBERING`).
2. **Robotics Telemetry Bridge:**
   - Expose the same HCEP + Kinect 3D skeleton/DOA stream over a versioned WebSocket / ROS2-ready JSON schema (`timestamp`, `speaker_doa_deg`, `user_xyz_m`, `gaze_vector`, `cognitive_state`, `confidence`) so physical robotic heads/torsos consume identical social-gaze dynamics.
3. **10 Laws & Law 8 Strict Neutrality:**
   - `CognitiveState.DECEPTIVE` is **permanently removed** from [`src/vision/hcep.py`](../src/vision/hcep.py) and replaced with neutral `CognitiveState.REFLECTIVE` (`EmotionalValence.NEUTRAL`), preventing unscientific pseudoscientific deception labeling or demographic bias in downstream LLM prompts or identity checks.

---

## 4. Dual Protocol Evolution: `Nexus-L` + `MCP`

ImpressionCore intentionally evolves **both** `Nexus-L` and `MCP` as complementary layers with a strict security boundary:

| Dimension | `Nexus-L` (Internal Symbolic Cognitive IR) | `MCP` (JSON-RPC Tool & World Interface) |
|---|---|---|
| **Strengths** | Ultra-compact S-expressions (`~5–15` tokens vs `~60–150` JSON tokens); supports control flow (`IF`, `COND`, `LET`, `PIPELINE`), RLM context recursion, and Law 9 auditable thought traces. | Standardized process-isolated stdio/SSE transport; rich JSON Schema validation; plug-and-play external ecosystem (Goliath, IDS, DPA, VRGC, IPA, EDS, LOC, WebSearch). |
| **Weaknesses / Risks** | Regex extraction from raw LLM output can trigger unguarded side effects (`FILE-WRITE` RCE if unsandboxed). | Higher token verbosity in 1.7B–3B context windows; extra IPC round-trip per call. |
| **Target Architecture** | **Sandboxed Cognitive IR:** Restrict LLM-emitted `Nexus-L` strictly to read-only memory/context/telemetry & internal cognitive directives (`SAFE_LLM_NEXUS_COMMANDS`), banning raw filesystem writes. | **Sole Side-Effect Execution Sink:** Upgrade `MCPBridge` from stub to a real async `mcp` SDK `ClientSession` (`stdio_client`) gated by `GuardianAgent` HITL approval for any state-mutating action. |

---

## 5. Kinect v1 4-Mic Array, Multi-Mic Spatial Geometry & Sovereign Voice Cloning

1. **4-Mic Hardware AEC & 3D Geometric Positioning (`G:\Kinect` + Generic Multi-Mic):**
   - Repair [`kinect_bridge_enhanced.cpp`](../../src/dev_tools/tools/kinect_bridge_enhanced.cpp) to properly retain `INuiAudioBeam` + Kinect Audio DMO (enabling hardware Acoustic Echo Cancellation + beam steering) and compute real sound-source angle + confidence alongside multi-mic **GCC-PHAT Time-Difference-of-Arrival (TDOA)** triangulation.
   - Fuse audio DOA vectors with Kinect RGB-D / webcam coordinates so the Avatar (and downstream Robotics targets) locks gaze onto the active human speaker in 3D room geometry while isolating clean single-speaker audio.
2. **Two-Tier Sovereign Voice Cloning Pipeline:**
   - **Tier A — Sovereign Zero-VRAM Custom Voice (Recommended Daily Driver):** Capture clean isolated speech via the 4-mic array → train a custom **Piper VITS ONNX** voice checkpoint on **GCP GPU** → deploy locally on CPU (**~60–150 MB RAM, 0 MiB VRAM, <40 ms first-chunk latency**, with native `espeak-ng` phoneme-to-viseme timestamps for exact lip-sync).
   - **Tier B — Instant Zero-Shot Voice Cloning:** Use **OpenVoice v2** (~0.5 GB tone-color converter over fast base TTS) or **Chatterbox** (<4 GB VRAM) when zero-shot cloning from a short 5–10 s reference clip is required, gated by `RuntimeModeController` so GPU VRAM remains `<3.0 GiB`.

---

## 6. Dual-Mode Living Avatar (Seamless Toggle) & Official Virtual ID Vault

### 6.1 Seamless Dual-Mode Avatar Toggle
`RuntimeModeController` arbitrates or lets the user toggle seamlessly between two live avatar renderers sharing one canonical `AvatarFrameState` (60 Hz target: 52 ARKit blendshapes, `TrueGaze` eye pitch/yaw, head 6-DoF quaternion, upper-body Kinect joints, audio amplitude/viseme curve):
- **Mode A — Expressive 3D Digital Twin (Default 60 FPS, `<150 MiB` WebGL VRAM):**
  - Browser `Three.js` renderer driving either a stylized/VRM character or a user-likeness 3D head mesh rigged to 52 ARKit blendshapes, with `SkyrimTrueGaze` oculomotor kinematics, breathing/blinking/micro-saccades, and Kinect 20-joint upper-body retargeting.
- **Mode B — Photorealistic Likeness (Kinect Fusion 3D Head / Optional MuseTalk Video):**
  - **Offline/Enrollment Capture:** Use `G:\Kinect` **`Microsoft.Kinect.Toolkit.Fusion`** (`ColorReconstruction`) to scan the user's true 3D textured head/bust (or single/multi-photo 3DMM reconstruction on generic webcams) into a rigged `.glb`.
  - **Live Video Option:** Optionally activate FP16 `256×256` **MuseTalk** latent face-patch inpainting when paired with ≤1.7B Q4 LLM so peak GPU VRAM remains strictly `<3.0 GiB`.

### 6.2 Official Virtual ID Vault
- **Real Multimodal Biometrics:** InsightFace `buffalo_s` ONNX (512-D face) + WeSpeaker/ECAPA-TDNN ONNX (voiceprint) + **hard Kinect 3D depth anti-spoofing veto** (or active randomized head-pose + spoken challenge on generic webcams).
- **Cryptographic Root of Trust:** Store templates in **AES-256-GCM** encrypted SQLite (zero plaintext `.pkl` files); seal the user's **Ed25519** signing key via Windows **DPAPI / TPM 2.0** and issue a signed **W3C DID + Avatar Provenance Manifest** binding biometric commitment, 3D mesh hash, voice checkpoint hash, and UKS ownership.

---

## 7. Factored 5-Phase Execution Roadmap

- **Phase 0 — Immediate Security, Law 8 & Stability Blockers (Current):** Sandbox `Nexus-L`, purge/ignore runtime biometric media, close Agent0Core/Builder/HCEP auth & GGUF traversal, enforce `weights_only=True` + JSON face store, fix `orbcloud_audio` `int16` RMS overflow + remove Google cloud exfil, remove `CognitiveState.DECEPTIVE` (Law 8), fix `.mcp/mcp-settings.json` & `MCPBridge`, bound session/audio buffers.
- **Phase 1 — Sub-400 ms Full-Duplex Voice + Streaming GGUF Brain + Real MCP Client:** WebRTC audio transport (AEC + barge-in) → Silero VAD → Faster-Whisper `tiny.en` int8 → streaming `llama.cpp` (`sm_61` CUDA) / Ollama (`Qwen3-1.7B` / `Qwen2.5-3B` + async `qwen3-vl:2b` observer) → Piper/Kokoro streaming TTS with phoneme timings + real `mcp` stdio `ClientSession`.
- **Phase 2 — Native Kinect Bridge Repair + Dual-Mode 3D/Video Living Avatar:** Fix `kinect_bridge_enhanced.cpp` (`GetShapeUnits` + `GetAUCoefficients`, 121 vertices, mutex, 4-mic DMO AEC/DOA); unify Kinect + MediaPipe behind `ISensorProvider`; build Three.js 52-blendshape + `TrueGaze` renderer, Kinect Fusion 3D scanner, and optional VRAM-gated MuseTalk video mode.
- **Phase 3 — Sovereign Official Virtual ID & Voice Cloning:** Deploy InsightFace + WeSpeaker + depth-veto liveness + DPAPI/TPM Ed25519 Virtual ID Vault + GCP-trained custom Piper user voice.
- **Phase 4 — Continued Neural R&D:** Repair native B3 (`CRIT-02`–`CRIT-04`), bit-packed TurboQuant (`NOV-02`), true $4\times 4$ residual mHC (`NOV-01`), and train GCP LoRA adapters for Qwen3/Qwen2.5 Avatar persona + `Nexus-L`/MCP tool dispatch.

---

## 8. Phase 0, `SEC-02`, `SEC-06`, and Phase 1 Implementation & Protocol Record

### 8.1 Completed Repository & Security Hardening (`SEC-01`..`SEC-06`, `NOV-03`, `ARCH-01`..`ARCH-04`)
- **`SEC-01` (`Nexus-L` Sandbox):** Enforced `Path.resolve(strict=False).is_relative_to(...)` path confinement, default `allow_file_ops=False`, and `SAFE_LLM_NEXUS_COMMANDS` allowlist on LLM-emitted S-expressions in [`src/orchestrator/nexus_interpreter.py`](../../src/orchestrator/nexus_interpreter.py) and [`src/orchestrator/unified_triad.py`](../../src/orchestrator/unified_triad.py).
- **`SEC-02` (Git History Purge & Media Containment):** Rewrote local branches (`main`) and tags (`v1.0.0`, `v1.0.1`) via `git filter-branch` + `git reflog expire` + `git gc --prune=now --aggressive`, removing all 45 JPEGs and 22 `.webm` recordings from local history (`git log --branches --tags --oneline` returns empty); ignored capture/voice directories in [`.gitignore`](../../.gitignore), moved `/audio` static mounts and TTS outputs out of `logs/` to `static/audio_cache/`, gated auto-disk snapshots behind `IMPRESSIONCORE_PERSIST_CAPTURES=1`, and added streaming 10 MiB / magic-byte validation on audio uploads.
  - **Operator Action Required for Remote Origin:** Because automated tooling does not push credentials to remote origins without explicit prompt action, sync the rewritten history to GitHub manually when ready:
    ```powershell
    git push --force-with-lease origin main
    git push --force origin v1.0.0 v1.0.1
    ```
- **`SEC-03` & `SEC-04` (Auth, Traversal & Safe Serialization):** Closed unauthenticated Agent0Core/Builder/HCEP WS paths, fixed `LlamaCppSupervisor` GGUF path traversal + `--host 127.0.0.1`, switched face identity storage from `pickle` to `.json`, and enforced `torch.load(..., weights_only=True)` in `B3NativeInference`.
- **`SEC-05` & `SEC-06` (Audio Safety, Trust Boundary & Frontend Deps):** Fixed `int16` RMS overflow (`compute_pcm16_rms`), removed silent `recognize_google()` audio exfiltration, extracted `_resolve_trust_remote_code()` so local directories are never implicitly trusted, and updated [`src/interfaces/web_client/package.json`](../../src/interfaces/web_client/package.json) dependency floors (`"axios": "^1.13.2"`, `"vite": "^5.4.21"`).
- **`NOV-03` (10 Laws / Law 8 Neutrality):** Permanently removed `CognitiveState.DECEPTIVE` from [`src/vision/hcep.py`](../../src/vision/hcep.py), replacing it with neutral `CognitiveState.REFLECTIVE` / `EmotionalValence.NEUTRAL`.

### 8.2 Phase 1 Full-Duplex Voice & Async MCP Architecture Implemented
1. **Real Async JSON-RPC 2.0 MCP Client ([`agent0core/core/tools/mcp_bridge.py`](../../agent0core/core/tools/mcp_bridge.py)):**
   - Added `MCPStdioSession` managing persistent subprocesses (`initialize`, `notifications/initialized`, serialized `tools/list`, `tools/call`, bounded stderr ring buffer, script-root containment inside `.mcp/` by default, and graceful `close()`).
   - Fixed `.mcp/mcp-settings.json` canonical keys (`goliath`, `ids`, `eds`, `ipa`, `vrgc`, `dpa`, `web-search`, `loc`) + legacy `SERVER_ALIASES`. Verified live `tools/list` handshake against `.mcp/goliath/server.py`.
2. **Neural CPU VAD + STT + Viseme TTS ([`src/intelligence/vad_engine.py`](../../src/intelligence/vad_engine.py), [`stt_service.py`](../../src/intelligence/stt_service.py), [`tts_service.py`](../../src/intelligence/tts_service.py)):**
   - `SileroVADBackend` runs stateful causal LSTM inference (`_h`, `_c`, `_context`) directly on `faster_whisper`'s bundled `silero_vad_v6.onnx` (`CPUExecutionProvider`, **0 MiB VRAM**) with `webrtcvad`/`rms_energy` fallback; `StreamingVADDetector` emits rapid 64 ms `speech_onset` barge-in triggers with `pre_roll_frames + min_speech_frames` preservation.
   - Added `STTService.transcribe_pcm16()` and pluggable `TTSService.synthesize_chunk()` (Piper ONNX → Kokoro ONNX → `pyttsx3` → PCM WAV fallback) paired with `estimate_viseme_timeline()` for monotonic ARKit/Oculus visemes.
3. **Streaming LLM Backends & `/v1/audio/duplex` Wire Protocol ([`streaming_text.py`](../../src/intelligence/streaming_text.py), [`llm_backend.py`](../../agent0core/core/llm_backend.py), [`full_duplex_pipeline.py`](../../src/orchestrator/full_duplex_pipeline.py), [`routes/audio.py`](../../src/interfaces/routes/audio.py)):**
   - Added split-chunk `ThinkingTagFilter` and early-clause `SentenceChunker`, real SSE (`cache_prompt: True`) + NDJSON (`think: False`, `keep_alive: 15m`) streaming on `LlamaCppBackend`/`OllamaBackend` with cooperative `cancel_event` abortion, and Pascal `sm_61` `--cache-type-k q8_0 --cache-type-v q8_0 --jinja` defaults in `LlamaCppSupervisor`.
   - Exposed `GET /v1/audio/duplex/status` and `WebSocket /v1/audio/duplex` (protected by `RuntimeAccessMiddleware` and paired with browser [`fullDuplexAudioClient.js`](../../src/interfaces/web_client/src/services/fullDuplexAudioClient.js) using WebRTC AEC/NS/AGC + instant `barge_in` playback flush):
     - **Client → Server:** Binary `PCM16 LE` (16 kHz mono, 512 samples / frame) OR JSON `{ "type": "text_turn" | "interrupt" | "config" | "webrtc_offer" | "ping" }`.
     - **Server → Client:** JSON `{ "type": "session_ready" | "vad_state" | "transcript" | "token" | "audio_chunk" (with base64 WAV + monotonic `visemes`) | "barge_in" | "turn_complete" (with `stt_ms`, `llm_ttft_ms`, `tts_first_chunk_ms`, `total_first_audio_ms`) | "error" }`.

### 8.3 Phase 1 Verification Snapshot (2026-12-09)
- `src/tests/core/test_phase0_avatar_security.py` + `src/tests/core/test_phase1_full_duplex_and_mcp.py`: **15 passed** (0 failed).
- `src/tests/core/` (`-m "not slow and not integration"`): **612 passed** (0 failed).
- `src/tests/test_b3_native_inference.py`: **5 passed** (`weights_only=True` verified against `F:\models\production\b3_hope_v1\impressioncore_b3_hope.pt`).
- `ruff check` on Phase 0/1 additions: **All checks passed!**
- `node --test src/interfaces/web_client/runtime-proxy.test.mjs`: **1 pass, 0 fail**; `npm run build`: **1412 modules built (`vite v5.4.21`, 3.61s)**.
- **Next Gate (Phase 2):** Repair `src/dev_tools/tools/kinect_bridge_enhanced.cpp` (`GetShapeUnits` + `GetAUCoefficients`, 121 vertices, mutex, 4-mic DMO AEC/DOA) and build the dual-mode Three.js 52-blendshape + `TrueGaze` renderer toggled cleanly against Kinect Fusion / VRAM-gated MuseTalk likeness.

---

## 9. Phase 2 Native Kinect Bridge v2.0, Spatial Audio DOA, `TrueGaze`, and Dual-Mode Living Avatar Record

### 9.1 Native C++ Kinect Bridge v2.0 ([`kinect_bridge_enhanced.cpp`](../../src/dev_tools/tools/kinect_bridge_enhanced.cpp) → `bin/kinect_bridge_enhanced.dll`)
Compiled live via VS2022 `cl.exe` x64 (`build_kinect_bridge.bat --no-pause`) linking `Kinect10.lib`, `FaceTrackLib.lib`, `ole32.lib`, and `oleaut32.lib`:
- **Thread-Safe COM Locking:** Guarded all FaceTracker and Audio COM state transitions with `std::mutex` (`g_FaceMutex`, `g_AudioMutex`).
- **Full Candide-3 121-Vertex + Shape/Animation Units:** `GetFaceMesh()` now queries both `IFTModel`/tracker 11 Shape Units (`GetShapeUnits`) AND 6 Animation Units (`GetAUCoefficients`) + 3D Pose (`Get3DPose`), computing `Get3DShape` across all 121 vertices while preserving 87-point backward compatibility. Added `GetFaceAnimationUnits()`, `GetFaceShapeUnits()`, and 20-joint `GetFullSkeleton()`.
- **Live 4-Mic `INuiAudioBeam` + DMO AEC:** Retained global `INuiAudioBeam*`, configured DMO `OPTIBEAM_ARRAY_AND_AEC` / mic-array property keys (`IPropertyStore`) when supported, and wired live `GetBeamAngle()`, `SetBeamAngle()`, and `GetSoundSourceAngle()` (radians → degrees).
- **Version & Python Bindings:** `GetBridgeVersion()` reports `"KinectBridgeEnhanced v2.0 - ImpressionCore 2026"` with `GetFeatureFlags() & 0x08` bit set; [`kinect_connector.py`](../../src/orchestrator/kinect_connector.py) defaults `get_face_mesh(max_points=121)` and binds `get_face_animation_units()`, `get_face_shape_units()`, and `set_beam_angle()`.

### 9.2 Unified `ISensorProvider`, Spatial Audio DOA, `TrueGaze`, & Dual-Mode Avatar
1. **Hardware-Agnostic Sensing ([`src/vision/sensor_provider.py`](../../src/vision/sensor_provider.py)):** Canonical `ARKIT_52_BLENDSHAPES` + `SensorFrame` contract implemented across `KinectV1SensorProvider` (121-pt Candide-3, `kinect_au_to_arkit_52()`, 20-joint skeleton, depth plane variance liveness in mm), `GenericCameraSensorProvider` (any OpenCV UVC webcam), and `SimulatedSensorProvider`.
2. **Multi-Mic GCC-PHAT DOA ([`src/intelligence/spatial_audio.py`](../../src/intelligence/spatial_audio.py)):** Physical Kinect v1 non-uniform 4-mic geometry `KINECT_V1_MIC_POSITIONS_M = (-0.113, 0.036, 0.073, 0.113)` with FFT GCC-PHAT SRP azimuth steering (`±6°` verified across `-30°`, `0°`, `+35°`) and `fuse_audio_visual_target()` computing clamped beam angles in `[-50°, +50°]`.
3. **`TrueGazeSolver` ([`src/vision/true_gaze.py`](../../src/vision/true_gaze.py)):** Implements `HCEP`/`SkyrimTrueGaze` biological eye kinematics — VOR head-velocity counter-rotation (`0.85` gain), main-sequence ballistic saccades (`>3.0°` threshold, `380°/s` peak), micro-saccadic drift, saccade-suppressed blinks, and Law 8 neutral cognitive modulation.
4. **Dual-Mode Controller & Routes ([`living_avatar_controller.py`](../../src/orchestrator/living_avatar_controller.py), [`kinect_fusion_adapter.py`](../../src/orchestrator/kinect_fusion_adapter.py), [`routes/avatar.py`](../../src/interfaces/routes/avatar.py), [`triad_api.py`](../../src/interfaces/triad_api.py)):**
   - Seamless toggling across `3d_twin` (`webgl_3d_twin`), `photoreal` (`kinect_fusion_mesh` or VRAM-guarded `musetalk_video` strictly `<3.0 GiB` GTX 1050 Ti ceiling), and `auto`, plus Kinect Fusion `.json` + `.obj` capture with SHA-256 hash into `/avatar_meshes/` and versioned ROS2 telemetry `impressioncore.robotics.hcep.v1`.
   - Exposed `GET /v1/avatar/state`, `POST /v1/avatar/mode`, `POST /v1/avatar/fusion/capture`, `GET /v1/avatar/robotics/telemetry`, and auth-gated `WS /v1/avatar/stream`, paired with browser [`LivingAvatarCanvas.jsx`](../../src/interfaces/web_client/src/components/LivingAvatarCanvas.jsx), [`livingAvatarClient.js`](../../src/interfaces/web_client/src/services/livingAvatarClient.js), and 121-vertex-capable [`NeuralFaceMesh.jsx`](../../src/interfaces/web_client/src/components/NeuralFaceMesh.jsx).

### 9.3 Phase 2 Verification Snapshot (2026-12-09)
- `pytest -v src/tests/core/test_phase0_avatar_security.py src/tests/core/test_phase1_full_duplex_and_mcp.py src/tests/core/test_phase2_kinect_and_living_avatar.py`: **21 passed** (0 failed, including live compiled x64 `bin/kinect_bridge_enhanced.dll` ABI test).
- `pytest -q --no-header -m "not slow and not integration" src/tests/core/`: **618 passed** (0 failed).
- `pytest -q src/tests/test_b3_native_inference.py`: **5 passed**.
- `ruff check` on Phase 2 Python modules/tests & `eslint` on modified/new JSX/JS modules: **0 errors**.
- `node --test runtime-proxy.test.mjs`: **1 pass**; `vite v5.4.21` build: **1412 modules built (3.59s)**.
- **Next Gate (Phase 3 — Sovereign Official Virtual ID & Voice Cloning):** Deploy InsightFace `buffalo_s` ONNX (512-D face) + WeSpeaker/ECAPA-TDNN voiceprint + Kinect 3D depth anti-spoofing veto + AES-256-GCM / Windows DPAPI/TPM 2.0 Ed25519 Virtual ID Vault + GCP-trained custom Piper VITS user voice deployment.

---

## 10. Phase 3 Sovereign Official Virtual ID Vault & GCP → Local Piper VITS Voice Cloning Record

### 10.1 Hard 3D Depth Anti-Spoofing Veto & Multimodal Encoders
1. **Plane-Residual Depth Veto ([`src/orchestrator/liveness_detector.py`](../../src/orchestrator/liveness_detector.py)):**
   - `LivenessDetector.analyze_depth_surface()` rescales RGB bounding boxes to Kinect depth coordinates (`320×240`), decodes packed `D13P3` uint16 (`>> 3`), fits a 2D least-squares plane $z(u, v) = a u + b v + c$, and enforces a **hard anti-spoofing veto** (`depth_veto = True`, `is_live = False`, `confidence <= 0.15`) whenever `residual_rms_mm < 5.0` or `> 180.0`—blocking both flat photos and tilted LCD screens regardless of RGB texture/color scores.
   - `ActiveChallengeManager` issues time-bounded (`30s`), single-use cryptographic-nonce pose + spoken phrase challenges for non-Kinect webcams.
2. **CPU Biometric Encoders ([`src/vision/biometric_encoders.py`](../../src/vision/biometric_encoders.py)):**
   - `FaceBiometricEncoder`: **512-D** L2-normalized embeddings via InsightFace `buffalo_s` ONNX (`CPUExecutionProvider`, 0 MiB VRAM) or deterministic multi-scale intensity+Sobel fallback (`local_descriptor_512d`).
   - `VoiceprintEncoder`: **192-D** L2-normalized speaker embeddings via WeSpeaker/ECAPA-TDNN ONNX or `C1..C32` MFCC + $\Delta + \Delta^2$ statistics (`acoustic_mfcc_192d`, omitting `C0` log energy for pitch/formant invariance).

### 10.2 Sovereign Official Virtual ID Vault ([`virtual_id_vault.py`](../../src/core/security/identity/virtual_id_vault.py))
- **`WindowsDPAPISealer`:** Seals the 256-bit SQLite vault master key using Win32 `CryptProtectData` / `CryptUnprotectData` (`CRYPTPROTECT_UI_FORBIDDEN`, `LocalFree` cleanup, application entropy) with PBKDF2-HMAC-SHA256 + `AESGCM` fallback on non-Windows hosts (failing closed if neither is available).
- **W3C `did:key` & AES-256-GCM Encrypted Templates:** Generates per-identity **Ed25519** keypairs (`did:key:z...`), encrypts private seeds and `{face_embedding, voiceprint, uks_namespace}` JSON with per-record 96-bit nonces and DID-bound AAD inside `static/virtual_id_vault/virtual_id_vault.db`, issues signed `impressioncore.virtual_id.v1` manifests (`verify_provenance_manifest()`), supports `update_provenance_hashes()` for Kinect Fusion / Piper voice binding, and enforces **Law 6 right-to-erasure** (`revoke_identity()`).

### 10.3 GCP → Local Zero-VRAM Piper VITS Voice Cloning & Routes
- **Pipeline ([`voice_cloning_pipeline.py`](../../src/intelligence/voice_cloning_pipeline.py), [`scripts/gcp_train_piper_voice.py`](../../scripts/gcp_train_piper_voice.py)):** `VoiceDatasetCurator` filters short/quiet/clipped/off-axis DOA speech into peak-normalized 22.05 kHz LJSpeech WAVs + `metadata.csv`; `build_gcp_piper_training_plan()` produces cost-capped Spot GPU (`nvidia-l4` / `nvidia-t4`, `--max-run-duration`) workflow specs; `SovereignVoiceRegistry` validates `.onnx` + `.onnx.json` and activates Tier A CPU **Piper VITS** (**0 MiB VRAM**) on `TTSService`.
- **REST Endpoints ([`routes/identity.py`](../../src/interfaces/routes/identity.py), [`triad_api.py`](../../src/interfaces/triad_api.py)):** Exposed auth-gated `/v1/identity/status`, `/v1/identity/challenge`, `/v1/identity/enroll`, `/v1/identity/verify`, `/v1/identity/manifest/verify`, `DELETE /v1/identity/{did}`, `/v1/voice/dataset/clip`, `/v1/voice/gcp/plan`, and `/v1/voice/activate`.

### 10.4 Phase 3 Verification Snapshot (2026-12-09)
- `pytest -v src/tests/core/test_phase0_avatar_security.py ... test_phase3_virtual_id_and_voice_cloning.py`: **26 passed** (0 failed, verifying Windows DPAPI round-trip, raw SQLite ciphertext zero-leakage, `did:key` signature tamper detection, flat + tilted plane depth veto, `C1..C32` voice discrimination, Piper dataset curator, and `--dry-run` GCP CLI).
- `pytest -q --no-header -m "not slow and not integration" src/tests/core/`: **623 passed** (0 failed).
- `pytest -q src/tests/test_b3_native_inference.py`: **5 passed**.
- `ruff check` on Phase 3 files: **All checks passed!**; `node --test runtime-proxy.test.mjs`: **1 pass**; `vite v5.4.21` build: **1412 modules built (3.58s)**.
- **Next Gate (Phase 4 — Continued Neural R&D & GCP Adapter Training):** Repair native B3 (`CRIT-02`–`CRIT-04`), bit-packed TurboQuant (`NOV-02`), true $4\times 4$ residual mHC (`NOV-01`), and train GCP Spot LoRA adapters for `Qwen3-1.7B`/`Qwen2.5-3B` persona + `Nexus-L`/MCP tool dispatch.

---

## 11. Phase 4 Neural R&D: B3 Repairs (`CRIT-02`–`CRIT-04`), Bit-Packed TurboQuant (`NOV-02`), $4\times 4$ Residual mHC (`NOV-01`), & GCP Spot LoRA Record

### 11.1 Architectural Upgrades Implemented
1. **True $4\times 4$ Residual `ManifoldHyperConnection` (`NOV-01`, [`src/models/layers/mhc.py`](../../src/models/layers/mhc.py)):**
   - Extended `SinkhornKnopp` with exponential barrier stabilization (`use_exp=True`, float32 intermediate math) guaranteeing Birkhoff-polytope doubly-stochastic matrices ($\sum_j H_{\text{res},ij} = \sum_i H_{\text{res},ij} = 1$, spectral norm $\le 1$).
   - Implemented `ManifoldHyperConnection(embed_dim, num_streams=4)` with RMS-normalized dynamic mixing gates (`H_pre`, `H_post`, `H_res`), stream expand/collapse, and opt-in wiring inside [`ImpressionCoreB3Model`](../../src/core/models/impressioncore_b3_architecture.py) via `B3Config.mhc_num_streams` (`1` preserves legacy `b3_hope_v1` checkpoints; `4` enables full $4\times 4$ residual manifold routing).
2. **Physical Sub-Byte TurboQuant Bit-Packing (`NOV-02`, [`src/core/quantization/turboquant.py`](../../src/core/quantization/turboquant.py)):**
   - Added vectorized `pack_bits()` / `unpack_bits()` for all `bits in 1..8` (`8:1` QJL bit packing, `8:3` 3-bit code packing, `2:1` 4-bit packing), float16 block scales/offsets, `CompressedTensor.bit_packed`, and `CompressedTensor.actual_bytes()` measuring real allocated storage (`>3.0x` actual memory reduction vs FP16 verified while maintaining `>0.85` cosine fidelity).
3. **Native B3 Critical Repairs (`CRIT-02`–`CRIT-04`, [`src/core/models/impressioncore_b3_architecture.py`](../../src/core/models/impressioncore_b3_architecture.py)):**
   - **`CRIT-02` (`DynamicPositionEmbedding`):** Rebuilds RoPE sin/cos cache on device/dtype changes and supports exact incremental `position_offset` slicing.
   - **`CRIT-03` (`AssemblyOfExperts`):** Replaced zero-gradient `expert_usage` variance loss with differentiable Switch-Transformer load-balancing loss flowing non-zero gradients into `self.router`.
   - **`CRIT-04` (`ImpressionCoreB3Model.generate()`):** Fixed multi-batch EOS handling (eliminated `.item()` batch>1 crash), added clean greedy decoding at `temperature <= 0.0`, added optional deterministic `seed`, and clears stale layer KV caches on generation start.
4. **GCP Spot LoRA Adapter Pipeline ([`src/intelligence/lora_adapter_pipeline.py`](../../src/intelligence/lora_adapter_pipeline.py), [`scripts/gcp_train_avatar_lora.py`](../../scripts/gcp_train_avatar_lora.py)):**
   - `AvatarLoRADatasetBuilder` curates ChatML JSONL pairs across Avatar Persona, sandboxed `Nexus-L` (`SAFE_LLM_NEXUS_COMMANDS` verified), and canonical 8-server MCP tool dispatch while rejecting unsafe file ops and Law-8 violations; `build_gcp_lora_training_plan()` generates cost-capped Spot GPU (`nvidia-l4`/`t4`) QLoRA → GGUF `Q4_K_M` plans; `LocalGGUFAdapterRegistry` validates `GGUF` magic headers, `.models` containment, and GTX 1050 Ti VRAM ceilings.

### 11.2 Complete 5-Phase Verification Record (Phases 0–4, 2026-12-09)
- `ruff check` (Phase 0–4 new modules & tests): **All checks passed!**
- `pytest -v` (`test_phase0`..`test_phase4`, 5 suites): **30 passed** (0 failed).
- `pytest -q --no-header -m "not slow and not integration" src/tests/core/`: **627 passed** (0 failed).
- `pytest -q src/tests/test_b3_native_inference.py src/tests/inference/test_turboquant_kv_cache.py`: **20 passed** (0 failed; real `F:\models\production\b3_hope_v1\impressioncore_b3_hope.pt` checkpoint verified intact under `weights_only=True`).
- `node --test src/interfaces/web_client/runtime-proxy.test.mjs`: **1 pass, 0 fail**; `npm run build`: **1412 modules transformed (`vite v5.4.21`, 3.56s)**.

---

## 12. Phase 5 End-to-End Frontend, Live Sensor/Viseme Bridge & Sovereign Virtual ID Studio

### 12.1 Non-Contending Live Vision & Server-Side Viseme Bridges
1. **Non-Contending Sensor Bridge ([`src/orchestrator/orbcloud_vision.py`](../../src/orchestrator/orbcloud_vision.py), [`src/vision/sensor_provider.py`](../../src/vision/sensor_provider.py), [`src/interfaces/triad_api.py`](../../src/interfaces/triad_api.py), [`src/interfaces/routes/avatar.py`](../../src/interfaces/routes/avatar.py)):**
   - `OrbCloudVision` caches the latest Kinect frame snapshot (`latest_kinect_snapshot` containing Candide-3 121-vertex 3D face mesh, 6 Animation Units, 20-joint normalized skeleton, `raw_depth`, head pose, and `audio_doa_deg`) plus `latest_raw_depth` under `self._lock`, and clears both on `refresh_hardware()` / `close()`.
   - `VisionLayerSensorProvider` reads **only** buffered Kinect or webcam frames when operator capture is explicitly active (`vision._is_running == True` and `vision.caps` populated), never invoking `open()` or hardware probes at startup.
   - `SensorProviderManager` prioritizes `KinectV1SensorProvider` → `VisionLayerSensorProvider` → `GenericCameraSensorProvider` → `SimulatedSensorProvider`, attached on boot in `triad_api.initialize_runtime()` and lazily in `get_living_avatar_controller()`.
   - `/v1/identity/enroll` and `/v1/identity/verify` ([`src/interfaces/routes/identity.py`](../../src/interfaces/routes/identity.py)) accept `use_live_sensor=True` to pull buffered RGB + `raw_depth` straight from active `triad_instance.vision` into `_evaluate_liveness` (preserving the hard Kinect depth veto).
2. **Server-Side Viseme & Barge-In Mirror ([`src/orchestrator/full_duplex_pipeline.py`](../../src/orchestrator/full_duplex_pipeline.py), [`src/interfaces/routes/audio.py`](../../src/interfaces/routes/audio.py)):**
   - `FullDuplexSession` accepts `avatar_controller` (wired automatically by `duplex_audio_websocket` via `get_living_avatar_controller()`), driving `ingest_viseme()` frame-by-frame across TTS chunks and calling `set_speaking(False)` instantaneously on `interrupt()` / `close()`.

### 12.2 Full-Stack UI Integration ([`App.jsx`](../../src/interfaces/web_client/src/App.jsx))
1. **Browser Client Polish ([`fullDuplexAudioClient.js`](../../src/interfaces/web_client/src/services/fullDuplexAudioClient.js), [`livingAvatarClient.js`](../../src/interfaces/web_client/src/services/livingAvatarClient.js)):**
   - Routed Web Audio capture `ScriptProcessorNode` through a zero-gain `GainNode` to prevent microphone speaker loopback; added `isConnected()`, bounded WebSocket auto-reconnect, and connection status callbacks.
2. **Modular Phase 5 Components:**
   - [`LivingAvatarCanvas.jsx`](../../src/interfaces/web_client/src/components/LivingAvatarCanvas.jsx): Added live `visemeSignal` forwarding, speaking/DOA/VRAM status telemetry pills, and `compact` mode layout inside `AvatarPanel` (now defaulting to `'living'`).
   - [`DuplexVoiceBar.jsx`](../../src/interfaces/web_client/src/components/DuplexVoiceBar.jsx): Added `Start Full-Duplex` / `Full-Duplex Live` mic toggle (`WEBRTC AEC/NS/AGC` → `16 kHz` PCM16 `/v1/audio/duplex`), **Barge-In** stop control, live state pill (`IDLE | LISTENING | THINKING | SPEAKING`), VAD/TTS telemetry, and `TTFT` / `1st Audio` timing display mounted in the chat input bar and streaming tokens/transcripts directly into `messages`.
   - [`VirtualIdVoiceModal.jsx`](../../src/interfaces/web_client/src/components/VirtualIdVoiceModal.jsx): Mounted via **Virtual ID & Voice** header action button, exposing two tabs: **Official Virtual ID** (active challenge issuance, live sensor vs browser webcam fallback, Ed25519 `did:key` enrollment/verification, provenance manifest signature check, Law 6 revocation) and **Sovereign Voice Studio** (`16 kHz` PCM16 clip recorder, GCP Spot Piper plan generator, local zero-VRAM `.onnx` activation).

### 12.3 Complete Phase 0–5 Verification Record (2026-12-09)
- `ruff check` (Phase 5 Python modules & test suite): **All checks passed!**
- `npm --prefix src/interfaces/web_client run lint`: **0 errors / 0 warnings**.
- `npm --prefix src/interfaces/web_client run build`: **1417 modules transformed (`vite v5.4.21`, 3.51s)**.
- `node --test src/interfaces/web_client/runtime-proxy.test.mjs`: **1 pass, 0 fail**.
- `pytest -v` (`test_phase0`..`test_phase5`, 6 suites): **33 passed** (0 failed, 27.65s).
- `pytest -q src/tests/test_b3_native_inference.py src/tests/inference/test_turboquant_kv_cache.py`: **20 passed** (0 failed, 10.83s).
- `pytest -q -m "not slow and not integration" src/tests/core/`: **630 passed** (0 failed, 66.06s).

### 12.4 Live Workstation Provisioning & Hardware Benchmark Record (2026-12-10)
Provisioned gitignored local runtime binaries & weights on Kirk's workstation (`Windows 10 Pro` · `i5-4460` · `32 GB DDR3-1560` · `GTX 1050 Ti 4096 MiB` driver `582.78`), added zero-config auto-discovery across [`tts_service.py`](../../src/intelligence/tts_service.py), [`llama_cpp_supervisor.py`](../../agent0core/core/llama_cpp_supervisor.py), [`llm_backend.py`](../../agent0core/core/llm_backend.py), and [`full_duplex_pipeline.py`](../../src/orchestrator/full_duplex_pipeline.py), and measured end-to-end live hardware execution via [`scripts/verify_workstation_live.py`](../../scripts/verify_workstation_live.py):

1. **GPU & Display Profile:**
   - `NVIDIA GeForce GTX 1050 Ti` (`4,096 MiB` total, `3,594–3,616 MiB` free idle, `igpu_active: false` — primary `1920x1200` display still driven by dGPU until optional Lenovo BIOS *IGPU Multi-Monitor* switch frees another `+450–650 MiB` VRAM).
2. **CUDA `llama-server b13146` + `Qwen3-1.7B-Q4_K_M.gguf` (1.11 GB):**
   - `llama-server.exe --list-devices`: `CUDA0: NVIDIA GeForce GTX 1050 Ti (4095 MiB, 3357 MiB free)` (Pascal `sm_61` supported natively in `llama-b13146-bin-win-cuda-12.4-x64`).
   - Fixed `LlamaCppSupervisor` ready-line matching (`listening on http://`) and `LlamaCppBackend.generate_stream()` `chat_template_kwargs: {"enable_thinking": false}` so Qwen3 never burns tokens inside `<think>...</think>` when `no_think=True`.
   - Loaded with `-ngl 99 --ctx-size 2048 --cache-type-k q8_0 --cache-type-v q8_0 --jinja` in **1.86s**: **`1,659–1,682 MiB` VRAM used** (`>2.3 GiB` free headroom), **`178.6 tok/s`** prompt eval, **`41.29 tok/s`** generation decode, **`552.53 ms`** cold SSE TTFT (`648.58 ms` total response).
   - *(Note: `ollama serve` was offline during probe; `ollama list` verified 18 local models cached including `llama3.2:3b`, `qwen3-vl:2b`, `gemma3:1b`, `driaforall/tiny-agent-a:1.5b`.)*
3. **Zero-VRAM Piper Neural TTS (`piper_onnx`):**
   - Installed `bin/piper/piper/piper.exe` (`2023.11.14-2`) + `static/voices/en_US-lessac-medium.onnx` (`63.2 MB`) + `.onnx.json`.
   - Direct CLI benchmark: `Real-time factor: 0.0939` (~**10.6x real-time** on i5-4460 CPU, **0 MiB GPU VRAM**).
   - `TTSService()` auto-discovered `piper_onnx` cleanly: **`2.97s`** WAV + **`46` visemes** in **`744.66 ms`** cold subprocess wall time (`0 MiB` VRAM growth; ~435 ms per-call `.onnx` load overhead noted as future target for a persistent Piper worker daemon).
4. **Physical Xbox 360 Kinect v1 Live Capture (`bin/kinect_bridge_enhanced.dll` v2.0):**
   - `KinectConnector.open()`: `opened=True`, `last_hr=0x0`, Full `(C+D+S)` (`640x480` color + `320x240` depth), live room depth **`1,556–3,975 mm`**, native `Face Tracking v2.0` initialized, and `impressioncore.robotics.hcep.v1` emitted before clean `close()`.
   - *(Room-empty headless capture recorded `scale=0.0` / `0` tracked skeletons because no seated operator stood in FOV during automated verification; wiring `InitAudioCapture(pSensorPtr)` inside `KinectConnector.open()` remains a straightforward follow-up to populate live `INuiAudioBeam` DOA angles automatically on boot.)*

---

## 13. Phase 6 Production Polish (Kinect 4-Mic Auto-Init, Persistent Piper, SOTA Biometric ONNX, Mode B Photoreal Video & LoRA Studio)

### 13.1 Upgrades Implemented Across All 5 Pillars
1. **Kinect v1 4-Mic Auto-Init ([`kinect_connector.py`](../../src/orchestrator/kinect_connector.py)):** Added `NUI_INITIALIZE_FLAG_USES_AUDIO = 0x10000000` (`Full (C+D+S+A)` primary config with automatic fallbacks), bound `InitAudioCapture(c_void_p)` and `ShutdownAudioCapture()`, initialized `INuiAudioBeam + DMO AEC` automatically in `open()`, and ensured orderly audio teardown before `NuiShutdown()` in `release()`.
2. **Persistent Warm Piper TTS Worker ([`tts_service.py`](../../src/intelligence/tts_service.py)):** Added persistent stdio JSON worker (`piper.exe --json-input --quiet`) with thread-safe lock, bounded reader queue (`15s` timeout), automatic one-shot fallback, and `atexit` cleanup via `close()` — cutting multi-chunk warm synthesis from `846.9 ms` cold down to **`151–323 ms`** (**~13.6x real-time** on CPU, **`0 MiB` VRAM**).
3. **SOTA Biometric ONNX Encoders ([`biometric_encoders.py`](../../src/vision/biometric_encoders.py)):** Installed InsightFace **`w600k_mbf.onnx` (512-D)** and WeSpeaker **`voxceleb_resnet34_LM.onnx` (256-D, 80-mel)** inside gitignored `static/biometrics/`, auto-discovered with dynamic ONNX input mel-bin detection on `CPUExecutionProvider` (`243.8 ms` combined init+encode, **`0 MiB` VRAM**).
4. **Mode B Photoreal Video & Lip-Sync Worker ([`photoreal_video_worker.py`](../../src/vision/photoreal_video_worker.py), [`living_avatar_controller.py`](../../src/orchestrator/living_avatar_controller.py), [`routes/avatar.py`](../../src/interfaces/routes/avatar.py), [`LivingAvatarCanvas.jsx`](../../src/interfaces/web_client/src/components/LivingAvatarCanvas.jsx)):** Added `PhotorealVideoWorker` supporting both optional `MuseTalk` weights under the strict `<3.0 GiB` GTX 1050 Ti ceiling and real-time zero-VRAM CPU portrait articulation (`photoreal_portrait_cpu`, **`7.65 ms/frame`** JPEG render) driven by visemes, blinks, and head pose; exposed `POST /v1/avatar/photoreal/reference`, `GET /v1/avatar/video/frame`, and 20 FPS MJPEG `GET /v1/avatar/video/stream`.
5. **Turnkey GCP Spot Voice & LoRA Studio ([`routes/lora.py`](../../src/interfaces/routes/lora.py), [`triad_api.py`](../../src/interfaces/triad_api.py), [`VirtualIdVoiceModal.jsx`](../../src/interfaces/web_client/src/components/VirtualIdVoiceModal.jsx)):** Added `/v1/lora/status`, `/v1/lora/sample`, `/v1/lora/gcp/plan`, and `/v1/lora/register`; added a **20-prompt phonetically balanced calibration deck** to Sovereign Voice Studio and a full **Tab 3: Persona & LoRA Studio** inside `VirtualIdVoiceModal.jsx`.

### 13.2 Complete Verification Snapshot (2026-12-10)
- `ruff check` (Phase 6 modules, `scripts/verify_workstation_live.py`, & tests): **All checks passed!**
- `npm --prefix src/interfaces/web_client run lint`: **0 errors / 0 warnings**; `npm run build`: **1417 modules (`vite v5.4.21`, 3.71s)**.
- `node --test src/interfaces/web_client/runtime-proxy.test.mjs`: **1 pass, 0 fail**.
- `pytest -v` (`test_phase0`..`test_phase6`, 7 suites): **37 passed** (0 failed, `26.98s`).
- `pytest -q -m "not slow and not integration" src/tests/core/`: **634 passed** (0 failed, `71.50s`).
- Live Hardware Verifier (`scripts/verify_workstation_live.py`): Kinect `Full (C+D+S+A)` + `Live 4-mic INuiAudioBeam + DMO AEC initialized`, warm Piper `322.8 ms` (`0 MiB` VRAM), `insightface_onnx_512d` + `wespeaker_onnx` 256-D (`243.8 ms`), Mode B `photoreal_portrait_cpu` (`7.65 ms/frame`), and `Qwen3-1.7B-Q4_K_M` CUDA (`1,743 MiB` VRAM).

---

## 14. Standalone Native Rust + C++20 Living Avatar Engine (`v1.1.0`, Milestones 1–4)

- **Architecture:** Clean split between Python Model Builder/training tools and the standalone real-time native executable (`bin/impression-avatar.exe`, built from `native/impression-avatar/` with Cargo/temp pinned to `G:\ImpressionCore_Runtime`).
- **C++20 Hardware & Audio Muscle (`bin/kinect_bridge_enhanced.dll` v3 + `bin/ic_media_ort_bridge.dll` v2):**
  - Balanced `STA` `ScopedComApartment` (`COINIT_APARTMENTTHREADED`) on caller threads so Win32 `winit` `OleInitialize` drag-and-drop/clipboard succeeds cleanly, while Win32 WASAPI shared-mode speaker playback (`AudioOut*` with `< 2 ms` `AudioOutFlushBargeIn`) and 16 kHz WASAPI microphone capture (`WasapiMic*`) run inside dedicated `MTA` worker threads.
  - Supports both Xbox 360 Kinect v1 (`KinectNativeFrameV3` 1936-byte zero-copy ABI + 16 kHz 4-mic hardware-AEC `ReadAudioSamplesPCM16`) and any universal MediaFoundation UVC RGB camera (`Uvc*` + `AnalyzeRgbFaceBlendshapes52`), plus dynamic CPU `onnxruntime.dll` v14 (`w600k_mbf.onnx` 512-D ArcFace + `voxceleb_resnet34_LM.onnx` 256-D WeSpeaker).
- **Rust `wgpu` + `egui` + `duplex-engine` Spine:**
  - Locked 60 FPS Vulkan FP32 Dual-Avatar renderer (`2.28 ms` for 4 offscreen passes on GTX 1050 Ti) driving **Mode A** (`.glb`/`.vrm` + procedural 52-blendshape + `TrueGaze` 3D Digital Twin) and **Mode B** (32x32 3D UV Official Virtual ID Likeness Mesh), with one-key **`F11`** toggle between **Desktop Studio** and **Borderless DWM Transparent Companion Overlay**.
  - Zero-disk persistent `piper.exe --output_raw` (`22,050 Hz` PCM16 -> WASAPI speaker queue + RMS viseme clock), streaming VAD + warm CPU `faster_whisper` int8 worker, `llama-server.exe` (`Qwen3-1.7B-Q4_K_M`) HTTP/1.1 SSE token streaming with `<think>` stripping, `SAFE_LLM_NEXUS_COMMANDS` allowlist, Win32 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` process containment, and `.mcp`-confined JSON-RPC 2.0 stdio dispatch.
