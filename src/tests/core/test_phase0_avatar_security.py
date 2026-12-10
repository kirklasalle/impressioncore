"""Phase 0 regression tests for Full-Duplex Avatar security, Law 8, and stability hardening.

Covers:
- SEC-01: NexusInterpreter sandboxing, SAFE_LLM_NEXUS_COMMANDS, and Path.is_relative_to traversal guard
- SEC-02: triad_api /audio static mount isolation and upload size/header validation
- SEC-03: agent0core/api.py auth + asyncio import, LlamaCppSupervisor path traversal, Flask Builder fail-closed, HCEP WS auth
- SEC-04: FaceIdentityManager JSON-only storage (refusing .pkl) and B3NativeInference weights_only=True default
- SEC-05 & CRIT-05: orbcloud_audio float32 RMS (no int16 overflow), no Google fallback, no implicit local-dir trust_remote_code
- NOV-03: HCEP Law 8 neutrality (no CognitiveState.DECEPTIVE) and bounded HCEPSession readings
- ARCH-01 & ARCH-02: UnifiedBrainTriad visual HCEP preservation + GENERATE-IMAGE execution, MCPBridge KeyError fix, .mcp paths
"""

import asyncio
import contextlib
import json
import sys
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import MagicMock, patch

import numpy as np
import pytest
import torch
from fastapi import HTTPException
from fastapi.routing import Mount
from fastapi.testclient import TestClient
from torch import nn

from agent0core.core.llama_cpp_supervisor import LlamaCppSupervisor
from agent0core.core.tools.mcp_bridge import MCPBridge
from src.dev_tools.tools.hcep_avatar_server import HCEPAvatarServer
from src.inference.b3_native_inference import B3NativeInference
from src.interfaces.routes.audio import MAX_AUDIO_UPLOAD_BYTES, _read_validated_audio_upload
from src.orchestrator.avatar_engine import AvatarEngine
from src.orchestrator.nexus_interpreter import NexusInterpreter
from src.orchestrator.orbcloud_audio import OrbCloudAudio, compute_pcm16_rms
from src.orchestrator.unified_triad import SAFE_LLM_NEXUS_COMMANDS, UnifiedBrainTriad
from src.vision.face_identity import FaceIdentityManager
from src.vision.hcep import CognitiveState, EmotionalValence, GazeRegion, HCEPAnalyzer, HCEPSession


def test_sec01_nexus_sandbox_blocks_file_ops_and_prefix_traversal(tmp_path):
    """SEC-01: NexusInterpreter blocks FILE-READ/FILE-WRITE by default and rejects prefix-escape paths."""
    interp = NexusInterpreter()

    read_res = interp.execute('(FILE-READ ".env")')
    write_res = interp.execute('(FILE-WRITE "pwn.py" "import os")')
    assert "disabled" in read_res.lower()
    assert "disabled" in write_res.lower()

    # Even with file ops explicitly enabled for trusted internal callers, sibling prefix escapes fail
    assert interp._get_safe_path("../impressioncore_evil/pwn.py") is None
    assert interp._get_safe_path("/etc/passwd") is None
    assert interp._get_safe_path("logs/ok.txt") is not None

    # LLM command allowlist denies FILE-WRITE even if someone passes allow_file_ops=True
    denied = interp.execute(
        '(FILE-WRITE "pwn.py" "x")',
        allowed_functions=SAFE_LLM_NEXUS_COMMANDS,
        allow_file_ops=True,
    )
    assert 'DENIED "FILE-WRITE"' in denied
    assert interp.execute('(LOG "ok")', allowed_functions=SAFE_LLM_NEXUS_COMMANDS) == "ok"


