"""Phase 1 regression tests: Full-Duplex Voice Pipeline, Streaming LLMs, and Async MCP Stdio Client."""

from __future__ import annotations

import asyncio
import json
import sys
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

import numpy as np
import pytest
from fastapi.testclient import TestClient
from starlette.websockets import WebSocketDisconnect

from agent0core.core.llama_cpp_supervisor import LlamaCppSupervisor, LlamaModelSlot
from agent0core.core.llm_backend import LlamaCppBackend, OllamaBackend
from agent0core.core.tools.mcp_bridge import MCPBridge
from src.intelligence.streaming_text import SentenceChunker, ThinkingTagFilter
from src.intelligence.stt_service import STTService
from src.intelligence.tts_service import TTSService, estimate_viseme_timeline
from src.intelligence.vad_engine import SileroVADBackend, StreamingVADDetector
from src.orchestrator.full_duplex_pipeline import FullDuplexSession

_DUMMY_MCP_SERVER = '''import json, sys
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    req_id = msg.get("id")
    method = msg.get("method")
    if req_id is None:
        continue
    if method == "initialize":
        resp = {
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": "2024-11-05",
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "dummy-mcp", "version": "1.0"},
            },
        }
    elif method == "tools/list":
        resp = {
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"tools": [{"name": "echo", "description": "Echo tool"}]},
        }
    elif method == "tools/call":
        args = msg.get("params", {}).get("arguments", {})
        resp = {
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "content": [{"type": "text", "text": f"echo:{args.get('msg', '')}"}],
                "isError": False,
            },
        }
    else:
        resp = {"jsonrpc": "2.0", "id": req_id, "error": {"code": -32601, "message": "Method not found"}}
    sys.stdout.write(json.dumps(resp) + "\\n")
    sys.stdout.flush()
'''


def test_mcp_bridge_real_jsonrpc_stdio_lifecycle(tmp_path):
    """MCPBridge performs real JSON-RPC 2.0 initialize, tools/list, tools/call, status, and close."""
    server_script = tmp_path / "dummy_mcp.py"
    server_script.write_text(_DUMMY_MCP_SERVER, encoding="utf-8")
    cfg_path = tmp_path / "mcp.json"
    cfg_path.write_text(
        json.dumps(
            {
                "mcpServers": {
                    "dummy": {
                        "command": sys.executable,
                        "args": [str(server_script)],
                        "cwd": str(tmp_path),
                    }
                }
            }
        ),
        encoding="utf-8",
    )

    # Default allow_external_scripts=False blocks scripts outside .mcp/
    confined_bridge = MCPBridge(config_path=cfg_path, allow_external_scripts=False)
    blocked = asyncio.run(confined_bridge.execute("list_tools", {"server": "dummy"}))
    assert blocked["status"] == "error"
    assert "outside allowed directory" in blocked["error"]

    async def _exercise():
        bridge = MCPBridge(config_path=cfg_path, allow_external_scripts=True)
        try:
            listed = await bridge.execute("list_tools", {"server": "dummy", "timeout": 10.0})
            assert listed["status"] == "ok"
            assert listed["count"] == 1
            assert listed["tools"][0]["name"] == "echo"

            called = await bridge.execute(
                "call",
                {"server": "dummy", "method": "echo", "args": {"msg": "living-avatar"}, "timeout": 10.0},
            )
            assert called["status"] == "ok"
            assert called["text"] == "echo:living-avatar"

            status = await bridge.execute("server_status", {"server": "dummy"})
            assert status["running"] is True
            assert status["initialized"] is True
            assert isinstance(status["pid"], int)
        finally:
            await bridge.close_all()

        closed_status = await bridge.execute("server_status", {"server": "dummy"})
        assert closed_status["running"] is False

    asyncio.run(_exercise())


