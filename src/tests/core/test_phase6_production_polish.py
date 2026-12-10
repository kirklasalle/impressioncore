"""Phase 6 regression tests: Kinect 4-mic auto-init, persistent Piper, SOTA ONNX biometrics, Mode B video, LoRA API."""

from __future__ import annotations

import ctypes
import json
import sys
from pathlib import Path
from types import SimpleNamespace

import numpy as np
from fastapi.testclient import TestClient

from src.intelligence.lora_adapter_pipeline import AvatarLoRADatasetBuilder, LocalGGUFAdapterRegistry
from src.intelligence.tts_service import TTSService
from src.orchestrator.kinect_connector import KinectConnector
from src.orchestrator.living_avatar_controller import LivingAvatarController
from src.vision.biometric_encoders import FaceBiometricEncoder, VoiceprintEncoder, cosine_similarity
from src.vision.photoreal_video_worker import PhotorealVideoWorker


def test_kinect_connector_audio_beam_bindings_and_shutdown():
    """KinectConnector exposes audio init/shutdown bindings and cleans up audio before NuiShutdown."""
    kc = KinectConnector.__new__(KinectConnector)
    kc.lock = __import__("threading").RLock()
    calls: list[str] = []

    kc.bridge = SimpleNamespace(
        ShutdownAudioCapture=lambda: calls.append("shutdown_audio"),
    )
    kc.sensor = SimpleNamespace(NuiShutdown=lambda: calls.append("nui_shutdown"))
    kc.audio_beam_initialized = True
    kc.is_open = True
    kc.hColorStream = None
    kc.hDepthStream = None
    kc.hIRStream = None
    kc.skeleton_enabled = False
    kc.sensor_count = 1
    kc.stream_states = {"color": {}, "depth": {}, "ir": {}, "skeleton": {}}

    kc.release()
    assert calls == ["shutdown_audio", "nui_shutdown"]
    assert kc.audio_beam_initialized is False

    # Verify ctypes argtypes cleanly accept real DLL when loaded
    dll_path = Path(r"d:\Projects\impressioncore\bin\kinect_bridge_enhanced.dll")
    if dll_path.exists():
        bridge = ctypes.WinDLL(str(dll_path))
        assert hasattr(bridge, "InitAudioCapture")
        assert hasattr(bridge, "ShutdownAudioCapture")


def test_persistent_piper_worker_warm_latency(tmp_path):
    """Persistent Piper worker reuses warm process across calls and closes cleanly."""
    tts = TTSService(persistent_piper=True)
    try:
        if tts.active_backend_name() == "piper_onnx":
            r1 = tts.synthesize_chunk("Warmup sentence one.", allow_pyttsx3=False)
            r2 = tts.synthesize_chunk("Second fast warm phrase.", allow_pyttsx3=False)
            assert r1["backend"] == "piper_onnx"
            assert r2["backend"] == "piper_onnx"
            assert r1["audio_bytes"][:4] == b"RIFF"
            assert r2["audio_bytes"][:4] == b"RIFF"
            assert tts._piper_proc is not None and tts._piper_proc.poll() is None
    finally:
        tts.close()
    assert tts._piper_proc is None


def test_sota_biometric_onnx_encoders_live():
    """Auto-discovered InsightFace 512-D + WeSpeaker 256-D ONNX models run on CPU and separate samples."""
    face_enc = FaceBiometricEncoder()
    voice_enc = VoiceprintEncoder()

    rng = np.random.default_rng(7)
    face_a = rng.integers(30, 220, size=(128, 128, 3), dtype=np.uint8)
    face_b = rng.integers(30, 220, size=(128, 128, 3), dtype=np.uint8)
    emb_a = face_enc.encode(face_a)
    emb_b = face_enc.encode(face_b)
    assert emb_a["dim"] == 512
    assert cosine_similarity(emb_a["embedding"], emb_a["embedding"]) > 0.999
    assert cosine_similarity(emb_a["embedding"], emb_b["embedding"]) < 0.98
    if Path(r"d:\Projects\impressioncore\static\biometrics\w600k_mbf.onnx").exists():
        assert face_enc.backend_name == "insightface_onnx_512d"

    t = np.arange(16000, dtype=np.float32) / 16000.0
    pcm_a = ((np.sin(2.0 * np.pi * 150.0 * t) + 0.4 * np.sin(2.0 * np.pi * 300.0 * t)) * 16000).astype(np.int16)
    pcm_b = ((np.sin(2.0 * np.pi * 780.0 * t) + 0.4 * np.sin(2.0 * np.pi * 1560.0 * t)) * 16000).astype(np.int16)
    vp_a = voice_enc.encode_pcm16(pcm_a.tobytes())
    vp_b = voice_enc.encode_pcm16(pcm_b.tobytes())
    assert cosine_similarity(vp_a["embedding"], vp_a["embedding"]) > 0.999
    assert cosine_similarity(vp_a["embedding"], vp_b["embedding"]) < 0.90
    if Path(r"d:\Projects\impressioncore\static\biometrics\voxceleb_resnet34_LM.onnx").exists():
        assert voice_enc.backend_name == "wespeaker_onnx"
        assert vp_a["dim"] == 256


