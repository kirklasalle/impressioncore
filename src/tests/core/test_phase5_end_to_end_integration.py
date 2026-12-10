"""Phase 5 regression tests: Live Vision Sensor Bridge, Server Viseme/Barge-In Mirror, and Live Virtual ID."""

from __future__ import annotations

import asyncio
import sys
import threading
import time
from types import SimpleNamespace
from unittest.mock import patch

import numpy as np
from fastapi.testclient import TestClient

from src.core.security.identity.virtual_id_vault import OfficialVirtualIDVault
from src.intelligence.tts_service import TTSService
from src.intelligence.voice_cloning_pipeline import SovereignVoiceRegistry
from src.orchestrator.full_duplex_pipeline import FullDuplexSession
from src.orchestrator.living_avatar_controller import LivingAvatarController
from src.vision.sensor_provider import SensorProviderManager, VisionLayerSensorProvider


def _synthetic_face_image(seed: int = 42, size: int = 128) -> np.ndarray:
    rng = np.random.default_rng(seed)
    img = rng.integers(15, 240, size=(size, size, 3), dtype=np.uint8)
    for y in range(size):
        img[y, :, 1] = np.clip((img[y, :, 1].astype(np.int32) + (y * 2) % 90), 0, 255).astype(np.uint8)
    return img


def _curved_face_depth(h: int = 120, w: int = 120) -> np.ndarray:
    yy, xx = np.mgrid[0:h, 0:w]
    nx = (xx - w / 2.0) / (w / 3.0)
    ny = (yy - h / 2.0) / (h / 3.0)
    r2 = np.clip(nx**2 + ny**2, 0.0, 1.5)
    depth_mm = np.clip(950.0 - 45.0 * np.exp(-r2 * 1.4), 700.0, 1200.0).astype(np.uint16)
    return depth_mm


def test_vision_layer_sensor_provider_non_contending():
    """VisionLayerSensorProvider never probes hardware when stopped and reads buffered Kinect/cam frames when live."""
    open_calls = {"count": 0}

    class FakeVision:
        def __init__(self) -> None:
            self._is_running = False
            self._lock = threading.Lock()
            self.caps = {}
            self.active_cam_id = "98"
            self.latest_kinect_snapshot = None
            self.latest_raw_depth = None
            self._frames = {}

        def open(self):
            open_calls["count"] += 1

        def capture_all_frames(self):
            return dict(self._frames)

    vision = FakeVision()
    provider = VisionLayerSensorProvider(lambda: vision)
    mgr = SensorProviderManager(vision_provider=provider)

    # Privacy/consent invariant: falls back cleanly without calling vision.open()
    assert provider.is_available() is False
    assert provider.read_frame() is None
    assert mgr.active_provider().name == "simulated"
    assert open_calls["count"] == 0

    # Active Kinect snapshot yields Candide-3 blendshapes, DOA, depth liveness, and 3D skeleton
    vision._is_running = True
    vision.caps = {"98": object()}
    vision.latest_kinect_snapshot = {
        "timestamp": time.time(),
        "head_pose": {"pitch": 3.5, "yaw": -6.0, "roll": 1.0, "tx": 0.1, "ty": 0.05, "tz": 1.15},
        "face_mesh_3d": [[0.0, 0.0, 1.0], [0.02, 0.01, 0.98]],
        "animation_units": [0.1, 0.65, -0.4, 0.0, 0.0, 0.2],
        "raw_depth": _curved_face_depth(),
        "skeleton_joints": {"HEAD": [0.0, 0.5, 1.15]},
        "audio_doa_deg": -12.5,
        "audio_confidence": 0.88,
        "confidence": 0.94,
    }
    assert mgr.active_provider().name == "vision_layer"
    kinect_frame = mgr.read_frame()
    assert kinect_frame.source == "kinect_v1"
    assert kinect_frame.blendshapes["jawOpen"] > 0.6
    assert kinect_frame.blendshapes["mouthSmileLeft"] > 0.35
    assert kinect_frame.audio_doa_deg == -12.5
    assert kinect_frame.depth_liveness_mm > 5.0
    assert kinect_frame.skeleton_joints["HEAD"] == [0.0, 0.5, 1.15]

    # When Kinect snapshot clears, provider seamlessly falls back to buffered webcam BGR frame
    vision.latest_kinect_snapshot = None
    vision.active_cam_id = "0"
    vision._frames = {"0": _synthetic_face_image(seed=7, size=128)}
    cam_frame = mgr.read_frame()
    assert cam_frame.source == "generic_camera"
    assert open_calls["count"] == 0


def test_full_duplex_avatar_viseme_mirror_and_barge_in():
    """FullDuplexSession mirrors active TTS visemes into LivingAvatarController and halts cleanly on barge-in."""
    class SlowDummyLLM:
        async def generate_stream(self, prompt, system_prompt="", history=None, *, cancel_event=None, **kwargs):
            for tok in ["Hello ", "Kirk! ", "Your avatar ", "is speaking ", "now."]:
                if cancel_event is not None and cancel_event.is_set():
                    return
                yield tok
                await asyncio.sleep(0.03)

    ctrl = LivingAvatarController()
    events: list[dict] = []

    async def _exercise():
        async def _send(ev: dict):
            events.append(ev)

        tts = TTSService()
        tts.piper_bin = None
        tts.piper_model = ""
        session = FullDuplexSession(
            _send,
            llm_backend=SlowDummyLLM(),
            tts_service=tts,
            avatar_controller=ctrl,
            allow_pyttsx3=False,
        )
        await session.handle_control_message({"type": "text_turn", "text": "Speak a test phrase"})
        await asyncio.sleep(0.08)
        speaking_during_tts = ctrl.latest_state.speaking
        active_viseme_during_tts = ctrl.latest_state.active_viseme
        interrupted = await session.interrupt(reason="vad_barge_in")
        await session.close()
        return speaking_during_tts, active_viseme_during_tts, interrupted

    speaking_during, active_vis, interrupted = asyncio.run(_exercise())
    assert interrupted is True
    assert speaking_during is True
    assert active_vis != "sil"
    assert ctrl.latest_state.speaking is False
    assert ctrl.latest_state.active_viseme == "sil"