def test_sec02_triad_audio_mount_not_logs_and_upload_validation():
    """SEC-02: /audio mount points to static/audio_cache (not logs) and uploads enforce size/magic checks."""
    orig_stdout, orig_stderr = sys.stdout, sys.stderr
    try:
        from src.interfaces import triad_api

        audio_mounts = [r for r in triad_api.app.routes if isinstance(r, Mount) and r.path == "/audio"]
        assert len(audio_mounts) == 1
        mount_dir = Path(audio_mounts[0].app.directory).resolve()
        assert mount_dir.name == "audio_cache"
        assert mount_dir.parent.name == "static"
    finally:
        sys.stdout = orig_stdout
        sys.stderr = orig_stderr

    class FakeUpload:
        def __init__(self, payload: bytes):
            self._data = payload
            self._pos = 0

        async def read(self, size: int = -1) -> bytes:
            if self._pos >= len(self._data):
                return b""
            if size < 0:
                chunk = self._data[self._pos :]
                self._pos = len(self._data)
                return chunk
            chunk = self._data[self._pos : self._pos + size]
            self._pos += len(chunk)
            return chunk

    async def _checks():
        valid_webm = b"\x1a\x45\xdf\xa3" + b"\x00" * 32
        assert await _read_validated_audio_upload(FakeUpload(valid_webm)) == valid_webm

        with pytest.raises(HTTPException) as exc_bad:
            await _read_validated_audio_upload(FakeUpload(b"MZ_NOT_AUDIO"))
        assert exc_bad.value.status_code == 400

        with pytest.raises(HTTPException) as exc_big:
            await _read_validated_audio_upload(FakeUpload(b"RIFF" + b"x" * MAX_AUDIO_UPLOAD_BYTES))
        assert exc_big.value.status_code == 413

    asyncio.run(_checks())


def test_sec03_agent0_auth_supervisor_traversal_and_builder_fail_closed(tmp_path, monkeypatch):
    """SEC-03: agent0core/api.py enforces API key, supervisor blocks traversal, Builder fails closed."""
    from agent0core import api as agent0_api

    assert hasattr(agent0_api, "asyncio")
    monkeypatch.setenv("IMPRESSIONCORE_API_KEY", "agent0-secret-key")
    app = agent0_api.create_app()
    with TestClient(app) as client:
        unauth = client.get("/api/guardian/status", headers={"Origin": "http://localhost:5173"})
        assert unauth.status_code == 401
        assert unauth.headers.get("access-control-allow-origin") == "http://localhost:5173"

        auth = client.get("/api/guardian/status", headers={"X-API-Key": "agent0-secret-key"})
        assert auth.status_code == 200

    # LlamaCppSupervisor traversal guard
    models_dir = tmp_path / "models"
    models_dir.mkdir()
    outside = tmp_path / "secret.gguf"
    outside.write_bytes(b"GGUF")
    sup = LlamaCppSupervisor(models_dir=str(models_dir))
    assert sup.get_model_path("../secret") is None
    assert sup.get_model_path("sub/model") is None
    with pytest.raises(ValueError, match="outside allowed models directory"):
        asyncio.run(sup.load_model(str(outside), "secret"))

    # HCEP WebSocket rejects unauthorized connections (while IMPRESSIONCORE_API_KEY is set)
    ws_server = HCEPAvatarServer()
    fake_ws = SimpleNamespace(request=SimpleNamespace(headers={"origin": "https://evil.example"}))
    assert ws_server._is_authorized(fake_ws) is False
    fake_ws_good = SimpleNamespace(
        request=SimpleNamespace(headers={"origin": "http://localhost:5173", "x-api-key": "agent0-secret-key"})
    )
    assert ws_server._is_authorized(fake_ws_good) is True

    # Flask Builder fails closed even when IMPRESSIONCORE_API_KEY is unset
    monkeypatch.delenv("IMPRESSIONCORE_API_KEY", raising=False)
    monkeypatch.setattr("src.core.config.data_paths.enforce_data_drive", lambda: True)
    with patch("src.interfaces.web.server.PIPELINE_AVAILABLE", False):
        from src.interfaces.web.server import create_app as create_builder_app

        builder_app = create_builder_app()
    builder_app.config["TESTING"] = True
    b_client = builder_app.test_client()
    assert b_client.get("/api/v1/builder/model/presets").status_code == 401
    assert ws_server._is_authorized(fake_ws_good) is False


