
import base64
import io
import logging
import math
import os
import shutil
import struct
import subprocess
import tempfile
import time
import wave
from pathlib import Path
from typing import Any

_DIGRAPH_VISEMES = {
    "th": "TH",
    "ch": "CH",
    "sh": "CH",
    "ng": "nn",
}

_CHAR_VISEMES = {
    "a": "AA",
    "e": "E",
    "i": "I",
    "o": "O",
    "u": "U",
    "f": "FV",
    "v": "FV",
    "m": "MBP",
    "b": "MBP",
    "p": "MBP",
    "l": "L",
    "r": "RR",
    "s": "SS",
    "z": "SS",
    "c": "kk",
    "k": "kk",
    "g": "kk",
    "q": "kk",
    "d": "DD",
    "t": "DD",
    "n": "nn",
    "y": "I",
    "w": "U",
    "h": "AA",
    "j": "CH",
}


def estimate_viseme_timeline(text: str, duration_ms: float) -> list[dict[str, Any]]:
    """Build monotonic Oculus/ARKit viseme frames spanning `[0, duration_ms]`."""
    clean = (text or "").lower()
    if duration_ms <= 0.0 or not clean.strip():
        return [{"viseme": "sil", "start_ms": 0.0, "end_ms": max(0.0, round(duration_ms, 2)), "weight": 0.0}]

    tokens: list[tuple[str, float]] = []
    idx = 0
    while idx < len(clean):
        pair = clean[idx : idx + 2]
        if pair in _DIGRAPH_VISEMES:
            tokens.append((_DIGRAPH_VISEMES[pair], 0.85))
            idx += 2
            continue
        ch = clean[idx]
        if ch in _CHAR_VISEMES:
            vis = _CHAR_VISEMES[ch]
            weight = 0.9 if vis in {"AA", "O", "U", "MBP"} else 0.72
            tokens.append((vis, weight))
        elif ch in {".", ",", "!", "?", ";", ":"}:
            tokens.append(("sil", 0.0))
        idx += 1

    if not tokens:
        tokens = [("AA", 0.7), ("sil", 0.0)]

    step_ms = duration_ms / float(len(tokens))
    frames: list[dict[str, Any]] = []
    for i, (viseme, weight) in enumerate(tokens):
        start = round(i * step_ms, 2)
        end = round(duration_ms if i == len(tokens) - 1 else (i + 1) * step_ms, 2)
        frames.append({"viseme": viseme, "start_ms": start, "end_ms": end, "weight": weight})
    return frames


def _wav_metadata(wav_bytes: bytes) -> tuple[int, float]:
    """Return `(sample_rate, duration_ms)` from in-memory WAV bytes."""
    with io.BytesIO(wav_bytes) as buf, wave.open(buf, "rb") as wf:
        sr = wf.getframerate() or 22050
        frames = wf.getnframes()
        return sr, (frames / float(sr)) * 1000.0