def test_phase5_api_duplex_avatar_bridge_and_live_virtual_id(tmp_path, monkeypatch):
    """End-to-end API routes connect /v1/audio/duplex to LivingAvatarController and /v1/identity/* to live vision."""
    class FastDummyLLM:
        async def generate_stream(self, prompt, system_prompt="", history=None, *, cancel_event=None, **kwargs):
            yield "Living avatar online."

    orig_stdout, orig_stderr = sys.stdout, sys.stderr
    try:
        from agent0core.config import default_config as agent_config
        from src.interfaces import triad_api
        from src.interfaces.routes import identity as identity_route

        monkeypatch.setattr(agent_config, "api_key", "phase5-secret-key")
        monkeypatch.setattr(triad_api, "initialize_runtime", lambda: None)

        avatar_ctrl = LivingAvatarController()
        monkeypatch.setattr(triad_api.api_state, "living_avatar_controller", avatar_ctrl)
        tts_api = TTSService()
        tts_api.piper_bin = None
        tts_api.piper_model = ""
        monkeypatch.setattr(triad_api.api_state, "tts_service", tts_api)
        orig_synth = triad_api.api_state.tts_service.synthesize_chunk
        monkeypatch.setattr(
            triad_api.api_state.tts_service,
            "synthesize_chunk",
            lambda text, emotion="neutral", allow_pyttsx3=True: orig_synth(text, emotion, allow_pyttsx3=False),
        )
        monkeypatch.setattr(
            triad_api.api_state,
            "virtual_id_vault",
            OfficialVirtualIDVault(tmp_path / "phase5_vault.db"),
        )
        monkeypatch.setattr(
            triad_api.api_state,
            "voice_registry",
            SovereignVoiceRegistry(tmp_path / "phase5_voices"),
        )
        monkeypatch.setattr(identity_route, "_DEFAULT_VOICE_DATASETS_DIR", tmp_path / "phase5_datasets")

        face_img = _synthetic_face_image(seed=19, size=120)
        fake_vision = SimpleNamespace(
            _is_running=True,
            _lock=threading.Lock(),
            caps={"98": object()},
            active_cam_id="98",
            latest_raw_depth=_curved_face_depth(120, 120),
            get_frame=lambda cam_id: face_img if str(cam_id) == "98" else None,
            capture_all_frames=lambda: {"98": face_img},
        )
        monkeypatch.setattr(triad_api.api_state, "triad_instance", SimpleNamespace(vision=fake_vision))

        headers = {"X-API-Key": "phase5-secret-key"}
        with TestClient(triad_api.app) as client:
            # 1) Full-duplex WebSocket turn drives shared LivingAvatarController state
            with patch(
                "src.orchestrator.full_duplex_pipeline.FullDuplexSession._resolve_llm_backend",
                return_value=FastDummyLLM(),
            ):
                with client.websocket_connect("/v1/audio/duplex", headers=headers) as ws:
                    ready = ws.receive_json()
                    assert ready["type"] == "session_ready"
                    ws.send_json({"type": "text_turn", "text": "Hello avatar"})
                    saw_audio = False
                    for _ in range(25):
                        msg = ws.receive_json()
                        if msg["type"] == "audio_chunk":
                            saw_audio = True
                        if msg["type"] == "turn_complete":
                            break
                    assert saw_audio is True
                    ws.send_json({"type": "interrupt", "reason": "test_stop"})
                    ws.send_json({"type": "ping"})
                    pong = ws.receive_json()
                    if pong.get("type") == "barge_in":
                        pong = ws.receive_json()
                    assert pong["type"] == "pong"
                    assert avatar_ctrl.latest_state.speaking is False

            # 2) Live sensor Virtual ID enrollment succeeds with curved Kinect depth and rejects flat depth spoof
            enroll_resp = client.post(
                "/v1/identity/enroll",
                headers=headers,
                json={"subject_name": "Kirk Live", "use_live_sensor": True},
            )
            assert enroll_resp.status_code == 200, enroll_resp.text
            did = enroll_resp.json()["did"]

            verify_resp = client.post(
                "/v1/identity/verify",
                headers=headers,
                json={"did": did, "use_live_sensor": True},
            )
            assert verify_resp.status_code == 200
            vjson = verify_resp.json()
            assert vjson["verified"] is True
            assert vjson["liveness_method"] == "kinect_3d_depth_veto"

            # Swap in flat monitor spoof depth -> must reject with HTTP 403 depth veto
            fake_vision.latest_raw_depth = np.full((120, 120), 1100, dtype=np.uint16)
            spoof_resp = client.post(
                "/v1/identity/enroll",
                headers=headers,
                json={"subject_name": "Flat Spoof", "use_live_sensor": True},
            )
            assert spoof_resp.status_code == 403
    finally:
        sys.stdout = orig_stdout
        sys.stderr = orig_stderr
