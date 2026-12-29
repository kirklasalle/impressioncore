"""Tests for passive Kinect readiness detection, truthful capture state, NVML VRAM telemetry, and debug endpoints."""

from __future__ import annotations

import warnings
from types import SimpleNamespace

from fastapi import FastAPI
from fastapi.testclient import TestClient

from src.core.utils.gpu_vram_telemetry import get_system_vram_snapshot
from src.interfaces import api_state
from src.interfaces.routes import system, vision
from src.interfaces.telemetry_manager import TelemetryManager
from src.orchestrator.orbcloud_vision import OrbCloudVision


def _build_test_app() -> TestClient:
    vision._capture_status = {
        "status": "stopped",
        "active": False,
        "operator_stopped": False,
        "detail": "Capture has not been started.",
    }
    vision._capture_vision = None
    app = FastAPI()
    app.include_router(system.router)
    app.include_router(vision.router)
    return TestClient(app)


def test_nvml_vram_snapshot_has_no_pynvml_future_warning() -> None:
    with warnings.catch_warnings():
        warnings.simplefilter("error", FutureWarning)
        snap = get_system_vram_snapshot(force=True)
    assert isinstance(snap["vram_percent"], float)
    assert isinstance(snap["vram_used_gb"], float)
    assert isinstance(snap["vram_total_gb"], float)
    if snap["available"]:
        assert snap["vram_total_gb"] > 0.0
        assert 0.0 <= snap["vram_percent"] <= 100.0


def test_telemetry_manager_includes_vram_fields() -> None:
    tm = TelemetryManager(triad_instance=None)
    metrics = tm._gather_metrics()
    sys_block = metrics["system"]
    assert "ram_percent" in sys_block
    assert "vram_percent" in sys_block
    assert "vram_used_gb" in sys_block
    assert "vram_total_gb" in sys_block


def test_capture_operator_stopped_flag_tracks_explicit_stop_only() -> None:
    class _StubCam:
        def isOpened(self) -> bool:  # noqa: N802
            return True

    class _StubVision:
        def __init__(self) -> None:
            self.caps: dict[str, object] = {}
            self._frames: dict[str, object] = {}
            self.visual_buffer: list[object] = []
            self.last_known_detections: dict[str, object] = {}
            self.latest_skeleton = None
            self._is_running = False

        def open(self) -> bool:
            self._is_running = True
            self.caps["98"] = _StubCam()
            return True

        def close(self) -> None:
            self._is_running = False
            self.caps.clear()

    client = _build_test_app()
    api_state.triad_instance = SimpleNamespace(vision=_StubVision(), vision_active=False)
    try:
        initial = client.get("/v1/vision/capture").json()
        assert initial["active"] is False
        assert initial["operator_stopped"] is False

        started = client.post("/v1/vision/capture", json={"enabled": True}).json()
        assert started["active"] is True
        assert started["operator_stopped"] is False

        stopped = client.post("/v1/vision/capture", json={"enabled": False}).json()
        assert stopped["active"] is False
        assert stopped["operator_stopped"] is True
    finally:
        api_state.triad_instance = None


def test_passive_kinect_detection_and_debug_routes_before_open(monkeypatch) -> None:
    monkeypatch.setattr(system, "_query_kinect_sensor_count_passive", lambda: 1)
    monkeypatch.setattr(system, "_query_dshow_uvc_cameras_passive", lambda: [])

    real_vision = OrbCloudVision.__new__(OrbCloudVision)
    real_vision.caps = {}
    real_vision._frames = {}
    real_vision.visual_buffer = []
    real_vision._buffer_thread = None
    real_vision._is_running = False
    real_vision.pnp_inventory = []
    real_vision.hardware_metadata = {}
    real_vision.diag_hardware = lambda: {"status": "HEALTHY", "conflicts": []}

    client = _build_test_app()
    api_state.triad_instance = SimpleNamespace(
        vision=real_vision,
        vision_active=False,
        simultaneous_load=False,
        audio=SimpleNamespace(devices=[]),
        get_model_status=lambda: {
            "llm_loaded": True,
            "model_name": "Qwen3-1.7B-Q4_K_M",
            "vram_allocated_gb": 1.8,
            "agents": {},
        },
        get_hardware_status=lambda: {},
    )
    try:
        status_resp = client.get("/v1/system/status?refresh=true")
        assert status_resp.status_code == 200
        body = status_resp.json()
        assert body["components"]["vision"]["cameras_detected"] == 1
        assert body["components"]["vision"]["active_cameras"] == 0
        assert body["components"]["vision"]["kinect_detected"] is True
        assert body["components"]["vision"]["capture"]["operator_stopped"] is False
        assert "vram_percent" in body["vram"]

        hw_resp = client.get("/v1/hardware")
        assert hw_resp.status_code == 200
        hw_body = hw_resp.json()
        assert hw_body["physical_sensor_count"] == 1
        assert any(cam["id"] == 98 and cam["standby"] is True for cam in hw_body["detected_cameras"])

        dbg_resp = client.get("/v1/system/debug")
        assert dbg_resp.status_code == 200
        assert dbg_resp.json()["success"] is True

        ver_resp = client.get("/v1/system/verify")
        assert ver_resp.status_code == 200
        assert ver_resp.json()["checks"]["vision_layer"] == "STANDBY"

        trace_resp = client.get("/v1/vision/trace")
        assert trace_resp.status_code == 200
        assert trace_resp.json()["4_vision_is_running"] is False
    finally:
        api_state.triad_instance = None