def test_sec04_face_identity_json_no_pickle_and_b3_weights_only(tmp_path):
    """SEC-04: FaceIdentityManager uses JSON only and refuses .pkl; B3NativeInference enforces weights_only=True."""
    pkl_path = tmp_path / "legacy.pkl"
    pkl_path.write_bytes(b"\x80\x04\x95")
    with patch("builtins.open", wraps=open) as mock_open:
        mgr_pkl = FaceIdentityManager(str(pkl_path))
        assert mgr_pkl.identities == []
        assert not any(call.args[0] == str(pkl_path) for call in mock_open.call_args_list)

    json_path = tmp_path / "faces.json"
    mgr = FaceIdentityManager(str(json_path))
    emb = np.linspace(0.0, 1.0, 128, dtype=np.float32)
    assert mgr.register_face("Kirk", emb) is True
    mgr_reloaded = FaceIdentityManager(str(json_path))
    assert "Kirk" in mgr_reloaded.list_identities()

    # Non-tensor pickled object must fail closed under default weights_only=True
    bad_ckpt = tmp_path / "bad.pt"
    cfg_path = tmp_path / "cfg.json"
    cfg_path.write_text(
        json.dumps(
            {
                "embed_dim": 16,
                "num_heads": 2,
                "num_layers": 1,
                "vocab_size": 32,
                "num_experts": 2,
                "expert_dim": 16,
                "experts_per_token": 1,
                "use_mhc": False,
                "use_gradient_checkpointing": False,
            }
        ),
        encoding="utf-8",
    )

    class EvilPayload:
        def __reduce__(self):
            return (eval, ("1+1",))

    torch.save({"model_state_dict": EvilPayload()}, bad_ckpt)
    engine = B3NativeInference(checkpoint_path=str(bad_ckpt), config_path=str(cfg_path), device="cpu")
    assert engine.load() is False


def test_sec05_crit05_orbcloud_audio_rms_no_overflow_and_no_google(tmp_path, monkeypatch):
    """SEC-05 & CRIT-05: compute_pcm16_rms avoids int16 overflow, OrbCloudAudio skips Google, local dirs don't auto-trust."""
    speech = np.linspace(-0.5, 0.5, 1024, dtype=np.float32)
    rms = compute_pcm16_rms(speech)
    assert rms > 9000.0

    from src.orchestrator import orbcloud_audio as orbcloud_audio_mod

    monkeypatch.setattr(
        orbcloud_audio_mod,
        "sr",
        SimpleNamespace(AudioFile=contextlib.nullcontext, Recognizer=MagicMock),
    )
    audio = OrbCloudAudio()
    audio.recognizer = MagicMock()
    audio.recognizer.recognize_whisper.side_effect = RuntimeError("whisper missing")
    audio.recognizer.recognize_google.side_effect = AssertionError("must never exfiltrate audio to Google")

    # Feed synthetic PCM bytes; should fail closed locally without invoking recognize_google
    pcm = (speech * 32767.0).astype(np.int16)
    audio._process_audio_data(pcm, callback=None)
    audio.recognizer.recognize_google.assert_not_called()

    monkeypatch.delenv("IMPRESSIONCORE_TRUST_REMOTE_CODE", raising=False)
    assert UnifiedBrainTriad._resolve_trust_remote_code({}, str(tmp_path)) is False
    assert UnifiedBrainTriad._resolve_trust_remote_code({"trust_remote_code": True}, str(tmp_path)) is True
    assert UnifiedBrainTriad._resolve_trust_remote_code({}, "OpenGVLab/InternVL2-1B") is True