class TTSService:
    """Zero-VRAM-first speech synthesis with Piper/Kokoro/pyttsx3/fallback and visemes."""

    def __init__(self) -> None:
        self.logger = logging.getLogger("TTSService")
        project_root = Path(__file__).resolve().parents[2]
        self.output_dir = str(project_root / "static" / "audio_cache")
        os.makedirs(self.output_dir, exist_ok=True)
        self.piper_model = os.environ.get("IMPRESSIONCORE_PIPER_MODEL", "").strip()
        if not self.piper_model:
            voices_dir = project_root / "static" / "voices"
            if voices_dir.exists():
                for candidate in sorted(voices_dir.glob("*.onnx")):
                    if (candidate.with_suffix(".onnx.json")).exists():
                        self.piper_model = str(candidate)
                        break

        self.piper_bin = os.environ.get("IMPRESSIONCORE_PIPER_BIN", "").strip() or shutil.which("piper")
        if not self.piper_bin:
            for candidate_bin in (
                project_root / "bin" / "piper" / "piper.exe",
                project_root / "bin" / "piper" / "piper" / "piper.exe",
            ):
                if candidate_bin.exists():
                    self.piper_bin = str(candidate_bin)
                    break

        self.kokoro_model = os.environ.get("IMPRESSIONCORE_KOKORO_MODEL", "").strip()
        self.kokoro_voices = os.environ.get("IMPRESSIONCORE_KOKORO_VOICES", "").strip()
        self._kokoro_engine = None

    def active_backend_name(self) -> str:
        if self.piper_bin and self.piper_model and os.path.exists(self.piper_model):
            return "piper_onnx"
        if self.kokoro_model and os.path.exists(self.kokoro_model):
            return "kokoro_onnx"
        try:
            import pyttsx3  # noqa: F401

            return "pyttsx3"
        except Exception:
            return "pcm_fallback"

    def _synthesize_piper(self, text: str) -> bytes | None:
        if not (self.piper_bin and self.piper_model and os.path.exists(self.piper_model)):
            return None
        tmp_path = ""
        try:
            with tempfile.NamedTemporaryFile(suffix=".wav", delete=False) as tmp:
                tmp_path = tmp.name
            proc = subprocess.run(
                [self.piper_bin, "--model", self.piper_model, "--output_file", tmp_path],
                input=text.encode("utf-8"),
                capture_output=True,
                timeout=20,
                shell=False,
                check=False,
            )
            if proc.returncode == 0 and os.path.exists(tmp_path) and os.path.getsize(tmp_path) > 44:
                return Path(tmp_path).read_bytes()
            self.logger.warning("Piper exited with code %s: %s", proc.returncode, proc.stderr.decode("utf-8", errors="replace")[:200])
        except Exception as exc:
            self.logger.warning("Piper synthesis failed: %s", exc)
        finally:
            if tmp_path and os.path.exists(tmp_path):
                os.remove(tmp_path)
        return None

    def _synthesize_kokoro(self, text: str) -> bytes | None:
        if not (self.kokoro_model and self.kokoro_voices and os.path.exists(self.kokoro_model) and os.path.exists(self.kokoro_voices)):
            return None
        try:
            import numpy as np
            from kokoro_onnx import Kokoro

            if self._kokoro_engine is None:
                self._kokoro_engine = Kokoro(self.kokoro_model, self.kokoro_voices)
            samples, sample_rate = self._kokoro_engine.create(text, voice=os.environ.get("IMPRESSIONCORE_KOKORO_VOICE", "af_sarah"), speed=1.0, lang="en-us")
            pcm16 = (np.clip(samples, -1.0, 1.0) * 32767.0).astype(np.int16).tobytes()
            buf = io.BytesIO()
            with wave.open(buf, "wb") as wf:
                wf.setnchannels(1)
                wf.setsampwidth(2)
                wf.setframerate(int(sample_rate))
                wf.writeframes(pcm16)
            return buf.getvalue()
        except Exception as exc:
            self.logger.warning("Kokoro ONNX synthesis failed: %s", exc)
            return None

    def _synthesize_pyttsx3(self, text: str, emotion: str) -> bytes | None:
        tmp_path = ""
        try:
            import pyttsx3

            with tempfile.NamedTemporaryFile(suffix=".wav", delete=False) as tmp:
                tmp_path = tmp.name
            engine = pyttsx3.init()
            if emotion == "calm":
                engine.setProperty("rate", 150)
            elif emotion in {"urgent", "excited"}:
                engine.setProperty("rate", 190)
            else:
                engine.setProperty("rate", 170)
            engine.save_to_file(text, tmp_path)
            engine.runAndWait()
            if os.path.exists(tmp_path) and os.path.getsize(tmp_path) > 256:
                return Path(tmp_path).read_bytes()
        except Exception as exc:
            self.logger.warning("pyttsx3 generation failed: %s", exc)
        finally:
            if tmp_path and os.path.exists(tmp_path):
                os.remove(tmp_path)
        return None

    @staticmethod
    def _synthesize_fallback_wav(text: str) -> bytes:
        sample_rate = 22050
        duration_seconds = min(2.4, max(0.35, len(text) / 35.0))
        total_frames = int(sample_rate * duration_seconds)
        amplitude = 9000
        frequency = 440.0
        buf = io.BytesIO()
        with wave.open(buf, "wb") as wav_file:
            wav_file.setnchannels(1)
            wav_file.setsampwidth(2)
            wav_file.setframerate(sample_rate)
            frames = bytearray()
            for frame in range(total_frames):
                envelope = 1.0 if frame < sample_rate * 0.08 else 0.2
                value = int(amplitude * envelope * math.sin(2.0 * math.pi * frequency * (frame / sample_rate)))
                frames.extend(struct.pack("<h", value))
            wav_file.writeframes(frames)
        return buf.getvalue()

    def synthesize_chunk(
        self,
        text: str,
        emotion: str = "neutral",
        *,
        allow_pyttsx3: bool = True,
    ) -> dict[str, Any]:
        """Synthesize one clause/sentence into WAV bytes + viseme timeline."""
        normalized_text = (text or "").strip()
        if not normalized_text:
            raise ValueError("Text must not be empty")

        t0 = time.perf_counter()
        backend = "pcm_fallback"
        wav_bytes = self._synthesize_piper(normalized_text)
        if wav_bytes is not None:
            backend = "piper_onnx"
        else:
            wav_bytes = self._synthesize_kokoro(normalized_text)
            if wav_bytes is not None:
                backend = "kokoro_onnx"
            elif allow_pyttsx3:
                wav_bytes = self._synthesize_pyttsx3(normalized_text, emotion)
                if wav_bytes is not None:
                    backend = "pyttsx3"

        if wav_bytes is None:
            wav_bytes = self._synthesize_fallback_wav(normalized_text)
            backend = "pcm_fallback"

        sample_rate, duration_ms = _wav_metadata(wav_bytes)
        visemes = estimate_viseme_timeline(normalized_text, duration_ms)
        latency_ms = (time.perf_counter() - t0) * 1000.0
        return {
            "audio_bytes": wav_bytes,
            "audio_b64": base64.b64encode(wav_bytes).decode("ascii"),
            "sample_rate": sample_rate,
            "duration_ms": round(duration_ms, 2),
            "visemes": visemes,
            "backend": backend,
            "latency_ms": round(latency_ms, 2),
        }

    def speak(self, text, emotion="neutral"):
        """Generate cached WAV file under `static/audio_cache` and return `/audio/...`."""
        filename = f"tts_{int(time.time() * 1000)}.wav"
        filepath = os.path.join(self.output_dir, filename)
        result = self.synthesize_chunk(text, emotion=emotion)
        Path(filepath).write_bytes(result["audio_bytes"])
        if not os.path.exists(filepath) or os.path.getsize(filepath) <= 44:
            raise RuntimeError("TTS output file was not created")
        return f"/audio/{filename}"

    def get_voices(self):
        return ["Neural_Alpha", "Neural_Beta", f"active:{self.active_backend_name()}"]
