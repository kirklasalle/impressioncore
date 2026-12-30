"""Phase 2 tests: Native Kinect Bridge v2.0 ABI, ISensorProvider, GCC-PHAT DOA, TrueGaze, and Dual-Mode Avatar."""

from __future__ import annotations

import ctypes
import sys
from pathlib import Path
from types import SimpleNamespace

import numpy as np
import pytest
from fastapi.testclient import TestClient
from starlette.websockets import WebSocketDisconnect

from src.intelligence.spatial_audio import (
    KINECT_V1_MIC_POSITIONS_M,
    SPEED_OF_SOUND_M_S,
    estimate_doa_gcc_phat,
    fuse_audio_visual_target,
)
from src.orchestrator.kinect_fusion_adapter import KinectFusionAdapter
from src.orchestrator.living_avatar_controller import LivingAvatarController
from src.vision.sensor_provider import (
    ARKIT_52_BLENDSHAPES,
    GenericCameraSensorProvider,
    KinectV1SensorProvider,
    SensorProviderManager,
    kinect_au_to_arkit_52,
)
from src.vision.true_gaze import TrueGazeSolver

_DLL_PATH = Path(r"d:\Projects\impressioncore\bin\kinect_bridge_enhanced.dll")


def test_native_kinect_bridge_v2_dll_abi():
    """Compiled x64 kinect_bridge_enhanced.dll exports v2.0 symbols and fails safely on null pointers."""
    assert _DLL_PATH.exists(), f"Missing native Kinect DLL: {_DLL_PATH}"
    dll = ctypes.WinDLL(str(_DLL_PATH))

    dll.GetBridgeVersion.restype = ctypes.c_char_p
    dll.GetFeatureFlags.restype = ctypes.c_int
    dll.GetFaceMesh.argtypes = [ctypes.POINTER(ctypes.c_float), ctypes.c_int]
    dll.GetFaceMesh.restype = ctypes.c_int
    dll.GetFaceAnimationUnits.argtypes = [ctypes.POINTER(ctypes.c_float), ctypes.c_int]
    dll.GetFaceAnimationUnits.restype = ctypes.c_int
    dll.GetFaceShapeUnits.argtypes = [ctypes.POINTER(ctypes.c_float), ctypes.c_int, ctypes.POINTER(ctypes.c_int)]
    dll.GetFaceShapeUnits.restype = ctypes.c_int
    dll.GetFullSkeleton.argtypes = [
        ctypes.c_void_p,
        ctypes.POINTER(ctypes.c_float),
        ctypes.POINTER(ctypes.c_int),
        ctypes.POINTER(ctypes.c_int),
        ctypes.c_int,
    ]
    dll.GetFullSkeleton.restype = ctypes.c_int
    dll.GetBeamAngle.argtypes = [ctypes.POINTER(ctypes.c_double)]
    dll.GetBeamAngle.restype = ctypes.c_int
    dll.SetBeamAngle.argtypes = [ctypes.c_double]
    dll.SetBeamAngle.restype = ctypes.c_int
    dll.GetSoundSourceAngle.argtypes = [ctypes.POINTER(ctypes.c_double), ctypes.POINTER(ctypes.c_double)]
    dll.GetSoundSourceAngle.restype = ctypes.c_int

    version = dll.GetBridgeVersion()
    assert version is not None and version.startswith(b"KinectBridgeEnhanced v")
    assert b"v2.0" in version or b"v3.0" in version
    assert (dll.GetFeatureFlags() & 0x08) == 0x08

    # Null/uninitialized boundary guards return negative errors cleanly with zero crashes
    assert dll.GetFaceMesh(None, 0) < 0
    assert dll.GetFaceAnimationUnits(None, 0) < 0
    assert dll.GetFaceShapeUnits(None, 0, None) < 0
    assert dll.GetBeamAngle(None) < 0
    assert dll.SetBeamAngle(15.0) < 0
    assert dll.GetSoundSourceAngle(None, None) < 0


