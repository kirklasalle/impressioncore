"""Tests for Kinect FPS/HCEP fixes, external LLM VRAM offload, and CPU embeddings."""

from __future__ import annotations

import json
import sys
import threading
from http.server import BaseHTTPRequestHandler, HTTPServer
from types import ModuleType

from src.orchestrator.orbcloud_vision import OrbCloudVision
from src.orchestrator.unified_triad import UnifiedBrainTriad


def test_update_hcep_zero_depth_does_not_raise() -> None:
    vision = OrbCloudVision.__new__(OrbCloudVision)
    vision.hcep_state = {
        "gaze_target_type": "LEFT_EYE",
        "target_pos": [0.5, 0.5, 1.0],
        "last_saccade": 1e12,
        "saccade_interval": 999.0,
        "micro_jitter": [0.0, 0.0],
        "interest_score": 0.0,
        "lock_stability": 0.0,
        "user_gaze": "UNKNOWN",
        "user_attention": 0.0,
    }
    vision._analyze_smile = lambda _landmarks: 0.0

    for target_type in ("LEFT_EYE", "RIGHT_EYE", "MOUTH"):
        vision.hcep_state["gaze_target_type"] = target_type
        vision.hcep_state["last_saccade"] = 1e12
        vision._update_hcep([0.5, 0.5, 0.0], {98: [{"landmarks": None}]})


def test_unified_triad_external_llm_skips_internvl_and_delegates(monkeypatch) -> None:
    captured_payload: dict[str, object] = {}

    class _MockLLMHandler(BaseHTTPRequestHandler):
        def do_POST(self) -> None:
            length = int(self.headers.get("Content-Length", "0"))
            raw = self.rfile.read(length).decode("utf-8")
            captured_payload.update(json.loads(raw))
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(
                json.dumps(
                    {"choices": [{"message": {"content": "<think>hidden</think>Hello from external CUDA LLM."}}]}
                ).encode("utf-8")
            )

        def log_message(self, format: str, *args: object) -> None:
            return

    server = HTTPServer(("127.0.0.1", 0), _MockLLMHandler)
    port = server.server_address[1]
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()

    try:
        monkeypatch.setenv("IMPRESSIONCORE_EXTERNAL_LLM", "1")
        monkeypatch.setenv("IMPRESSIONCORE_EXTERNAL_LLM_URL", f"http://127.0.0.1:{port}")
        monkeypatch.setenv("HTTP_PROXY", "http://127.0.0.1:1")

        triad = UnifiedBrainTriad()
        status = triad.get_model_status()
        assert status["llm_loaded"] is True
        assert status["model_kind"] == "external_local_llm"
        assert triad.left is None

        out = triad.generate("Hello avatar", history=[{"role": "user", "content": "Hi"}])
        assert out["response"] == "Hello from external CUDA LLM."
        assert out["status"] == "TRIAD_COMPLETE"
        assert captured_payload["chat_template_kwargs"] == {"enable_thinking": False}
    finally:
        server.shutdown()
        server.server_close()


def test_vector_memory_defaults_embedding_device_to_cpu(monkeypatch, tmp_path) -> None:
    recorded_devices: list[str] = []

    class _FakeSentenceTransformer:
        def __init__(self, model_name: str, device: str = "cuda") -> None:
            recorded_devices.append(device)

    fake_mod = ModuleType("sentence_transformers")
    fake_mod.SentenceTransformer = _FakeSentenceTransformer  # type: ignore[attr-defined]
    monkeypatch.setitem(sys.modules, "sentence_transformers", fake_mod)
    monkeypatch.delenv("IMPRESSIONCORE_EMBEDDING_DEVICE", raising=False)

    from src.orchestrator.vector_connector import VectorMemoryConnector

    conn = VectorMemoryConnector(db_path=str(tmp_path / "vec_db"))
    assert conn.has_transformers is True
    assert recorded_devices == ["cpu"]