@pytest.mark.skipif(
    not Path(r"G:\Program Files\Python314\python.exe").exists(),
    reason="Python 3.14 MCP fleet interpreter not installed",
)
def test_mcp_bridge_live_monorepo_server_handshake():
    """Live JSON-RPC initialize + tools/list handshake against real .mcp/goliath/server.py."""
    async def _probe():
        bridge = MCPBridge()
        try:
            listed = await bridge.execute("list_tools", {"server": "goliath", "timeout": 15.0})
            assert listed["status"] == "ok"
            assert listed["count"] >= 1
            tool_names = {t["name"] for t in listed["tools"]}
            assert "goliath_get_swarm_state" in tool_names
        finally:
            await bridge.close_all()

    asyncio.run(_probe())


def test_streaming_text_thinking_filter_and_sentence_chunker():
    """ThinkingTagFilter strips split <think> tags; SentenceChunker emits speakable clauses early."""
    filt = ThinkingTagFilter(strip_thinking=True)
    deltas = ["<thi", "nk>internal", " reasoning\n</th", "ink>\nHello ", "world! Ready", " to help."]
    visible = "".join(filt.feed(d) for d in deltas) + filt.flush()
    assert visible == "Hello world! Ready to help."

    chunker = SentenceChunker()
    clauses = []
    for piece in ["Hello ", "world! ", "This is streaming ", "audio right now."]:
        clauses.extend(chunker.feed(piece))
    tail = chunker.flush()
    if tail:
        clauses.append(tail)
    assert clauses == ["Hello world!", "This is streaming audio right now."]


def _mock_aiohttp_streaming(lines: list[bytes], status: int = 200):
    class FakeContent:
        def __init__(self, items):
            self._items = items

        async def __aiter__(self):
            for item in self._items:
                yield item

    class FakeResp:
        def __init__(self):
            self.status = status
            self.content = FakeContent(lines)

        async def text(self):
            return ""

        async def __aenter__(self):
            return self

        async def __aexit__(self, *args):
            return False

    captured: dict = {}

    class FakeSession:
        async def __aenter__(self):
            return self

        async def __aexit__(self, *args):
            return False

        def post(self, url, json=None, timeout=None):
            captured["url"] = url
            captured["json"] = json
            return FakeResp()

    return FakeSession, captured


def test_llm_streaming_backends_and_supervisor_pascal_flags():
    """LlamaCppBackend & OllamaBackend stream tokens with think stripping and cancellation; supervisor sets sm_61 flags."""
    sse_lines = [
        b'data: {"choices":[{"delta":{"content":"<think>plan"}}]}\n',
        b'data: {"choices":[{"delta":{"content":"</think>Hi "}}]}\n',
        b'data: {"choices":[{"delta":{"content":"Kirk!"}}]}\n',
        b"data: [DONE]\n",
    ]
    fake_cls, captured = _mock_aiohttp_streaming(sse_lines)
    backend = LlamaCppBackend(port=8081)

    async def _collect_llama():
        with patch("aiohttp.ClientSession", fake_cls):
            return [c async for c in backend.generate_stream("Hello", system_prompt="sys", no_think=True)]

    chunks = asyncio.run(_collect_llama())
    assert "".join(chunks) == "Hi Kirk!"
    assert captured["json"]["stream"] is True
    assert captured["json"]["cache_prompt"] is True

    ndjson_lines = [
        b'{"message":{"content":"One "},"done":false}\n',
        b'{"message":{"content":"Two"},"done":false}\n',
        b'{"message":{"content":""},"done":true}\n',
    ]
    fake_cls_o, captured_o = _mock_aiohttp_streaming(ndjson_lines)
    ollama = OllamaBackend(model="qwen3:1.7b")

    async def _collect_ollama_cancelled():
        cancel = asyncio.Event()
        out = []
        with patch("aiohttp.ClientSession", fake_cls_o):
            async for c in ollama.generate_stream("Hi", cancel_event=cancel, no_think=True):
                out.append(c)
                cancel.set()
        return out

    cancelled_out = asyncio.run(_collect_ollama_cancelled())
    assert cancelled_out == ["One "]
    assert captured_o["json"]["think"] is False

    sup = LlamaCppSupervisor()
    slot = LlamaModelSlot(slot_id=0, port=8081)
    slot.model_path = "D:/models/qwen3-1.7b.gguf"
    slot.model_alias = "qwen3-1.7b"
    args = sup.build_launch_args(slot)
    assert "--host" in args and args[args.index("--host") + 1] == "127.0.0.1"
    assert "--jinja" in args
    assert args[args.index("--cache-type-k") + 1] == "q8_0"
    assert args[args.index("--cache-type-v") + 1] == "q8_0"
    assert "--flash-attn" not in args