def test_sensor_provider_au_to_arkit52_and_generic_camera():
    """Kinect AU->ARKit52 mapping, depth liveness, generic webcam fallback, and manager selection."""
    bs = kinect_au_to_arkit_52([0.3, 0.75, -0.6, 0.2, 0.1, 0.5])
    assert set(bs.keys()) == set(ARKIT_52_BLENDSHAPES)
    assert bs["jawOpen"] == pytest.approx(0.75)
    assert bs["mouthSmileLeft"] == pytest.approx(0.6)
    assert bs["browDownLeft"] == pytest.approx(0.2)
    assert bs["browOuterUpRight"] == pytest.approx(0.5)
    assert all(0.0 <= v <= 1.0 for v in bs.values())

    # Mock live Kinect connector returning 121 vertices, 6 AUs, pose, curved depth ROI, and DOA
    xx, yy = np.meshgrid(np.linspace(-1.0, 1.0, 160), np.linspace(-1.0, 1.0, 120))
    depth_roi = (1100.0 - 95.0 * (1.0 - np.clip(xx**2 + yy**2, 0.0, 1.0))).astype(np.uint16)

    fake_kinect = SimpleNamespace(
        is_open=True,
        read=lambda: (
            True,
            {
                "color": np.zeros((480, 640, 3), dtype=np.uint8),
                "raw_depth": depth_roi,
                "skeleton": {"HEAD": [0.1, 0.3, 1.2]},
            },
        ),
        process_face=lambda color, depth=None: {
            "success": True,
            "pitch": 2.5,
            "yaw": -4.0,
            "roll": 0.5,
            "tx": 0.1,
            "ty": 0.2,
            "tz": 1.15,
        },
        get_face_mesh=lambda max_points=121: [[0.01 * i, 0.0, 1.0] for i in range(max_points)],
        get_face_animation_units=lambda: [0.0, 0.4, -0.5, 0.0, 0.0, 0.2],
        get_audio_spatial_data=lambda: {"beam_angle": -5.0, "source_angle": -4.5, "confidence": 0.9},
    )

    k_provider = KinectV1SensorProvider(fake_kinect)
    cam_provider = GenericCameraSensorProvider()
    mgr = SensorProviderManager(kinect_provider=k_provider, camera_provider=cam_provider)
    assert mgr.active_provider().name == "kinect_v1"

    frame = mgr.read_frame()
    assert len(frame.face_mesh_3d) == 121
    assert frame.blendshapes["jawOpen"] == pytest.approx(0.4)
    assert frame.blendshapes["mouthSmileRight"] == pytest.approx(0.5)
    assert frame.depth_liveness_mm > 5.0
    assert frame.audio_doa_deg == -4.5

    cam_frame = cam_provider.process_bgr_frame(np.zeros((120, 160, 3), dtype=np.uint8))
    assert cam_frame.source == "generic_camera"

    # Simulated fallback when hardware disconnected
    fake_kinect.is_open = False
    cam_provider._cap = None
    assert SensorProviderManager(kinect_provider=k_provider, camera_provider=None).active_provider().name == "simulated"


def test_spatial_audio_gcc_phat_and_av_fusion():
    """4-mic Kinect GCC-PHAT estimates azimuth within +-6 deg and fuses with 3D head XYZ."""
    sample_rate = 16000
    duration = 0.25
    t = np.arange(int(sample_rate * duration), dtype=np.float64) / sample_rate

    def _synth_array(target_deg: float) -> np.ndarray:
        sin_theta = np.sin(np.deg2rad(target_deg))
        channels = []
        for x_m in KINECT_V1_MIC_POSITIONS_M:
            tau = -(x_m * sin_theta) / SPEED_OF_SOUND_M_S
            tt = t - tau
            sig = np.sin(2.0 * np.pi * (450.0 + 1800.0 * tt) * tt) * np.hanning(t.size)
            channels.append(sig.astype(np.float32))
        return np.stack(channels, axis=0)

    for true_angle in (-30.0, 0.0, 35.0):
        res = estimate_doa_gcc_phat(_synth_array(true_angle), sample_rate=sample_rate)
        assert abs(res["azimuth_deg"] - true_angle) <= 6.0, f"Expected ~{true_angle}, got {res}"
        assert res["confidence"] > 0.35
        assert res["num_mics"] == 4

    fused = fuse_audio_visual_target(28.0, 0.8, [0.55, 0.0, 1.0])
    assert fused["speaker_locked"] is True
    assert -50.0 <= fused["recommended_beam_deg"] <= 50.0


def test_true_gaze_vor_saccade_blink_and_law8():
    """TrueGazeSolver produces VOR counter-rotation, ballistic saccades, blinks, and neutral cognitive states."""
    solver = TrueGazeSolver()
    solver.step(0.016, head_yaw_deg=0.0, head_pitch_deg=0.0, target_yaw_deg=0.0)

    # Impulse head rotation +15 deg -> VOR counter-rotates eye negative
    vor = solver.step(0.016, head_yaw_deg=15.0, head_pitch_deg=0.0, target_yaw_deg=0.0)
    assert vor["vor_active"] is True
    assert vor["eye_yaw"] < -2.0

    # Ballistic saccade toward +25 deg target
    sac = solver.step(0.016, head_yaw_deg=15.0, head_pitch_deg=0.0, target_yaw_deg=25.0)
    assert sac["saccade_active"] is True

    # Reflective (Law-8 neutral) stepping through blink cycle
    blinks = []
    for _ in range(280):
        out = solver.step(0.016, head_yaw_deg=0.0, target_yaw_deg=0.0, cognitive_state="REFLECTIVE")
        blinks.append(out["blink"])
    assert max(blinks) > 0.5
    assert out["cognitive_state"] == "REFLECTIVE"


