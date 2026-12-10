"""Neural CPU Voice Activity Detection (Silero VAD v6 ONNX + fallbacks)."""

from __future__ import annotations

import collections
import logging
import math
from dataclasses import dataclass
from typing import Literal

import numpy as np

logger = logging.getLogger("ImpressionCore.VAD")


@dataclass
class VADEvent:
    """Discrete streaming VAD transition or completed utterance."""

    kind: Literal["speech_onset", "speech_frame", "utterance_complete"]
    pcm16: bytes
    speech_prob: float
    duration_ms: float
    backend: str


class SileroVADBackend:
    """Stateful streaming wrapper around Silero VAD v6 ONNX on CPU (0 MiB VRAM)."""

    SAMPLE_RATE = 16000
    FRAME_SAMPLES = 512
    CONTEXT_SAMPLES = 64

    def __init__(self, use_neural: bool = True) -> None:
        self.backend_name = "rms_energy"
        self._model = None
        self._webrtc_vad = None
        self._h = np.zeros((1, 1, 128), dtype=np.float32)
        self._c = np.zeros((1, 1, 128), dtype=np.float32)
        self._context = np.zeros((1, self.CONTEXT_SAMPLES), dtype=np.float32)

        if use_neural:
            try:
                from faster_whisper.vad import get_vad_model

                self._model = get_vad_model()
                self.backend_name = "silero_vad_v6"
            except Exception as exc:
                logger.warning("Silero VAD v6 unavailable, checking fallbacks: %s", exc)
                self._model = None

        if self._model is None:
            try:
                import webrtcvad

                self._webrtc_vad = webrtcvad.Vad(2)
                self.backend_name = "webrtcvad"
            except Exception:
                self._webrtc_vad = None
                self.backend_name = "rms_energy"

    def reset(self) -> None:
        """Reset recurrent LSTM hidden state and 64-sample lookback context."""
        self._h.fill(0.0)
        self._c.fill(0.0)
        self._context.fill(0.0)

    def speech_probability(self, frame_pcm16: np.ndarray) -> float:
        """Compute speech probability in [0.0, 1.0] for one 512-sample int16 frame."""
        if frame_pcm16.size == 0:
            return 0.0

        samples = frame_pcm16.astype(np.float32) / 32768.0
        if samples.shape[0] < self.FRAME_SAMPLES:
            samples = np.pad(samples, (0, self.FRAME_SAMPLES - samples.shape[0]))
        elif samples.shape[0] > self.FRAME_SAMPLES:
            samples = samples[: self.FRAME_SAMPLES]

        if self._model is not None:
            frame_2d = samples.reshape(1, self.FRAME_SAMPLES)
            model_input = np.concatenate([self._context, frame_2d], axis=1).astype(np.float32)
            out, self._h, self._c = self._model.session.run(
                None,
                {"input": model_input, "h": self._h, "c": self._c},
            )
            self._context = frame_2d[:, -self.CONTEXT_SAMPLES :]
            return float(np.clip(np.asarray(out).reshape(-1)[0], 0.0, 1.0))

        if self._webrtc_vad is not None:
            # webrtcvad requires 10/20/30 ms @ 16 kHz -> use first 480 samples (30 ms)
            frame_30ms = frame_pcm16[:480]
            if frame_30ms.shape[0] < 480:
                frame_30ms = np.pad(frame_30ms, (0, 480 - frame_30ms.shape[0]))
            is_speech = self._webrtc_vad.is_speech(frame_30ms.astype(np.int16).tobytes(), self.SAMPLE_RATE)
            return 0.85 if is_speech else 0.05

        rms = math.sqrt(float(np.mean(samples * samples)))
        return float(min(1.0, rms / 0.04))