def test_silero_vad_v6_streaming_and_state_machine():
    """SileroVADBackend loads silero_vad_v6.onnx on CPU; StreamingVADDetector emits onset + complete utterance."""
    real_vad = SileroVADBackend(use_neural=True)
    assert real_vad.backend_name == "silero_vad_v6"
    silence_frame = np.zeros(512, dtype=np.int16)
    assert real_vad.speech_probability(silence_frame) < 0.3

    class FakeVADBackend:
        backend_name = "mock_vad"

        def __init__(self, probs):
            self._probs = list(probs)
            self._idx = 0

        def reset(self):
            pass

        def speech_probability(self, frame_pcm16):
            val = self._probs[min(self._idx, len(self._probs) - 1)]
            self._idx += 1
            return val

    # 3 silence (1 kept in pre-roll) + 3 speech + 2 trailing silence => onset + utterance_complete
    fake_backend = FakeVADBackend([0.05, 0.05, 0.05, 0.9, 0.9, 0.9, 0.05, 0.05])
    detector = StreamingVADDetector(
        min_speech_frames=2,
        end_silence_frames=2,
        pre_roll_frames=2,
        vad_backend=fake_backend,
    )
    frame_bytes = np.ones(512, dtype=np.int16).tobytes()
    events = []
    for _ in range(8):
        events.extend(detector.process_pcm16(frame_bytes))

    kinds = [e.kind for e in events]
    assert "speech_onset" in kinds
    assert kinds[-1] == "utterance_complete"
    complete = events[-1]
    assert complete.duration_ms > 150.0
    assert len(complete.pcm16) == 7 * 512 * 2  # 2 pre-roll + 3 speech + 2 trailing silence


def test_tts_visemes_and_stt_pcm16(tmp_path):
    """TTSService produces valid WAV + monotonic visemes + Piper wiring; STTService handles PCM16 inputs cleanly."""
    visemes = estimate_viseme_timeline("Hello Kirk!", 400.0)
    assert len(visemes) >= 5
    assert visemes[0]["start_ms"] == 0.0
    assert visemes[-1]["end_ms"] == 400.0
    assert all(visemes[i]["end_ms"] <= visemes[i + 1]["start_ms"] + 1e-6 for i in range(len(visemes) - 1))

    tts = TTSService()
    tts.piper_bin = None
    tts.piper_model = ""
    tts.kokoro_model = ""
    res = tts.synthesize_chunk("Hello Kirk!", allow_pyttsx3=False)
    assert res["backend"] == "pcm_fallback"
    assert res["audio_bytes"][:4] == b"RIFF"
    assert res["duration_ms"] > 100.0

    # Verify Piper subprocess path builds shell=False argument list cleanly
    fake_model = tmp_path / "voice.onnx"
    fake_model.write_bytes(b"onnx")
    tts.piper_bin = "piper"
    tts.piper_model = str(fake_model)

    def _fake_piper_run(cmd, input=None, capture_output=None, timeout=None, shell=None, check=None):
        assert shell is False
        out_path = cmd[cmd.index("--output_file") + 1]
        Path(out_path).write_bytes(TTSService._synthesize_fallback_wav("Piper voice"))
        return SimpleNamespace(returncode=0, stderr=b"")

    with patch("src.intelligence.tts_service.subprocess.run", side_effect=_fake_piper_run):
        piper_res = tts.synthesize_chunk("Testing custom Piper voice.", allow_pyttsx3=False)
    assert piper_res["backend"] == "piper_onnx"
    assert piper_res["audio_bytes"][:4] == b"RIFF"

    stt = STTService.__new__(STTService)
    stt.logger = TTSService().logger
    stt.last_error = "not loaded"
    stt.model = SimpleNamespace(
        transcribe=lambda audio_f32, beam_size=1, vad_filter=False, language="en": (
            [SimpleNamespace(text="hello avatar")],
            SimpleNamespace(language="en"),
        )
    )
    pcm = (np.sin(np.linspace(0, 10, 1600)) * 5000).astype(np.int16).tobytes()
    stt_out = stt.transcribe_pcm16(pcm, sample_rate=16000, beam_size=1)
    assert stt_out["text"] == "hello avatar"
    assert stt_out["latency_ms"] >= 0.0