def test_living_avatar_controller_dual_mode_vram_guard_and_fusion_capture(tmp_path):
    """LivingAvatarController toggles 3D/photoreal modes, respects 3.0 GB VRAM ceiling, and exports fusion mesh."""
    ctrl = LivingAvatarController()
    m1 = ctrl.set_avatar_mode("3d_twin")
    assert m1["avatar_mode"] == "3d_twin"
    assert m1["renderer_backend"] == "webgl_3d_twin"

    m2 = ctrl.set_avatar_mode("photoreal", allow_video=True, vram_used_gb=1.8)
    assert m2["avatar_mode"] == "photoreal"
    assert m2["renderer_backend"] == "musetalk_video"

    # Over VRAM ceiling -> gracefully falls back from video to kinect_fusion_mesh
    m3 = ctrl.set_avatar_mode("photoreal", allow_video=True, vram_used_gb=3.15)
    assert m3["avatar_mode"] == "photoreal"
    assert m3["renderer_backend"] == "kinect_fusion_mesh"

    adapter = KinectFusionAdapter()
    cap = adapter.capture_3d_head_mesh(tmp_path / "avatar_meshes")
    assert cap["status"] == "CAPTURED"
    assert cap["vertex_count"] == 121
    assert len(cap["sha256"]) == 64
    assert (tmp_path / "avatar_meshes" / Path(cap["mesh_url"]).name).exists()
    assert (tmp_path / "avatar_meshes" / Path(cap["obj_url"]).name).exists()

    ctrl.ingest_viseme("O", 0.9, speaking=True)
    frame = ctrl.step()
    assert frame.blendshapes["mouthFunnel"] > 0.5
    assert frame.blendshapes["jawOpen"] > 0.35

    telem = frame.to_robotics_telemetry()
    assert telem["schema_version"] == "impressioncore.robotics.hcep.v1"
    assert len(telem["gaze_vector"]) == 3


def test_avatar_rest_and_websocket_stream(tmp_path, monkeypatch):
    """REST /v1/avatar/* and WS /v1/avatar/stream honor auth, capture meshes, and toggle modes live."""
    orig_stdout, orig_stderr = sys.stdout, sys.stderr
    try:
        from agent0core.config import default_config as agent_config
        from src.interfaces import triad_api
        from src.interfaces.routes import avatar as avatar_route

        monkeypatch.setattr(agent_config, "api_key", "avatar-secret-key")
        monkeypatch.setattr(triad_api, "initialize_runtime", lambda: None)
        monkeypatch.setattr(avatar_route, "_AVATAR_MESH_DIR", tmp_path / "meshes")
        monkeypatch.setattr(triad_api.api_state, "living_avatar_controller", None)

        with TestClient(triad_api.app) as client:
            headers = {"X-API-Key": "avatar-secret-key"}
            st = client.get("/v1/avatar/state", headers=headers)
            assert st.status_code == 200
            assert st.json()["state"]["avatar_mode"] == "3d_twin"

            mode_res = client.post(
                "/v1/avatar/mode",
                headers=headers,
                json={"mode": "photoreal", "allow_video": False},
            )
            assert mode_res.status_code == 200
            assert mode_res.json()["mode"]["renderer_backend"] == "kinect_fusion_mesh"

            cap_res = client.post("/v1/avatar/fusion/capture", headers=headers, json={"source": "kinect_fusion"})
            assert cap_res.status_code == 200
            assert cap_res.json()["vertex_count"] == 121

            rob = client.get("/v1/avatar/robotics/telemetry", headers=headers)
            assert rob.status_code == 200
            assert rob.json()["schema_version"] == "impressioncore.robotics.hcep.v1"

            # Unauthorized WS must fail closed with 4401
            with pytest.raises(WebSocketDisconnect) as ws_err:
                with client.websocket_connect("/v1/avatar/stream"):
                    pass
            assert ws_err.value.code == 4401

            # Authorized WS connects, toggles back to 3d_twin, sets viseme, and pings cleanly
            with client.websocket_connect("/v1/avatar/stream", headers=headers) as ws:
                init_msg = ws.receive_json()
                assert init_msg["type"] == "avatar_state"

                ws.send_json({"type": "set_mode", "mode": "3d_twin"})
                mode_msg = ws.receive_json()
                assert mode_msg["avatar_mode"] == "3d_twin"

                ws.send_json({"type": "set_viseme", "viseme": "AA", "weight": 0.9, "speaking": True})
                vis_msg = ws.receive_json()
                assert vis_msg["active_viseme"] == "AA"
                assert vis_msg["blendshapes"]["jawOpen"] >= 0.5

                ws.send_json({"type": "ping"})
                pong_msg = ws.receive_json()
                assert pong_msg["type"] == "pong"
    finally:
        sys.stdout = orig_stdout
        sys.stderr = orig_stderr
