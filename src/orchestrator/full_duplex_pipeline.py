"""Full-Duplex Voice Orchestrator (Silero VAD + STT + Streaming LLM + TTS/Visemes)."""

from __future__ import annotations

import asyncio
import collections
import contextlib
import importlib.util
import logging
import os
import time
from collections.abc import Awaitable, Callable
from typing import Any

from agent0core.core.llm_backend import LlamaCppBackend, OllamaBackend, get_backend
from src.intelligence.streaming_text import SentenceChunker
from src.intelligence.stt_service import STTService
from src.intelligence.tts_service import TTSService
from src.intelligence.vad_engine import StreamingVADDetector

logger = logging.getLogger("ImpressionCore.FullDuplex")


def is_aiortc_available() -> bool:
    return importlib.util.find_spec("aiortc") is not None


class FullDuplexSession:
    """Manages one bidirectional streaming voice session with instant barge-in."""

    def __init__(
        self,
        send_event: Callable[[dict[str, Any]], Awaitable[None]],
        *,
        llm_backend: Any | None = None,
        stt_service: Any | None = None,
        tts_service: Any | None = None,
        vad_detector: StreamingVADDetector | None = None,
        avatar_controller: Any | None = None,
        system_prompt: str = "You are ImpressionCore, a helpful, concise living avatar assistant.",
        no_think: bool = True,
        allow_pyttsx3: bool = True,
    ) -> None:
        self.send_event = send_event
        self.llm_backend = llm_backend
        self.stt_service = stt_service
        self.tts_service = tts_service or TTSService()
        self.vad = vad_detector or StreamingVADDetector()
        self.avatar_controller = avatar_controller
        self.system_prompt = system_prompt
        self.no_think = no_think
        self.allow_pyttsx3 = allow_pyttsx3

        self.state: str = "IDLE"  # IDLE | LISTENING | THINKING | SPEAKING
        self.history: collections.deque[dict[str, str]] = collections.deque(maxlen=20)
        self._turn_counter = 0
        self._active_turn_id: int | None = None
        self._turn_task: asyncio.Task[None] | None = None
        self._viseme_task: asyncio.Task[None] | None = None
        self._cancel_event = asyncio.Event()

    def _resolve_llm_backend(self) -> Any:
        if self.llm_backend is not None:
            return self.llm_backend
        llama = LlamaCppBackend()
        if llama.is_available():
            self.llm_backend = llama
            return self.llm_backend

        explicit_model = os.environ.get("IMPRESSIONCORE_DUPLEX_MODEL", "").strip()
        probe = OllamaBackend(model=explicit_model or "qwen3:1.7b")
        if probe.is_available():
            if not explicit_model:
                installed = probe.list_models()
                preferred_order = (
                    "qwen3:1.7b",
                    "qwen2.5:3b",
                    "llama3.2:3b",
                    "driaforall/tiny-agent-a:1.5b",
                    "gemma3:1b",
                    "qwen3-vl:2b",
                )
                chosen = next((m for m in preferred_order if m in installed), None)
                if chosen is None:
                    chosen = next((m for m in installed if "embedding" not in m.lower()), None)
                if chosen:
                    probe.model = chosen
            self.llm_backend = probe
            return self.llm_backend
        self.llm_backend = get_backend("triad")
        return self.llm_backend

    def _resolve_stt_service(self) -> Any | None:
        if self.stt_service is not None:
            return self.stt_service
        self.stt_service = STTService(model_size="tiny.en", device="cpu", compute_type="int8")
        return self.stt_service

    async def _stop_viseme_mirror(self) -> None:
        if self._viseme_task is not None and not self._viseme_task.done():
            self._viseme_task.cancel()
            with contextlib.suppress(asyncio.CancelledError, Exception):
                await self._viseme_task
        self._viseme_task = None
        if self.avatar_controller is not None:
            with contextlib.suppress(Exception):
                self.avatar_controller.set_speaking(False)

    async def _schedule_viseme_mirror(
        self,
        visemes: list[dict[str, Any]],
        cancel_event: asyncio.Event,
    ) -> None:
        if self.avatar_controller is None or not visemes:
            return
        if self._viseme_task is not None and not self._viseme_task.done():
            self._viseme_task.cancel()
            with contextlib.suppress(asyncio.CancelledError, Exception):
                await self._viseme_task

        # Apply the first active viseme immediately so frame-0 / fast turns reflect speech.
        first = next((v for v in visemes if str(v.get("viseme", "sil")) != "sil"), visemes[0])
        with contextlib.suppress(Exception):
            self.avatar_controller.ingest_viseme(
                str(first.get("viseme", "AA")),
                float(first.get("weight", 0.85)),
                speaking=True,
            )

        async def _drive_timeline() -> None:
            prev_ms = float(first.get("start_ms", 0.0))
            try:
                for frame in visemes[1:]:
                    if cancel_event.is_set():
                        return
                    start_ms = float(frame.get("start_ms", prev_ms))
                    delta_s = max(0.0, (start_ms - prev_ms) / 1000.0)
                    prev_ms = start_ms
                    if delta_s > 0.0:
                        await asyncio.sleep(delta_s)
                    if cancel_event.is_set():
                        return
                    vis = str(frame.get("viseme", "sil"))
                    weight = float(frame.get("weight", 0.0))
                    self.avatar_controller.ingest_viseme(vis, weight, speaking=(vis != "sil"))
                last_end = float(visemes[-1].get("end_ms", prev_ms))
                tail_s = max(0.0, (last_end - prev_ms) / 1000.0)
                if tail_s > 0.0:
                    await asyncio.sleep(tail_s)
                if not cancel_event.is_set():
                    self.avatar_controller.set_speaking(False)
            except asyncio.CancelledError:
                raise
            except Exception:
                pass

        self._viseme_task = asyncio.create_task(_drive_timeline())

    async def interrupt(self, reason: str = "barge_in") -> bool:
        """Cancel any active LLM/TTS generation immediately."""
        had_active = self._turn_task is not None and not self._turn_task.done()
        cancelled_id = self._active_turn_id
        self._cancel_event.set()
        await self._stop_viseme_mirror()
        if self._turn_task is not None and not self._turn_task.done():
            self._turn_task.cancel()
            with contextlib.suppress(asyncio.CancelledError, Exception):
                await self._turn_task
        self._turn_task = None
        self._active_turn_id = None
        self.state = "IDLE"
        if had_active or cancelled_id is not None:
            await self.send_event(
                {
                    "type": "barge_in",
                    "cancelled_turn_id": cancelled_id,
                    "reason": reason,
                    "ts": time.time(),
                }
            )
        return had_active

    async def handle_pcm16_frame(self, pcm16_bytes: bytes) -> None:
        """Process incoming 16 kHz mono PCM16 bytes through neural VAD."""
        events = self.vad.process_pcm16(pcm16_bytes)
        for ev in events:
            if ev.kind == "speech_onset":
                if self.state in {"THINKING", "SPEAKING"} or (
                    self._turn_task is not None and not self._turn_task.done()
                ):
                    await self.interrupt(reason="vad_barge_in")
                self.state = "LISTENING"
                await self.send_event(
                    {
                        "type": "vad_state",
                        "state": "speech_onset",
                        "speech_prob": round(ev.speech_prob, 3),
                        "backend": ev.backend,
                    }
                )
            elif ev.kind == "utterance_complete":
                await self.send_event(
                    {
                        "type": "vad_state",
                        "state": "utterance_complete",
                        "duration_ms": round(ev.duration_ms, 2),
                        "backend": ev.backend,
                    }
                )
                await self._launch_turn(audio_pcm16=ev.pcm16)

    async def handle_control_message(self, payload: dict[str, Any]) -> None:
        """Handle JSON control frames (`text_turn`, `interrupt`, `config`, `webrtc_offer`, `ping`)."""
        msg_type = (payload.get("type") or "").strip().lower()

        if msg_type == "ping":
            await self.send_event({"type": "pong", "ts": time.time(), "state": self.state})
            return

        if msg_type == "interrupt":
            await self.interrupt(reason=str(payload.get("reason") or "client_interrupt"))
            return

        if msg_type == "config":
            if "system_prompt" in payload and isinstance(payload["system_prompt"], str):
                self.system_prompt = payload["system_prompt"]
            if "no_think" in payload:
                self.no_think = bool(payload["no_think"])
            if "backend" in payload and isinstance(payload["backend"], str):
                backend_name = payload["backend"].strip()
                kwargs: dict[str, Any] = {}
                if payload.get("model"):
                    kwargs["model"] = str(payload["model"])
                if payload.get("port") and backend_name.lower() == "llama_cpp":
                    kwargs["port"] = int(payload["port"])
                self.llm_backend = get_backend(backend_name, **kwargs)
            await self.send_event(
                {
                    "type": "config_ack",
                    "state": self.state,
                    "no_think": self.no_think,
                    "vad_backend": self.vad.vad.backend_name,
                    "tts_backend": self.tts_service.active_backend_name(),
                }
            )
            return

        if msg_type == "webrtc_offer":
            await self.send_event(
                {
                    "type": "webrtc_fallback",
                    "aiortc_available": is_aiortc_available(),
                    "transport": "websocket_pcm16_aec",
                    "detail": (
                        "Using browser WebRTC AEC/NS/AGC + low-latency binary PCM16 WebSocket transport."
                        if not is_aiortc_available()
                        else "aiortc available for upgraded RTP transport."
                    ),
                }
            )
            return

        if msg_type == "text_turn":
            text = str(payload.get("text") or "").strip()
            if not text:
                await self.send_event({"type": "error", "detail": "text_turn requires non-empty text"})
                return
            if self.state in {"THINKING", "SPEAKING"} or (
                self._turn_task is not None and not self._turn_task.done()
            ):
                await self.interrupt(reason="new_text_turn")
            await self._launch_turn(text=text)
            return

        await self.send_event({"type": "error", "detail": f"Unknown control message type: {msg_type}"})

    async def _launch_turn(
        self,
        *,
        text: str | None = None,
        audio_pcm16: bytes | None = None,
    ) -> None:
        if self._turn_task is not None and not self._turn_task.done():
            await self.interrupt(reason="preempted")

        self._turn_counter += 1
        turn_id = self._turn_counter
        self._active_turn_id = turn_id
        self._cancel_event = asyncio.Event()
        self._turn_task = asyncio.create_task(
            self._run_turn(turn_id=turn_id, text=text, audio_pcm16=audio_pcm16, cancel_event=self._cancel_event)
        )

    async def _run_turn(
        self,
        *,
        turn_id: int,
        text: str | None,
        audio_pcm16: bytes | None,
        cancel_event: asyncio.Event,
    ) -> None:
        turn_t0 = time.perf_counter()
        stt_ms = 0.0
        llm_ttft_ms: float | None = None
        tts_first_chunk_ms: float | None = None
        chunks_sent = 0
        collected: list[str] = []
        cancelled = False

        try:
            user_text = (text or "").strip()
            if audio_pcm16 is not None:
                self.state = "THINKING"
                stt = self._resolve_stt_service()
                if stt is None:
                    await self.send_event({"type": "error", "turn_id": turn_id, "detail": "STT unavailable"})
                    self.state = "IDLE"
                    return
                stt_result = await asyncio.to_thread(stt.transcribe_pcm16, audio_pcm16)
                stt_ms = float(stt_result.get("latency_ms", 0.0))
                user_text = str(stt_result.get("text") or "").strip()
                await self.send_event(
                    {
                        "type": "transcript",
                        "turn_id": turn_id,
                        "text": user_text,
                        "latency_ms": stt_ms,
                    }
                )
                if cancel_event.is_set():
                    cancelled = True
                    return
                if not user_text:
                    self.state = "IDLE"
                    return

            self.state = "THINKING"
            backend = self._resolve_llm_backend()
            chunker = SentenceChunker()
            llm_t0 = time.perf_counter()

            async def _emit_clause(clause: str) -> None:
                nonlocal chunks_sent, tts_first_chunk_ms
                if cancel_event.is_set() or not clause.strip():
                    return
                tts_t0 = time.perf_counter()
                tts_res = await asyncio.to_thread(
                    self.tts_service.synthesize_chunk,
                    clause,
                    "neutral",
                    allow_pyttsx3=self.allow_pyttsx3,
                )
                if cancel_event.is_set():
                    return
                if tts_first_chunk_ms is None:
                    tts_first_chunk_ms = (time.perf_counter() - tts_t0) * 1000.0
                self.state = "SPEAKING"
                chunks_sent += 1
                await self._schedule_viseme_mirror(tts_res.get("visemes") or [], cancel_event)
                await self.send_event(
                    {
                        "type": "audio_chunk",
                        "turn_id": turn_id,
                        "seq": chunks_sent,
                        "text": clause,
                        "audio_b64": tts_res["audio_b64"],
                        "sample_rate": tts_res["sample_rate"],
                        "duration_ms": tts_res["duration_ms"],
                        "visemes": tts_res["visemes"],
                        "backend": tts_res["backend"],
                    }
                )

            async for delta in backend.generate_stream(
                user_text,
                system_prompt=self.system_prompt,
                history=list(self.history),
                cancel_event=cancel_event,
                no_think=self.no_think,
            ):
                if cancel_event.is_set():
                    cancelled = True
                    break
                if not delta:
                    continue
                if llm_ttft_ms is None:
                    llm_ttft_ms = (time.perf_counter() - llm_t0) * 1000.0
                collected.append(delta)
                await self.send_event({"type": "token", "turn_id": turn_id, "delta": delta})
                for clause in chunker.feed(delta):
                    await _emit_clause(clause)
                    if cancel_event.is_set():
                        cancelled = True
                        break
                if cancelled:
                    break

            if not cancelled and not cancel_event.is_set():
                tail = chunker.flush()
                if tail:
                    await _emit_clause(tail)

            full_text = "".join(collected).strip()
            if full_text and not cancelled and not cancel_event.is_set():
                self.history.append({"role": "user", "content": user_text})
                self.history.append({"role": "assistant", "content": full_text})

            total_first_audio_ms = None
            if llm_ttft_ms is not None or tts_first_chunk_ms is not None:
                total_first_audio_ms = round(
                    stt_ms + (llm_ttft_ms or 0.0) + (tts_first_chunk_ms or 0.0), 2
                )

            await self.send_event(
                {
                    "type": "turn_complete",
                    "turn_id": turn_id,
                    "text": full_text,
                    "cancelled": bool(cancelled or cancel_event.is_set()),
                    "metrics": {
                        "stt_ms": round(stt_ms, 2),
                        "llm_ttft_ms": round(llm_ttft_ms, 2) if llm_ttft_ms is not None else None,
                        "tts_first_chunk_ms": round(tts_first_chunk_ms, 2) if tts_first_chunk_ms is not None else None,
                        "total_first_audio_ms": total_first_audio_ms,
                        "turn_total_ms": round((time.perf_counter() - turn_t0) * 1000.0, 2),
                        "chunks_sent": chunks_sent,
                    },
                }
            )
        except asyncio.CancelledError:
            cancelled = True
            raise
        except Exception as exc:
            logger.exception("Full-duplex turn %s failed: %s", turn_id, exc)
            with contextlib.suppress(Exception):
                await self.send_event({"type": "error", "turn_id": turn_id, "detail": str(exc)})
        finally:
            if self._active_turn_id == turn_id:
                self._active_turn_id = None
                self.state = "IDLE"

    async def close(self) -> None:
        self._cancel_event.set()
        await self._stop_viseme_mirror()
        if self._turn_task is not None and not self._turn_task.done():
            self._turn_task.cancel()
            with contextlib.suppress(asyncio.CancelledError, Exception):
                await self._turn_task
        self._turn_task = None
        self._active_turn_id = None
        self.state = "IDLE"