class StreamingVADDetector:
    """Streaming frame segmenter emitting rapid barge-in onsets and complete utterances."""

    def __init__(
        self,
        *,
        sample_rate: int = 16000,
        frame_samples: int = 512,
        speech_threshold: float = 0.5,
        min_speech_frames: int = 2,
        end_silence_frames: int = 12,
        pre_roll_frames: int = 6,
        max_utterance_seconds: float = 15.0,
        vad_backend: SileroVADBackend | None = None,
    ) -> None:
        self.sample_rate = sample_rate
        self.frame_samples = frame_samples
        self.frame_bytes = frame_samples * 2
        self.frame_duration_ms = (frame_samples / float(sample_rate)) * 1000.0
        self.speech_threshold = speech_threshold
        self.min_speech_frames = max(1, min_speech_frames)
        self.end_silence_frames = max(1, end_silence_frames)
        self.pre_roll_frames = max(0, pre_roll_frames)
        self.max_utterance_frames = max(
            1, int((max_utterance_seconds * sample_rate) / frame_samples)
        )
        self.vad = vad_backend or SileroVADBackend()

        self._byte_buffer = bytearray()
        self._pre_roll: collections.deque[bytes] = collections.deque(
            maxlen=self.pre_roll_frames + self.min_speech_frames
        )
        self._utterance_frames: list[bytes] = []
        self._in_speech = False
        self._speech_streak = 0
        self._silence_streak = 0
        self._onset_emitted = False

    def reset(self) -> None:
        self._byte_buffer.clear()
        self._pre_roll.clear()
        self._utterance_frames.clear()
        self._in_speech = False
        self._speech_streak = 0
        self._silence_streak = 0
        self._onset_emitted = False
        self.vad.reset()

    def process_pcm16(self, pcm16_bytes: bytes) -> list[VADEvent]:
        """Ingest arbitrary-length PCM16 LE bytes and emit discrete VAD events."""
        if not pcm16_bytes:
            return []

        self._byte_buffer.extend(pcm16_bytes)
        events: list[VADEvent] = []

        while len(self._byte_buffer) >= self.frame_bytes:
            raw_frame = bytes(self._byte_buffer[: self.frame_bytes])
            del self._byte_buffer[: self.frame_bytes]
            frame_np = np.frombuffer(raw_frame, dtype=np.int16)
            prob = self.vad.speech_probability(frame_np)
            is_voiced = prob >= self.speech_threshold

            if not self._in_speech:
                self._pre_roll.append(raw_frame)
                if is_voiced:
                    self._speech_streak += 1
                    if self._speech_streak >= self.min_speech_frames:
                        self._in_speech = True
                        self._silence_streak = 0
                        self._onset_emitted = True
                        self._utterance_frames = list(self._pre_roll)
                        self._pre_roll.clear()
                        events.append(
                            VADEvent(
                                kind="speech_onset",
                                pcm16=b"".join(self._utterance_frames),
                                speech_prob=prob,
                                duration_ms=len(self._utterance_frames) * self.frame_duration_ms,
                                backend=self.vad.backend_name,
                            )
                        )
                else:
                    self._speech_streak = 0
                continue

            # Actively inside speech segment
            self._utterance_frames.append(raw_frame)
            if is_voiced:
                self._silence_streak = 0
                events.append(
                    VADEvent(
                        kind="speech_frame",
                        pcm16=raw_frame,
                        speech_prob=prob,
                        duration_ms=self.frame_duration_ms,
                        backend=self.vad.backend_name,
                    )
                )
            else:
                self._silence_streak += 1

            reached_end_silence = self._silence_streak >= self.end_silence_frames
            reached_max_duration = len(self._utterance_frames) >= self.max_utterance_frames
            if reached_end_silence or reached_max_duration:
                events.append(self._finalize_utterance(prob))

        return events

    def flush_utterance(self) -> VADEvent | None:
        """Finalize any in-progress utterance on stream end."""
        if not self._in_speech or not self._utterance_frames:
            return None
        return self._finalize_utterance(0.0)

    def _finalize_utterance(self, prob: float) -> VADEvent:
        payload = b"".join(self._utterance_frames)
        total_ms = len(self._utterance_frames) * self.frame_duration_ms
        self._utterance_frames.clear()
        self._in_speech = False
        self._speech_streak = 0
        self._silence_streak = 0
        self._onset_emitted = False
        self.vad.reset()
        return VADEvent(
            kind="utterance_complete",
            pcm16=payload,
            speech_prob=prob,
            duration_ms=total_ms,
            backend=self.vad.backend_name,
        )
