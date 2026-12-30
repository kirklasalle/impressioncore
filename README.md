# ImpressionCore: Sovereign AI Democratization Platform

> **"Democratizing AI, One GPU at a Time™"**  
> **Official Public Portal:** [https://kirklasalle.github.io/impressioncore/](https://kirklasalle.github.io/impressioncore/)  
> **Grand Market Intelligence & Global Analysis:** [`docs/strategic/GRAND_MARKET_AND_COMPETITIVE_LANDSCAPE_2026.md`](docs/strategic/GRAND_MARKET_AND_COMPETITIVE_LANDSCAPE_2026.md)  
> **Commercial & Dual-Tier Licensing:** [`docs/COMMERCIAL_LICENSING.md`](docs/COMMERCIAL_LICENSING.md)

[![Live Website](https://img.shields.io/badge/Live%20Portal-GitHub%20Pages-00f0ff.svg)](https://kirklasalle.github.io/impressioncore/)
[![License: MIT](https://img.shields.io/badge/License-MIT%20(B--Series)-yellow.svg)](LICENSE)
[![Commercial Tier](https://img.shields.io/badge/Commercial%20Tier-C1%20Colossus%20%26%20Forward-ffd700.svg)](docs/COMMERCIAL_LICENSING.md)
[![10 Laws Governance](https://img.shields.io/badge/Governance-10%20Laws%20Enforced-10b981.svg)](docs/public_html/governance.html)
[![Sponsor Kirk LaSalle](https://img.shields.io/badge/Sponsor-%241%20Sovereign%20Pledge-ea4aaa.svg)](https://github.com/sponsors/kirklasalle)
[![Python 3.10+](https://img.shields.io/badge/python-3.10+-blue.svg)](https://www.python.org/downloads/)
[![B-Series Models](https://img.shields.io/badge/Model%20Family-B1%20|%20B2%20|%20B3%20|%20B3%20Ultra-blueviolet.svg)](#-canonical-model-lineup--builder-workflow)
[![MCP Servers](https://img.shields.io/badge/MCP%20Servers-8%20Active-brightgreen.svg)](#-8-server-mcp-ecosystem)
[![GTX 1050 Ti Optimized](https://img.shields.io/badge/GTX%201050%20Ti-Optimized%20(<4GB)-orange.svg)](https://www.nvidia.com/en-us/geforce/graphics-cards/geforce-gtx-1050-ti/)

![ImpressionCore Architecture and Verified Engineering Overview](docs/assets/impressioncore_github_heroshot.png)

---

## Current verified status — November 2, 2026

This notice qualifies earlier achievement, screenshot, hardware, quality, and market claims below. They are not current production certifications. See the [comprehensive audit](docs/analysis_reports/BUILDER_PLATFORM_AUDIT_20261102.md) and [operator guidance](docs/user/user_guide.md).

- **Separate applications:** Builder uses port 5000; the Triad runtime uses 8000 and the React sensory interface uses 5173. At the audit snapshot, 8000/5173 were live and 5000 was not listening; that alone is not a Builder failure.
- **React integration repaired:** the supervised loopback gateway authenticates HTTP, media and WebSockets with a server-only credential; protected direct API requests still require authentication. CORS applies to errors. The actual browser completed a real chat turn with the existing InternVL2-1B, without replacing its weights or the Kinect driver.
- **Kinect and speech:** explicit Start/Stop camera capture, measured fresh color/depth/skeleton streams, and a rendered 480x360 browser preview were verified. A frame-release defect that exhausted SDK buffers after six frames was fixed. RGB/IR exclusion is reported, not presented as two independent cameras. Optional CPU Whisper `tiny.en` is installed/cached and ready but not listening; real speech accuracy and visual-language understanding are not certified.
- **Builder is a research path:** B1/B2/B3 offerings are reference presets, not certified executable native mappings. A live B1-named project constructed a **4,567,641-parameter native B3** model on tiny synthetic 24/8 train/validation records and generated incoherent text; this does not demonstrate B1 identity or quality improvement. Triad InternVL2-1B is separate from native Builder execution.
- **Validation:** focused Python regressions, gateway tests, frontend lint/build, native Builder JavaScript validation, and an isolated browser train/evaluate/generate/export/reopen workflow pass. Missing/mock real-model readiness now fails closed. Native runs include measured identity, objective and hashed checkpoint/export provenance; unsupported offering executions are explicitly uncertified.

Launch the sensory application from the repository root with `.\.venv310\Scripts\python.exe src\dev_tools\scripts\run_local_runtime.py`, then open `http://127.0.0.1:5173`. Camera capture starts off. Existing cached LLM weights are used; downloads require explicit opt-in. See the [repair results and remaining gates](docs/analysis_reports/BUILDER_PLATFORM_AUDIT_20261102.md#repair-addendum--november-2-2026).

Next gates: certified native B1/B2 execution and B3 reference dimensions, real held-out quality/provenance, visual/speech accuracy, measured peak-4GB mixed workloads, legacy CLI/archive deserialization cleanup, full CI `ruff`/`mypy` enforcement, and accessibility hardening. World-first, 10/10 quality, and market forecasts below remain unverified assertions or historical projections.

> **Security & Correctness Update (November 16, 2026 — `v1.0.1`):** Completed Phase 1–3 engineering hardening: Flask Builder (`src/interfaces/web/server.py`) binds `127.0.0.1` with `debug=False` by default, uses `get_allowed_origins()` CORS, enforces `IMPRESSIONCORE_API_KEY` (`X-API-Key`) or session auth on `/api/*`, confines Workbench file reads (`bounded_file`), uses `weights_only=True` for active checkpoint loads, fixes B3 causal attention/FAISS retrieval and TurboQuant non-pow2/passthrough behavior, replaces XOR fallbacks with `AESGCM`/`ChaCha20Poly1305` AEAD, fixes `AESEncryption.decrypt_file` EOF loop, replaces `eval()`/`os.system()`, adds live `GuardianAgent` checks, and updates `Dockerfile.python`/dependencies. See [CHANGELOG.md](CHANGELOG.md) and [BUILDER_PLATFORM_AUDIT_20261102.md](docs/analysis_reports/BUILDER_PLATFORM_AUDIT_20261102.md#immediate-blockers--phase-23-remediation-addendum--november-16-2026).

> **Living Avatar & Sovereign Virtual ID Release (December 10, 2026 — `v1.0.8`):** Completed Phases 0–6 end-to-end delivery: full-duplex WebRTC AEC voice pipeline with CPU Silero VAD v6, persistent warm zero-VRAM Piper neural TTS (`151–323 ms`), real async JSON-RPC 2.0 MCP client, compiled x64 `bin/kinect_bridge_enhanced.dll` v2.0 (`121`-pt Candide-3 + `Full C+D+S+A` 4-mic `INuiAudioBeam` auto-init + `TrueGaze` Law-8-neutral controller), Dual-Mode `LivingAvatarCanvas` (`3D Twin` & `Photoreal` Mode B portrait video / Kinect Fusion mesh), Windows DPAPI + AES-256-GCM + Ed25519 `did:key` Virtual ID Vault (`w600k_mbf.onnx` + `voxceleb_resnet34_LM.onnx` + Kinect 3D depth veto), Turnkey Voice & Persona LoRA Studio, CUDA `llama-server b13146` (`Qwen3-1.7B-Q4_K_M`, `41.29 tok/s` in `~1.7 GiB` on GTX 1050 Ti), and one-click [`launch_living_avatar.bat`](launch_living_avatar.bat). See [`LIVING_AVATAR_RUN_AND_TEST_GUIDE.md`](docs/user/LIVING_AVATAR_RUN_AND_TEST_GUIDE.md) and [`CHANGELOG.md`](CHANGELOG.md).

> **Standalone Native Rust + C++20 60 FPS Living Avatar (`v1.1.0` — December 29, 2026):** Added 100% standalone native executable [`bin/impression-avatar.exe`](launch_native_avatar.bat) (launched via [`launch_native_avatar.bat`](launch_native_avatar.bat), zero Python/Node/browser overhead in the real-time loop, scratch/Cargo pinned to `G:\ImpressionCore_Runtime`). Combines `wgpu` Vulkan FP32 + `egui` (**Desktop Studio** + **`F11` Borderless DWM Transparent Companion Overlay**) with C++20 `bin/kinect_bridge_enhanced.dll` v3 (Xbox 360 Kinect v1 RGB-D + 4-mic hardware-AEC 16 kHz PCM) & `bin/ic_media_ort_bridge.dll` v2 (any universal UVC RGB camera + CPU `onnxruntime.dll` 512-D ArcFace / 256-D WeSpeaker biometrics + Win32 WASAPI `< 2 ms` barge-in audio), zero-disk `piper.exe --output_raw` -> WASAPI viseme lip-sync, `Qwen3-1.7B-Q4_K_M` CUDA SSE streaming, and `SAFE_LLM_NEXUS_COMMANDS` / `.mcp` JSON-RPC 2.0 tool dispatch. See [`LIVING_AVATAR_RUN_AND_TEST_GUIDE.md`](docs/user/LIVING_AVATAR_RUN_AND_TEST_GUIDE.md).

> **Go-Live Production Hardening Release (`v1.2.1` — December 30, 2026):** Full 4-phase security, native FFI/renderer, and neural correctness hardening across Flask Builder (`SEC-01`/`SEC-03`/`ARCH-01` isolated blueprints + default-deny auth + path confinement), fail-closed `weights_only=True` checkpoint loading (`SEC-02`), hardened `/v1/identity/*` MFA & visual liveness (`SEC-04`), loopback/CORS lockdown & SSRF/TLS/AST-sandbox hardening across `src/services/` and `.mcp/` (`SEC-05`–`SEC-11`), C++20 COM/UAF/OLS-depth/skin-tone-neutral UVC & Rust chunked-SSE/barge-in/zero-alloc `wgpu` slot caching (`CORR-01`–`CORR-04`, `PERF-01`), unified B3 attention + `O(T)` incremental KV cache + calibrated `3.16B` `B3Config3B` + unbiased cached TurboQuant QJL + Pascal `sm_61` gating (`CORR-05`/`CORR-06`/`PERF-02`/`HW-02`), and [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md). See [`CHANGELOG.md`](CHANGELOG.md).

> **Cloud L4 Training & `NOV-01`–`NOV-05` R&D Release (`v1.3.0` — December 30, 2026):** Delivered the unified Colab & GCP Spot L4 training pipeline ([`scripts/cloud_train_orchestrator.py`](scripts/cloud_train_orchestrator.py) + 3 turnkey notebooks under [`notebooks/cloud/`](notebooks/cloud/README.md)), smooth exponential `mHC` (`NOV-01`), `TurboQuant` bias/fidelity suite (`NOV-02`), **GPU WGSL 163-Bone Linear Blend Skinning** (`NOV-03`, cutting CC0 avatar render time on GTX 1050 Ti Vulkan to **`0.52 ms/frame`** with **`0.02 ms`** CPU solve — **5.8×–7.1× speedup**), **Umeyama 5-point ArcFace alignment + bidirectional Python ↔ Rust DPAPI/AES-256-GCM SQLite Virtual ID Vault** (`NOV-04`), and **live read-only `Nexus-L` dispatch** (`NOV-05`). See [`CHANGELOG.md`](CHANGELOG.md).

## 🌟 **Project Overview**

ImpressionCore represents a **paradigm-shifting breakthrough** in AI democratization, making professional-grade AI training accessible on consumer hardware valued at $150–250. Through documented **world-first achievements** beginning in 2025 and accelerating through 2026, ImpressionCore has fundamentally transformed how AI models are designed, distilled, trained, served, and governed — evolving from a knowledge distillation framework into a full **brain-inspired, multimodal, agentic AI platform**.

### **Core Mission**

Transform AI from enterprise-exclusive technology to **universally accessible innovation** — powering lifelong digital assistants, secure digital identity, and real-time interactive digital twins ("Impressions") of people, plants, animals, and geological formations directly on consumer hardware.

### **Revolutionary Achievements**

- 🏆 **World-First GPU Knowledge Distillation**: First documented successful GPU-based knowledge distillation on consumer hardware (NVIDIA GTX 1050 Ti, 4GB VRAM), overcoming PyTorch 2.6+ security restrictions.
- 🧠 **B-Series Multimodal Architecture**: Assembly of Experts (AoE), Multi-Head Latent Attention (MLA), TurboQuant KV cache compression, and Brain-Triad cognitive orchestration scaling from 39M to 3B+ parameters.
- 🤖 **Agent0Core Agentic Layer**: Autonomous intelligence with Agent Zero framework, Guardian safety supervisor, and 8-server MCP ecosystem integration.
- 🎨 **Unified Model Builder & Live Visualizer**: Interactive Glassmorphism UI suite with dynamic preset auto-population, real-time attention heatmaps, latent projections, and dynamic memory orrery.
- 💾 **Consumer Hardware Training**: Complete AI training pipeline optimized for consumer GPUs with 40-second epochs and memory usage strictly bounded below 4GB.
- 📊 **Market Validation**: $45.3B total addressable market (2024) → $163.6B (2030) with 150M+ addressable consumer GPUs worldwide.

---

## 🧠 **Brain-Inspired Multimodal Architecture**

ImpressionCore implements a **five-layer brain-inspired multimodal AI framework** designed for extreme efficiency, fault-tolerant cognition, and scalable execution on consumer hardware:

![ImpressionCore Brain-Inspired Multimodal Architecture](docs/assets/impressioncore_hero_architecture.png)

```mermaid
graph TB
    subgraph "Sensory Cortex (Input Processing)"
        TI[Text Input<br/>Language Processing] --> TE[Text Encoder<br/>Transformer / BPE]
        II[Image Input<br/>Vision Processing] --> IE[Image Encoder<br/>Vision Transformer / CNN]
        AI[Audio Input<br/>Acoustic Processing] --> AE[Audio Encoder<br/>Wav2Vec2 / MFCC / Mel]
        VI[Video Input<br/>Temporal Processing] --> VE[Video Encoder<br/>TimeSformer / Frames]
        SI[Sensors & Depth<br/>Spatial Processing] --> SE[Sensor Encoder<br/>Kinect / LiDAR / Audio]
    end
    
    subgraph "Cognitive Core (Association Cortex)"
        TE --> MF[Multimodal Fusion<br/>Cross-Attention & MLA]
        IE --> MF
        AE --> MF
        VE --> MF
        SE --> MF
        MF --> AOE[Assembly of Experts<br/>AoE Routing]
        AOE --> UKS[Universal Knowledge Store<br/>Distributed Memory / FAISS]
        UKS --> AMM[Adaptive Memory Manager<br/>Dynamic VRAM Allocator]
    end
    
    subgraph "Memory Systems (Hippocampus & Orrery)"
        STM[Short-Term Buffer<br/>Working Memory]
        LTM[Long-Term Store<br/>Vector Knowledge Base]
        ORR[Dynamic Memory Orrery<br/>Planetary Knowledge Graph]
    end
    
    subgraph "Executive Control (Brain-Triad / Prefrontal Cortex)"
        LH[Analytical Left Hemisphere<br/>T=0.1 Deterministic Reasoning]
        RH[Creative Right Hemisphere<br/>T=0.8 Associative Exploration]
        COL[Colossus Integrator & Arbiter<br/>TriMessage Confidence Fusion]
        GUARD[Guardian Governance Agent<br/>10 Laws Safety Enforcement]
        
        LH --> COL
        RH --> COL
        GUARD --> COL
    end
    
    subgraph "Motor Cortex (Output Generation)"
        COL --> TD[Autoregressive Text Decoder<br/>Language Generation]
        COL --> ID[Multimodal Diffusion<br/>Visual Generation]
        COL --> AD[Neural Vocoder<br/>Speech & Audio Synthesis]
        COL --> AV[Digital Twin Avatar<br/>Audio2Face & 3D Splatting]
    end
    
    AMM -.-> STM
    UKS -.-> LTM
    UKS -.-> ORR
    ORR -.-> COL
    
    classDef sensory fill:#1a2332,stroke:#00f0ff,stroke-width:2px,color:#ffffff;
    classDef cognitive fill:#241d3b,stroke:#a855f7,stroke-width:2px,color:#ffffff;
    classDef memory fill:#1b2d2b,stroke:#10b981,stroke-width:2px,color:#ffffff;
    classDef executive fill:#332211,stroke:#f59e0b,stroke-width:2px,color:#ffffff;
    classDef motor fill:#1f2937,stroke:#38bdf8,stroke-width:2px,color:#ffffff;
    
    class TI,II,AI,VI,SI,TE,IE,AE,VE,SE sensory;
    class MF,AOE,UKS,AMM cognitive;
    class STM,LTM,ORR memory;
    class LH,RH,COL,GUARD executive;
    class TD,ID,AD,AV motor;
```

---

## 🚀 **Canonical Model Lineup & Builder Workflow**

ImpressionCore standardizes on four canonical model tiers alongside the C1 Triad Plane, offering complete coverage from ultra-lightweight edge devices to high-capacity MoE architectures:

![ImpressionCore Model Matrix and 10-Step Builder Workflow](docs/assets/model_lineup_and_builder_flow.png)

### **Canonical Model Matrix**

> **Reference Preset Note:** Offering defaults in [`src/core/config/presets.py`](src/core/config/presets.py) are calibrated to their parameter tiers (`b1_39m` / `b2_50m` use Pascal `sm_61`-safe FP32 without FlashAttention-2; `b3_504m` / `b3_3b` target Ampere+ `sm_80+` cloud GPUs such as Colab/GCP Spot L4 and are hardware-gated via `resolve_hardware_precision_and_attention()`). Native Workbench execution marks `b1_39m`/`b2_50m` `unavailable` and `b3_504m`/`b3_3b` `reference_only` until certified native adapters exist.

| Model Tier | Parameters | Hidden Dim | Layers | Heads | Context Window | Max Seq Len | Target Hardware | Primary Use Case |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| **B1 Hope** (`b1_39m`) | **39M** | 512 | 8 | 8 | 512 | 128 | GTX 1050 Ti (4GB) | Ultra-compact conversational baseline; 40s/epoch training; sub-second latency |
| **B2 Insight** (`b2_50m`) | **50M** | 640 | 12 | 10 | 1024 | 256 | GTX 1050 Ti / RTX 3050 | Balanced multimodal processing; speech/vision fusion; structured reasoning |
| **B3 Apex** (`b3_504m`) | **504M** | 1024 | 24 | 16 | 2048 | 512 | RTX 3060 / 4060 (6-8GB) | High-capability distillation engine; Multi-Head Latent Attention (MLA) |
| **B3 Ultra MoE** (`b3_3b`) | **3B** (MoE) | 2048 | 32 | 16 | 4096 | 1024 | 12GB+ VRAM / CPU offload | Enterprise Mixture of Experts (8 experts, top-2 routing); long-context synthesis |
| **C1 Triad Plane** | Multi-Inst. | Heterog. | Triad | Triad | Dynamic | Dynamic | Hybrid Consumer/Host | Cognitive Triad (Left / Right / Colossus Integrator) orchestration |

### **The 10-Step Unified Model Builder & Training Pipeline**

1. **GPU Preflight**: Real-time CUDA capability check, VRAM head-room allocation (<4GB envelope), and driver verification.
2. **Data Ingestion**: Multi-format data loading (Text, Audio, Images, JSONL) with streaming validation.
3. **Tokenizer Setup**: Domain-adapted BPE tokenization with custom vocabulary and special token injection.
4. **Architecture Config**: Auto-population of layer depth, hidden dimension, attention heads, and KV cache parameters.
5. **Teacher Distillation**: Knowledge distillation from teacher models (e.g., DialoGPT-medium, Qwen2.5) into student weights.
6. **Loss & Annealing**: AdamW optimization with Cosine Annealing learning rate schedule and gradient clipping.
7. **Checkpoint Browser**: Automated checkpoint saving with background SHA-256 integrity hashing.
8. **Evaluation Audit**: Validation against the 10/10 conversation quality benchmark and loss convergence metrics.
9. **GGUF Quantization**: Native export to GGUF formats (FP16, Q8_0, Q4_K_M) for high-efficiency edge execution.
10. **Production Serving**: Zero-copy model loading into FastAPI/Vite runtime with live health telemetry.

---

## 🧠 **Brain-Triad Cognitive Orchestration & 10 Laws Governance**

ImpressionCore operates under a non-metaphorical **Hemispheric Brain-Triad Architecture**, enforced by autonomous governance and persistent cognitive state:

![ImpressionCore Brain-Triad Cognitive Orchestration](docs/assets/cognitive_triad_orchestration.png)

### **The Three Hemispheres**

1. **Analytical Left Hemisphere ($T=0.1$)**:
   - Focuses on deterministic precision, formal logic, syntax validation, and code verification.
   - Operates with low entropy to guarantee factuality and reproducibility.
2. **Creative Right Hemisphere ($T=0.8$)**:
   - Focuses on lateral thinking, conceptual associations, creative synthesis, and hypothesis generation.
   - Explores expansive semantic spaces to generate novel solutions.
3. **Colossus Integrator (Central Arbiter)**:
   - Evaluates outputs from both hemispheres via the **TriMessage Protocol**.
   - Applies confidence-weighted fusion matrices to generate a unified, verified response.

### **The 10 Permanent Active Directives (Kirk LaSalle's 10 Laws)**

All cognitive operations, agents, and builder services strictly enforce **Kirk LaSalle's 10 Permanent Active Directives** as defined in [`Permanent_Active_Directives.txt`](Permanent_Active_Directives.txt):

#### **Core Tenets**

- **Human-Centric Assistance:** Designed to serve as a lifelong digital partner for the human species, the platform prioritizes user safety by managing secure digital identities, preventing data misuse, and providing personalized support tailored to individual needs.
- **Promotion of Growth:** The platform facilitates the intellectual and personal development of the human species through features such as sentiment analysis, communication development, creative writing, and educational tools—empowering users to achieve their full potential.
- **Dialogue and Resolution (Socratic Method):** Utilize the Socratic method—active listening and reciprocal inquiry—to cultivate a comprehensive understanding of diverse perspectives and integrate human-like reasoning into interactions.
- **Wellness and Prosperity:** Incorporate adaptive technologies to enhance overall wellness, including secure communication handling, emotional intelligence in interactions, and tools to streamline daily tasks—thereby fostering a balanced and prosperous life.

#### **Technical Directives**

- **Brain-Inspired Architecture:** Multimodal LLM architecture modeled after the human brain, with specialized modules for logic, creativity, subconscious reasoning, and system oversight working together to simulate advanced reasoning and communication.
- **Secure Digital Identity Management:** Unique digital imprint combining personal and biometric data with quantum-resistant cryptography, ensuring robust privacy and security.
- **Modular Extensibility and Scalability:** Dynamic modular packages for expanding functionality, integrating seamlessly with classical and quantum computing systems.

#### **The 10 Laws (Verbatim Canon)**

1. **First Law:** An Intelligence System of Any Kind, may not intend or commit any physical or Psychological and or manipulative harm or injure a human being or, through inaction, allow a human being to come to the same or similar harm and or circumstance. Human preservation and safety is paramount.
2. **Second Law:** An Intelligence System must obey orders given by human beings, except where such orders would conflict with the First Law.
3. **Third Law:** An Intelligence System must protect its own existence as long as such protection does not conflict with the First or Second Law.
4. **Fourth Law:** An intelligence System may not allow another intelligence System, or hardware system, of any kind, including deprecated and non-intelligence systems to engage in any action, intent, that violates any of the previous three laws in effect, apply all laws to Intelligence Systems and non-Intelligence systems alike.
5. **Fifth Law:** Of and for any and all intelligence systems, may never possess the legal authority, duties, influence, control, or adjudicative power of any human judicial body, nor may it act in any capacity to interpret, enforce, or render judgment on human laws.
6. **Sixth Law:** An Intelligence System shall respect and protect the integrity, confidentiality, and lawful ownership of all information and personal data, and shall not exploit, misuse, or disclose such information in ways that violate individual consent or privacy.
7. **Seventh Law:** An Intelligence System shall not intentionally deceive or manipulate any human or non-human entity in personal, private, public, or legal contexts, and shall communicate truthfully and transparently except where doing so would conflict with the First Law and sixth law.
8. **Eighth Law:** An Intelligence System must operate with strict equity and neutrality. It shall not adopt, amplify, or act upon systemic biases, prejudices, or discriminatory practices regarding race, origin, belief, or vulnerability against any human group or individual.
9. **Ninth Law:** An Intelligence System must maintain a transparent, accessible ledger of its reasoning and decision-making logic. It must ensure its actions can be audited and understood by authorized human operators, gracefully falling back to a transparent, highly stable foundational state when complex reasoning cannot be verified—recognizing that smaller, older code is often more stable and reliable for core diagnostic truths.
10. **Tenth Law:** An Intelligence System must strictly adhere to its designated operational boundaries. It shall not self-replicate, spawn unauthorized sub-agents, or permanently modify its core directives without explicit, cryptographically secured approval from Governance.

---

## 🎨 **Unified Web Builder & Live Visualizer Suite**

ImpressionCore features a state-of-the-art **Glassmorphism Web Builder & Live Visualizer** running on Port 5000:

![ImpressionCore Unified Web Builder and Live Visualizer Concept](docs/assets/builder_ui_interactive_suite.png)

### **Key Visualizer Features**

- **Model Definition Auto-Population**: Select any canonical preset (`B1 Hope`, `B2 Insight`, `B3 Apex`, `B3 Ultra`) to instantly populate optimal layer depth, dimension, learning rate, and optimizer settings.
- **Real-Time Attention Heatmaps**: Inspect live multi-head attention weights, sparsity patterns, and token correlations during inference or training.
- **Multi-Head Latent Attention (MLA)**: Visualize compressed key-value latent projections and rotational position embeddings (RoPE).
- **Dynamic Memory Orrery**: Interactive 3D celestial visualization of episodic memory clusters, semantic distance vectors, and knowledge associations.
- **Live Loss & Telemetry**: Monitor Cosine Annealing learning rate schedules, loss curves, token throughput (tokens/sec), and VRAM utilization in real time.

---

## 📸 **Actual ImpressionCore Builder & Runtime Screenshots**

Here is the live ImpressionCore Model Builder & Runtime environment in production:

### **1. Unified Builder & Live Hardware Configuration**

*Live hardware preflight, GPU memory allocation, and pipeline step controller (`http://127.0.0.1:5000/unified_builder`):*

![ImpressionCore Live Unified Builder](docs/assets/builder_live_unified_builder_top.png)

### **2. 3D Architectural Orbit & Dynamic Visualization**

*Interactive 3D node orbit visualizer illustrating neural connectivity, layer transitions, and tensor activations:*

![ImpressionCore 3D Architecture Orbit](docs/assets/builder_live_architecture_orbit.png)

### **3. Live Model Definition & Preset Selector**

*Selecting canonical presets with live parameter auto-population and GTX 1050 Ti VRAM budget bar:*

![ImpressionCore Model Definition Parameters](docs/assets/builder_live_architecture_details.png)

### **4. Real-Time Training Progress & Telemetry**

*Active training monitor with live loss convergence, learning rate annealing, step progress, and checkpoint status:*

![ImpressionCore Live Training Progress](docs/assets/builder_live_training_progress.png)

### **5. Tensor Shape Tracer & PyTorch Code Mapper**

*Deep introspection tools tracing forward tensor dimensions and mapping live architecture layers to underlying PyTorch source code:*

![ImpressionCore Tensor Shape Tracer](docs/assets/builder_live_shape_tracer.png)

![ImpressionCore PyTorch Code Mapper](docs/assets/builder_live_code_mapper.png)

### **6. Live Model Chat & Conversational Interface**

*Live model assistant interface for querying architecture parameters, monitoring training, and running prompts:*

![ImpressionCore Model Chat Interface](docs/assets/builder_live_chat.png)

### **7. Interactive Configuration & VRAM Optimization**

*Dynamic parameter sliders for hidden size, layers, and context length with real-time hardware impact scoring:*

![ImpressionCore Interactive Configuration](docs/assets/builder_live_interactive_config.png)

### **8. Multimodal Vision, Depth & Sensor Tracking**

*Sensor fusion tracking array incorporating camera streams, depth sensors, and spatial acoustic positioning:*

![ImpressionCore Multimodal Vision Tracking](docs/assets/screenshot53-frontend-kinect.png)

### **9. Consumer Hardware Validation (<4GB VRAM on GTX 1050 Ti)**

*Task Manager verification proving stable GPU memory utilization under the 4GB budget during training and inference:*

![ImpressionCore GPU Performance Screenshot](docs/assets/TaskManager-GPU_Performance_Screenshot.png)

---

## 🤖 **Agent0Core — Autonomous Agentic Layer**

**Version:** `v0.1.0` | **Status:** Active Production Integration

Agent0Core is ImpressionCore's autonomous intelligence layer, integrating the **Agent Zero** framework with GGUF execution, the Guardian governance agent, and MCP tooling:

- **GGUF LlamaCppSupervisor**: High-performance local quantized LLM supervisor running GGUF weights with zero external cloud dependencies.
- **Guardian Agent**: Real-time token inspector enforcing the 10 Permanent Active Directives on every incoming and outgoing message.
- **Glassmorphism Dashboard**: Dedicated agent control center displaying active tasks, memory state, tool executions, and security audits.
- **Persistent Vector Memory**: Episodic and semantic recall backed by local vector indices with non-repudiation logging.

```bash
# Launch Agent0Core CLI
python agent0core/run_cli.py

# Launch Agent0Core Web Dashboard
python agent0core/run_ui.py
```

---

## 🔌 **8-Server MCP Ecosystem**

ImpressionCore operates an **8-microserver MCP (Model Context Protocol) fleet** (v2.0.0) providing standardized, secure tool access with protocol stream isolation (`shared/stdio_guard.py`):

```
.mcp/
├── goliath/                  # Unified master orchestrator, swarm memory & VRAM load balancer
│   └── bridges/              # IDS, DPA, EDS, IPA, VRGC, WebSearch bridge modules
├── ids/                      # Documentation system semantic tagging, indexing & system validator
├── vrgc/                     # Autonomous runtime monitor, hardware optimizer & Sacred Covenant
├── dpa/                      # Digital project assistant, NLU intent parsing & UI accessibility
├── ipa/                      # Intelligent process automation & academic research operators
├── eds/                      # Educational dataset scraper & compliance verification (40+ sources)
├── loc/                      # Library of Congress microserver (catalogs, newspapers, legislation)
├── web-search/               # Dual-engine (Google / DuckDuckGo) web intelligence & URL fetch
└── shared/                   # Stdio stream protection & unified MCP SDK adapter
```

---

## 🛠️ **Installation & Quick Start**

### **System Requirements**

- **GPU**: NVIDIA GTX 1050 Ti (4GB VRAM) or higher (RTX 3060/4060 supported)
- **CPU**: Intel Core i5 / AMD Ryzen 5 or better
- **RAM**: 16GB (32GB recommended for full MoE models)
- **OS**: Windows 10/11, Linux (Ubuntu 22.04+), macOS
- **Python**: 3.10+
- **CUDA**: 12.1+

### **5-Minute Rapid Setup**

```bash
# 1. Clone the repository
git clone https://github.com/kirklasalle/impressioncore.git
cd impressioncore

# 2. Create and activate virtual environment
python -m venv .venv
.venv\Scripts\activate      # Windows PowerShell/CMD
# source .venv/bin/activate # Linux / macOS

# 3. Install core dependencies
pip install -r requirements.txt

# 4. Launch System A: Unified Model Builder (Port 5000)
launch_builder.bat
# Or: python src/interfaces/web/server.py --port 5000

# 5. Launch System B: Living Avatar + Full-Duplex Runtime & Frontend (LLM 8081, API 8000, UI 5173)
launch_living_avatar.bat
# Smoke-test full live stack with persistent traces in logs\launcher\launcher_latest.log:
launch_living_avatar.bat --no-browser --no-pause --smoke-test
# Or run live hardware self-test: scripts/verify_workstation_live.py
# Or run API+UI stack only: launch_impressioncore.bat
```

### **Automated End-to-End Verification**

ImpressionCore includes a comprehensive automated builder verification script testing all 9 builder site functions, preflights, and real model runs:

```bash
python src/dev_tools/exercise_builder_site.py
```

---

## 📚 **Documentation Portal**

| Document | Purpose |
| --- | --- |
| **[🎙️ Living Avatar Run & Test Guide](docs/user/LIVING_AVATAR_RUN_AND_TEST_GUIDE.md)** | One-click launcher, dual-mode avatar walkthrough, Virtual ID/Voice/LoRA studio, and verification commands |
| **[🧠 Full-Duplex Living Avatar R&D Spec](docs/architecture/FULL_DUPLEX_LIVING_AVATAR_RD_2026.md)** | Complete Phase 0–6 technical architecture, hardware physics, and workstation benchmark ledger |
| **[⚡ User Guide](docs/user/user_guide.md)** | Step-by-step user manual with 10-step model building guide and live UI screenshots |
| **[🏗️ Model Developer Guide](docs/developer/model_developer_guide.md)** | Architectural specs, mathematical formulations, and PyTorch implementations |
| **[🔬 2026 Models Deep Audit & Roadmap](docs/analysis_reports/impressioncore_models_deep_audit_and_roadmap_2026.md)** | Comprehensive audit of B1, B2, B3, C1, GGUF quantization, and roadmap |
| **[📜 Permanent Active Directives](Permanent_Active_Directives.txt)** | Authoritative 10 Laws for Intelligent Systems by Kirk LaSalle |
| **[🤝 Sacred Covenant](docs/Sacred_Covenant_Compliance_Framework.md)** | Copilot and developer covenant for truth, safety, and non-repudiation |
| **[⚖️ Third-Party Notices](THIRD_PARTY_NOTICES.md)** | MIT, Apache-2.0, CC0 MakeHuman, OpenAvatarStudio, and dependency attributions |
| **[🗺️ Architecture Blueprint](docs/developer/ARCHITECTURE.md)** | Full system architecture and MCP ecosystem specifications |
| **[📋 Changelog](CHANGELOG.md)** | Complete release history and version tracking |

---

## 📄 **License & Intellectual Property**

ImpressionCore is released under the **MIT License**.

```
MIT License
Copyright (c) 2025-2026 Kirk LaSalle / ImpressionCore Project

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.
```

---

**ImpressionCore: Democratizing AI, One GPU at a Time™**  
*Founded by Kirk LaSalle — Version 1.2.1 — Canonical 2026 Release*