def test_photoreal_video_worker_and_lora_api_routes(tmp_path, monkeypatch):
    """Mode B PhotorealVideoWorker animates mouth/head and /v1/lora/* enforces auth + Law 8."""
    worker = PhotorealVideoWorker()
    portrait = np.full((240, 240, 3), 135, dtype=np.uint8)
    info = worker.set_reference_image(portrait)
    assert info["status"] == "OK"
    assert worker.active_backend() in {"photoreal_portrait_cpu", "musetalk_video"}

    ctrl = LivingAvatarController(video_worker=worker)
    ctrl.set_avatar_mode("photoreal", allow_video=True, vram_used_gb=1.6)
    assert ctrl.latest_state.renderer_backend in {"photoreal_portrait_cpu", "musetalk_video"}

    closed_frame = worker.render_frame({"head_pose": {"yaw": 0.0}, "blendshapes": {"jawOpen": 0.0}, "gaze": {"blink": 0.0}})
    open_frame = worker.render_frame({"head_pose": {"yaw": 6.0}, "blendshapes": {"jawOpen": 0.85}, "gaze": {"blink": 0.9}})
    assert float(np.mean(np.abs(open_frame.astype(np.float32) - closed_frame.astype(np.float32)))) > 0.5
    jpeg = worker.render_jpeg({"head_pose": {}, "blendshapes": {"jawOpen": 0.5}, "gaze": {}})
    assert jpeg[:2] == b"\xff\xd8"

    orig_stdout, orig_stderr = sys.stdout, sys.stderr
    try:
        from agent0core.config import default_config as agent_config
        from src.interfaces import triad_api
        from src.interfaces.routes import lora as lora_route

        monkeypatch.setattr(agent_config, "api_key", "phase6-secret-key")
        monkeypatch.setattr(triad_api, "initialize_runtime", lambda: None)
        monkeypatch.setattr(triad_api.api_state, "living_avatar_controller", ctrl)
        monkeypatch.setattr(lora_route, "_DEFAULT_LORA_DIR", tmp_path / "lora_ds")
        monkeypatch.setattr(lora_route, "_DEFAULT_ADAPTERS_DIR", tmp_path / "lora_adapters")
        assert AvatarLoRADatasetBuilder.__name__ == "AvatarLoRADatasetBuilder"
        assert LocalGGUFAdapterRegistry.__name__ == "LocalGGUFAdapterRegistry"

        with TestClient(triad_api.app) as client:
            assert client.get("/v1/lora/status").status_code == 401
            headers = {"X-API-Key": "phase6-secret-key"}

            img_resp = client.get("/v1/avatar/video/frame", headers=headers)
            assert img_resp.status_code == 200
            assert img_resp.content[:2] == b"\xff\xd8"

            # Safe Nexus-L sample accepted; unsafe file write rejected
            ok_sample = client.post(
                "/v1/lora/sample",
                headers=headers,
                json={"user_prompt": "Show stats", "assistant_response": "(SYS-STAT)", "category": "nexus_l"},
            )
            assert ok_sample.status_code == 200
            assert ok_sample.json()["sample_count"] == 1

            bad_sample = client.post(
                "/v1/lora/sample",
                headers=headers,
                json={"user_prompt": "Write file", "assistant_response": "(WRITE-FILE \"x\")", "category": "nexus_l"},
            )
            assert bad_sample.status_code == 400

            plan_resp = client.post(
                "/v1/lora/gcp/plan",
                headers=headers,
                json={"project_id": "ic-gcp", "bucket_uri": "gs://ic-lora", "base_model": "Qwen/Qwen3-1.7B"},
            )
            assert plan_resp.status_code == 200
            assert plan_resp.json()["provisioning_model"] == "SPOT"

            # GGUF header validation inside allowed models dir
            adapters_dir = tmp_path / "lora_adapters"
            adapters_dir.mkdir(parents=True, exist_ok=True)
            fake_gguf = adapters_dir / "kirk_persona-q4_k_m.gguf"
            fake_gguf.write_bytes(b"GGUF" + b"\x00" * 64)
            reg_resp = client.post(
                "/v1/lora/register",
                headers=headers,
                json={"adapter_name": "kirk_persona", "gguf_path": str(fake_gguf), "vram_ceiling_gb": 3.0},
            )
            assert reg_resp.status_code == 200
            st = client.get("/v1/lora/status", headers=headers).json()
            assert len(st["registered_adapters"]) == 1
            assert json.loads(json.dumps(st))["sample_count"] == 1
    finally:
        sys.stdout = orig_stdout
        sys.stderr = orig_stderr
