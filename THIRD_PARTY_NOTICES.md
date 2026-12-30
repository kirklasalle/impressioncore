# Third-Party Notices & Attributions

ImpressionCore (Tier 1 Open-Source Community Edition) is released under the **MIT License** (see [`LICENSE`](LICENSE)).
This workspace incorporates, adapts, or interfaces with open-source components and assets from the following upstream projects. All copyright notices and license obligations of their respective authors are preserved below.

---

## 1. Adapted Native Avatar & PBR Components

### OpenAvatarStudio (MIT OR Apache-2.0)
- **Scope in ImpressionCore:** Adapted 163-bone CC0 skeletal rig solver, 52-ARKit glTF/VRM multi-primitive PBR importer, WGSL PBR+SSS shader architecture, and 2.5D multi-expression photoreal portrait animator (`native/impression-avatar/crates/avatar-renderer/src/{cc0_rig.rs,gltf_pbr.rs,photoreal_persona.rs,pbr_shader.wgsl}`).
- **License:** Dual-licensed under MIT License or Apache License, Version 2.0.

### MakeHuman Community CC0 Base Mesh, Skeleton & Assets (CC0 1.0 Universal)
- **Scope in ImpressionCore:** Optional runtime CC0 human base geometry (`base.obj`), 163-bone skeleton (`default.mhskel`), and FACS pose/texture assets loaded from `static/cc0_human/` or `IMPRESSIONCORE_OPENAVATAR_DIR`.
- **License:** CC0 1.0 Universal (Public Domain Dedication).

### HCEP / SkyrimTrueGaze Biological Gaze Model
- **Scope in ImpressionCore:** Biological vestibulo-ocular reflex (VOR), ballistic saccade, blink, and micro-saccade kinematics in `src/vision/true_gaze.py` and `native/impression-avatar/crates/avatar-core/` (strictly Law-8 neutral).

---

## 2. Core Python & ML Dependencies

| Component | License | Usage |
| --- | --- | --- |
| **PyTorch (`torch`, `torchvision`, `torchaudio`)** | BSD-3-Clause | Neural architectures (B3, mHC, TurboQuant, RLM) |
| **NumPy / SciPy / scikit-learn** | BSD-3-Clause | Numerical computing, OLS depth plane fitting, signal processing |
| **FastAPI / Starlette / Uvicorn / Pydantic** | MIT / BSD-3-Clause | Triad Runtime REST/WebSocket API |
| **Flask / Flask-CORS / Werkzeug** | BSD-3-Clause | Unified Model Builder studio |
| **cryptography** | Apache-2.0 OR BSD-3-Clause | AES-256-GCM & Ed25519 W3C `did:key` Virtual ID vault |
| **ONNX Runtime (`onnxruntime`)** | MIT | CPU-only biometric inference (`w600k_mbf.onnx`, `voxceleb_resnet34_LM.onnx`) |
| **FAISS (`faiss-cpu`)** | MIT | Vector similarity search for episodic memory |
| **NetworkX** | BSD-3-Clause | IDS knowledge graph representation (JSON-serialized) |
| **OpenCV (`opencv-python`)** | Apache-2.0 | Frame conversion & passive liveness analysis |
| **faster-whisper / CTranslate2** | MIT | Offline CPU int8 speech-to-text |

---

## 3. Core Rust & Frontend Dependencies

| Component | License | Usage |
| --- | --- | --- |
| **`wgpu` / `winit` / `egui` / `egui-wgpu` / `egui-winit`** | MIT OR Apache-2.0 | Standalone 60 FPS Vulkan/DX12 Living Avatar renderer & HUD |
| **`serde` / `serde_json` / `bytemuck` / `image` / `pollster`** | MIT OR Apache-2.0 | Native serialization, GPU vertex packing, and image I/O |
| **React / Vite / Lucide Icons / Three.js / Tailwind CSS** | MIT | Web Runtime Client (`src/interfaces/web_client/`) and Builder UI |

---

## 4. Optional Local Runtime Binaries & Model Weights (Not Bundled in Git)

The following external binaries and model weights are optionally provisioned locally under gitignored directories (`bin/`, `models/`, `static/`) and remain subject to their respective upstream licenses:

- **llama.cpp (`llama-server.exe`)** — MIT License.
- **Qwen3-1.7B GGUF weights** — Apache-2.0 License (Alibaba Cloud / Qwen Team).
- **Piper TTS (`piper.exe` & VITS voice models)** — MIT License / respective dataset voice licenses.
- **InsightFace (`w600k_mbf.onnx`)** — Check upstream InsightFace / Buffalo model terms for non-commercial vs. commercial deployment.
- **WeSpeaker (`voxceleb_resnet34_LM.onnx`)** — Apache-2.0 code; check VoxCeleb dataset terms before commercial redistribution.
- **Microsoft Kinect for Windows SDK v1.8 & Developer Toolkit** — Proprietary Microsoft SDK license (used via dynamic Windows DLL linking on user workstations with Kinect v1 hardware; not redistributed in this repository).