def test_nov03_hcep_law8_compliance_and_bounded_session():
    """NOV-03 & ARCH-04: HCEP omits CognitiveState.DECEPTIVE (Law 8) and bounds session history."""
    assert not hasattr(CognitiveState, "DECEPTIVE")
    analyzer = HCEPAnalyzer()
    reading = analyzer.analyze("Kirk", pitch=-15.0, yaw=20.0, roll=0.0)
    assert reading.gaze_region == GazeRegion.LOWER_RIGHT
    assert reading.cognitive_state == CognitiveState.REFLECTIVE
    assert reading.emotional_valence == EmotionalValence.NEUTRAL

    session = HCEPSession(identity="Kirk", start_time=0.0)
    for _ in range(2000):
        session.readings.append(reading)
    assert len(session.readings) == 1800

    avatar = AvatarEngine()
    for i in range(1200):
        avatar.update_from_vision({"status": "TRACKING", "pos": [0.0, 0.0, float(i)]})
    assert len(avatar.history) == 1000


def test_arch02_mcp_bridge_and_settings_paths():
    """ARCH-02: MCPBridge resolves monorepo keys, handles errors cleanly, and .mcp/mcp-settings.json paths exist."""
    bridge = MCPBridge()
    listing = asyncio.run(bridge._list_servers())
    server_names = {s["name"] for s in listing["servers"]}
    assert {"goliath", "ids", "eds", "ipa", "vrgc", "dpa", "web-search", "loc"}.issubset(server_names)

    info = asyncio.run(bridge._server_info("impressioncore-goliath"))
    assert info["name"] == "goliath"
    assert info["script_exists"] is True

    unknown_res = asyncio.run(bridge._call_server("nonexistent-server", "ping", {}))
    assert "Unknown server" in unknown_res["error"]

    settings = json.loads(Path("d:/Projects/impressioncore/.mcp/mcp-settings.json").read_text(encoding="utf-8"))
    for name, cfg in settings["mcpServers"].items():
        script = Path(cfg["args"][0])
        assert script.exists(), f"Missing MCP script for {name}: {script}"


def test_arch01_triad_preserves_hcep_and_executes_generate_image():
    """ARCH-01: Visual turns keep current_hcep_prompt and unified queue executes GENERATE-IMAGE."""
    triad = UnifiedBrainTriad.__new__(UnifiedBrainTriad)
    nn.Module.__init__(triad)
    triad.config = {"model_id": "test/local"}
    triad.device = torch.device("cpu")
    triad.simultaneous_load = True
    triad.loading_phase = "READY"
    triad.vision_active = False
    triad.vision = SimpleNamespace(
        active_cam_id=0,
        active_cam_id2=None,
        triangulate_position=lambda: {
            "pos": [0.0, 0.0, 1.0],
            "hcep": {"user_gaze": "CENTER", "gaze_target_type": "FACE", "smile_score": 0.8, "user_attention": 0.9},
        },
        get_buffer_summary=lambda: None,
    )
    triad.avatar = AvatarEngine()
    triad.nexus = NexusInterpreter()
    triad.imager = MagicMock()
    triad.imager.generate.return_value = "/static/generated/test.png"
    triad.swarm = SimpleNamespace(get_context_tags=lambda: [])

    captured_prompts: list[str] = []

    class DummyProcessor:
        def __call__(self, text, images=None, return_tensors="pt"):
            captured_prompts.append(text)
            return {"input_ids": torch.tensor([[1, 2]])}

    class DummyTokenizer:
        pad_token_id = 0

        def decode(self, ids, skip_special_tokens=False):
            return '<|im_start|>assistant\n(SET-TEMP "left" 0.2) (GENERATE-IMAGE "living avatar") Ready.'

    class DummyModel(nn.Linear):
        def generate(self, **kwargs):
            return torch.tensor([[1, 2, 3, 4]])

    triad.processor = DummyProcessor()
    triad.tokenizer = DummyTokenizer()
    triad.left = triad.right = triad.colossus = DummyModel(2, 2)

    triad.nexus.execute = MagicMock(wraps=triad.nexus.execute)
    result = triad.generate(
        "Hello",
        sensory_data={"vision_frames": {0: np.zeros((8, 8, 3), dtype=np.uint8)}},
    )

    assert result["generated_image_url"] == "/static/generated/test.png"
    triad.imager.generate.assert_called_with("living avatar", {})
    assert any("Sensory Context: Gaze=CENTER" in p and "You have visual perception" in p for p in captured_prompts)