def test_full_duplex_session_barge_in_and_websocket(monkeypatch):
    """FullDuplexSession streams tokens+audio+visemes, cancels on barge-in, and honors WS auth."""
    class SlowDummyLLM:
        async def generate_stream(self, prompt, system_prompt="", history=None, *, cancel_event=None, **kwargs):
            for tok in ["Hello ", "Kirk! ", "This second ", "sentence should ", "cancel cleanly."]:
                if cancel_event is not None and cancel_event.is_set():
                    return
                yield tok
                await asyncio.sleep(0.03)

    events: list[dict] = []

    async def _run_barge_in():
        async def _capture(ev: dict):
            events.append(ev)

        tts = TTSService()
        tts.piper_bin = None
        tts.piper_model = ""
        session = FullDuplexSession(
            _capture,
            llm_backend=SlowDummyLLM(),
            tts_service=tts,
            allow_pyttsx3=False,
        )
        await session.handle_control_message({"type": "text_turn", "text": "Greet me"})
        await asyncio.sleep(0.07)
        interrupted = await session.interrupt(reason="vad_barge_in")
        assert interrupted is True
        await session.close()

    asyncio.run(_run_barge_in())
    ev_types = [e["type"] for e in events]
    assert "token" in ev_types
    assert "audio_chunk" in ev_types
    assert "barge_in" in ev_types

    # Test real FastAPI WebSocket route /v1/audio/duplex + status endpoint
    orig_stdout, orig_stderr = sys.stdout, sys.stderr
    try:
        from agent0core.config import default_config as agent_config
        from src.interfaces import triad_api

        monkeypatch.setattr(agent_config, "api_key", "duplex-secret-key")
        monkeypatch.setattr(triad_api, "initialize_runtime", lambda: None)
        monkeypatch.setattr(triad_api.api_state, "tts_service", TTSService())
        orig_synth = triad_api.api_state.tts_service.synthesize_chunk
        monkeypatch.setattr(
            triad_api.api_state.tts_service,
            "synthesize_chunk",
            lambda text, emotion="neutral", allow_pyttsx3=True: orig_synth(text, emotion, allow_pyttsx3=False),
        )

        with TestClient(triad_api.app) as client:
            status_resp = client.get("/v1/audio/duplex/status", headers={"X-API-Key": "duplex-secret-key"})
            assert status_resp.status_code == 200
            status_json = status_resp.json()
            assert status_json["status"] == "READY"
            assert status_json["vad_backend"] in {"silero_vad_v6", "webrtcvad", "rms_energy"}

            # Unauthorized WS must be closed with 4401
            with pytest.raises(WebSocketDisconnect) as ws_err:
                with client.websocket_connect("/v1/audio/duplex"):
                    pass
            assert ws_err.value.code == 4401

            with patch("src.orchestrator.full_duplex_pipeline.FullDuplexSession._resolve_llm_backend", return_value=SlowDummyLLM()):
                with client.websocket_connect("/v1/audio/duplex", headers={"X-API-Key": "duplex-secret-key"}) as ws:
                    ready = ws.receive_json()
                    assert ready["type"] == "session_ready"

                    ws.send_json({"type": "text_turn", "text": "Quick test"})
                    seen = []
                    for _ in range(30):
                        msg = ws.receive_json()
                        seen.append(msg)
                        if msg["type"] == "turn_complete":
                            break
                    seen_types = [m["type"] for m in seen]
                    assert "token" in seen_types
                    assert "audio_chunk" in seen_types
                    assert "turn_complete" in seen_types
                    audio_msg = next(m for m in seen if m["type"] == "audio_chunk")
                    assert len(audio_msg["visemes"]) >= 1
    finally:
        sys.stdout = orig_stdout
        sys.stderr = orig_stderr
