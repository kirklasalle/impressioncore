"""Sovereign Voice Cloning Pipeline: DOA-gated Dataset Curation -> GCP Spot Piper VITS -> Local Zero-VRAM ONNX."""

from __future__ import annotations

import hashlib
import importlib.util
import json
import logging
import math
import re
import shutil
import time
import wave
from collections.abc import Sequence
from pathlib import Path
from typing import Any

import numpy as np

logger = logging.getLogger("ImpressionCore.VoiceCloning")

_SAFE_NAME_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$")


def _validate_safe_slug(value: str, label: str) -> str:
    cleaned = (value or "").strip()
    if not _SAFE_NAME_RE.fullmatch(cleaned) or ".." in cleaned:
        raise ValueError(f"Unsafe {label}: {value!r}")
    return cleaned


def _resample_linear(audio: np.ndarray, src_rate: int, dst_rate: int) -> np.ndarray:
    if src_rate == dst_rate or audio.size == 0:
        return audio.astype(np.float32)
    target_len = max(1, round(audio.size * (float(dst_rate) / float(src_rate))))
    x_old = np.linspace(0.0, 1.0, num=audio.size, endpoint=True)
    x_new = np.linspace(0.0, 1.0, num=target_len, endpoint=True)
    return np.interp(x_new, x_old, audio).astype(np.float32)


class VoiceDatasetCurator:
    """Curates clean 22.05 kHz LJSpeech datasets using multi-mic DOA cone filtering."""

    TARGET_SAMPLE_RATE = 22050
    MIN_DURATION_S = 1.0
    MAX_DURATION_S = 15.0
    MIN_RMS = 0.008
    MAX_CLIP_RATIO = 0.05

    def __init__(self, dataset_dir: Path | str, speaker_name: str = "sovereign_user") -> None:
        self.dataset_dir = Path(dataset_dir).resolve()
        self.speaker_name = _validate_safe_slug(speaker_name, "speaker_name")
        self.wavs_dir = self.dataset_dir / "wavs"
        self.wavs_dir.mkdir(parents=True, exist_ok=True)
        self.metadata_path = self.dataset_dir / "metadata.csv"
        self.manifest_path = self.dataset_dir / "dataset_manifest.json"
        self._clips: list[dict[str, Any]] = self._load_manifest_clips()

    def _load_manifest_clips(self) -> list[dict[str, Any]]:
        if self.manifest_path.exists():
            try:
                data = json.loads(self.manifest_path.read_text(encoding="utf-8"))
                return list(data.get("clips", []))
            except Exception:
                return []
        return []

    def _save_manifest(self) -> dict[str, Any]:
        total_sec = round(sum(c["duration_s"] for c in self._clips), 3)
        payload = {
            "schema_version": "impressioncore.piper_dataset.v1",
            "speaker_name": self.speaker_name,
            "target_sample_rate": self.TARGET_SAMPLE_RATE,
            "clip_count": len(self._clips),
            "total_duration_s": total_sec,
            "clips": self._clips,
        }
        self.manifest_path.write_text(json.dumps(payload, indent=2), encoding="utf-8")
        return payload

    def add_clip(
        self,
        pcm16_bytes: bytes,
        transcript: str,
        *,
        sample_rate: int = 16000,
        doa_deg: float | None = None,
        target_doa_deg: float | None = None,
        max_doa_offset_deg: float = 25.0,
    ) -> dict[str, Any]:
        """Validate quality + spatial DOA, normalize, and write LJSpeech clip + metadata."""
        clean_text = " ".join((transcript or "").replace("|", " ").split())
        if len(clean_text) < 2:
            return {"accepted": False, "reason": "empty_transcript"}
        if not pcm16_bytes or len(pcm16_bytes) % 2 != 0:
            return {"accepted": False, "reason": "invalid_pcm16_bytes"}
        if sample_rate <= 0:
            return {"accepted": False, "reason": "invalid_sample_rate"}

        if doa_deg is not None and target_doa_deg is not None:
            if abs(float(doa_deg) - float(target_doa_deg)) > float(max_doa_offset_deg):
                return {"accepted": False, "reason": "off_axis_background_speaker"}

        raw_i16 = np.frombuffer(pcm16_bytes, dtype=np.int16)
        duration_s = raw_i16.size / float(sample_rate)
        if duration_s < self.MIN_DURATION_S:
            return {"accepted": False, "reason": "clip_too_short", "duration_s": round(duration_s, 3)}
        if duration_s > self.MAX_DURATION_S:
            return {"accepted": False, "reason": "clip_too_long", "duration_s": round(duration_s, 3)}

        audio = raw_i16.astype(np.float32) / 32768.0
        audio = audio - float(np.mean(audio))
        rms = math.sqrt(float(np.mean(audio * audio)))
        if rms < self.MIN_RMS:
            return {"accepted": False, "reason": "clip_too_quiet", "rms": round(rms, 5)}

        clip_ratio = float(np.mean(np.abs(audio) >= 0.995))
        if clip_ratio > self.MAX_CLIP_RATIO:
            return {"accepted": False, "reason": "clip_distorted", "clip_ratio": round(clip_ratio, 4)}

        resampled = _resample_linear(audio, sample_rate, self.TARGET_SAMPLE_RATE)
        peak = float(np.max(np.abs(resampled)))
        if peak > 1e-6:
            resampled = (resampled / peak) * 0.89
        out_i16 = np.clip(resampled * 32767.0, -32768.0, 32767.0).astype(np.int16)

        clip_id = f"clip_{len(self._clips) + 1:04d}"
        wav_path = (self.wavs_dir / f"{clip_id}.wav").resolve()
        if not wav_path.is_relative_to(self.wavs_dir):
            raise ValueError("Clip path escaped dataset directory")

        with wave.open(str(wav_path), "wb") as wf:
            wf.setnchannels(1)
            wf.setsampwidth(2)
            wf.setframerate(self.TARGET_SAMPLE_RATE)
            wf.writeframes(out_i16.tobytes())

        wav_sha256 = hashlib.sha256(wav_path.read_bytes()).hexdigest()
        with open(self.metadata_path, "a", encoding="utf-8", newline="\n") as f:
            f.write(f"{clip_id}|{clean_text}\n")

        entry = {
            "clip_id": clip_id,
            "wav_rel": f"wavs/{clip_id}.wav",
            "transcript": clean_text,
            "duration_s": round(out_i16.size / float(self.TARGET_SAMPLE_RATE), 3),
            "rms": round(rms, 4),
            "doa_deg": doa_deg,
            "sha256": wav_sha256,
        }
        self._clips.append(entry)
        manifest = self._save_manifest()
        return {
            "accepted": True,
            "clip": entry,
            "clip_count": manifest["clip_count"],
            "total_duration_s": manifest["total_duration_s"],
        }


def build_gcp_piper_training_plan(
    *,
    project_id: str,
    bucket_uri: str,
    speaker_name: str,
    dataset_dir: Path | str,
    gpu_type: str = "nvidia-l4",
    zone: str = "us-central1-a",
    max_epochs: int = 250,
    max_run_hours: int = 4,
) -> dict[str, Any]:
    """Generate a deterministic, cost-capped GCP Spot GPU Piper VITS training plan."""
    proj = _validate_safe_slug(project_id, "project_id")
    speaker = _validate_safe_slug(speaker_name, "speaker_name")
    gpu = _validate_safe_slug(gpu_type, "gpu_type")
    zone_clean = _validate_safe_slug(zone, "zone")

    bucket_clean = (bucket_uri or "").strip().rstrip("/")
    if not bucket_clean.startswith("gs://"):
        raise ValueError("bucket_uri must begin with gs://")

    ds_path = Path(dataset_dir).resolve()
    instance_name = f"ic-piper-{speaker.lower().replace('_', '-')}"[:50]
    remote_ds = f"{bucket_clean}/voice_datasets/{speaker}"
    remote_out = f"{bucket_clean}/voice_models/{speaker}"
    max_sec = max(1800, min(43200, int(max_run_hours) * 3600))

    return {
        "schema_version": "impressioncore.gcp_piper_plan.v1",
        "project_id": proj,
        "zone": zone_clean,
        "gpu_type": gpu,
        "provisioning_model": "SPOT",
        "max_run_duration_s": max_sec,
        "local_dataset_dir": str(ds_path),
        "remote_dataset_uri": remote_ds,
        "remote_output_uri": remote_out,
        "expected_artifacts": [f"{speaker}.onnx", f"{speaker}.onnx.json"],
        "steps": [
            {
                "name": "upload_curated_dataset",
                "command": ["gcloud", "storage", "cp", "--recursive", str(ds_path), remote_ds],
            },
            {
                "name": "launch_spot_gpu_worker",
                "command": [
                    "gcloud",
                    "compute",
                    "instances",
                    "create",
                    instance_name,
                    f"--project={proj}",
                    f"--zone={zone_clean}",
                    "--machine-type=g2-standard-8" if gpu == "nvidia-l4" else "--machine-type=n1-standard-8",
                    f"--accelerator=type={gpu},count=1",
                    "--provisioning-model=SPOT",
                    "--instance-termination-action=DELETE",
                    f"--max-run-duration={max_sec}s",
                    "--maintenance-policy=TERMINATE",
                ],
            },
            {
                "name": "train_and_export_onnx",
                "command": [
                    "python3",
                    "scripts/gcp_train_piper_voice.py",
                    "--dataset-dir",
                    "./dataset",
                    "--output-dir",
                    "./out",
                    "--speaker-name",
                    speaker,
                    "--max-epochs",
                    str(max(10, int(max_epochs))),
                ],
            },
            {
                "name": "download_local_zero_vram_voice",
                "command": [
                    "gcloud",
                    "storage",
                    "cp",
                    f"{remote_out}/{speaker}.onnx*",
                    "static/voices/",
                ],
            },
        ],
    }


class SovereignVoiceRegistry:
    """Validates, registers, and activates local CPU Piper VITS ONNX voices."""

    def __init__(
        self,
        voices_dir: Path | str,
        *,
        allowed_source_roots: Sequence[Path | str] | None = None,
    ) -> None:
        self.voices_dir = Path(voices_dir).resolve()
        self.voices_dir.mkdir(parents=True, exist_ok=True)
        self.allowed_source_roots: tuple[Path, ...] | None = (
            tuple(Path(root).resolve() for root in allowed_source_roots)
            if allowed_source_roots is not None
            else None
        )
        self.registry_path = self.voices_dir / "voice_registry.json"
        self._voices: dict[str, dict[str, Any]] = self._load_registry()

    def _load_registry(self) -> dict[str, dict[str, Any]]:
        if self.registry_path.exists():
            try:
                return dict(json.loads(self.registry_path.read_text(encoding="utf-8")).get("voices", {}))
            except Exception:
                return {}
        return {}

    def _save_registry(self) -> None:
        self.registry_path.write_text(
            json.dumps({"schema_version": "impressioncore.voice_registry.v1", "voices": self._voices}, indent=2),
            encoding="utf-8",
        )

    def validate_and_register_piper_voice(
        self,
        onnx_path: Path | str,
        config_json_path: Path | str,
        *,
        voice_name: str,
    ) -> dict[str, Any]:
        """Validate ONNX + Piper config sidecar and install into local `static/voices/`."""
        slug = _validate_safe_slug(voice_name, "voice_name")
        src_onnx = Path(onnx_path).resolve()
        src_cfg = Path(config_json_path).resolve()
        if src_onnx.suffix.lower() != ".onnx":
            raise ValueError(f"Piper voice file must have .onnx extension: {src_onnx.name}")
        if not src_cfg.name.lower().endswith(".json"):
            raise ValueError(f"Piper config sidecar must have .json extension: {src_cfg.name}")
        if self.allowed_source_roots is not None:
            if not any(src_onnx.is_relative_to(root) for root in self.allowed_source_roots):
                raise ValueError(f"Voice ONNX path outside allowed directories: {src_onnx}")
            if not any(src_cfg.is_relative_to(root) for root in self.allowed_source_roots):
                raise ValueError(f"Voice config path outside allowed directories: {src_cfg}")
        if not src_onnx.is_file() or src_onnx.stat().st_size == 0:
            raise ValueError(f"Invalid Piper ONNX model file: {src_onnx}")
        if not src_cfg.is_file():
            raise ValueError(f"Missing Piper config JSON sidecar: {src_cfg}")

        cfg_data = json.loads(src_cfg.read_text(encoding="utf-8"))
        sample_rate = int((cfg_data.get("audio") or {}).get("sample_rate") or 0)
        if sample_rate < 8000:
            raise ValueError("Piper config JSON must define audio.sample_rate >= 8000")
        if not any(k in cfg_data for k in ("phoneme_id_map", "phoneme_type", "espeak", "num_symbols")):
            raise ValueError("Piper config JSON missing phoneme metadata")

        dst_onnx = (self.voices_dir / f"{slug}.onnx").resolve()
        dst_cfg = (self.voices_dir / f"{slug}.onnx.json").resolve()
        if not dst_onnx.is_relative_to(self.voices_dir) or not dst_cfg.is_relative_to(self.voices_dir):
            raise ValueError("Destination voice path escaped voices directory")

        if src_onnx != dst_onnx:
            shutil.copy2(src_onnx, dst_onnx)
        if src_cfg != dst_cfg:
            shutil.copy2(src_cfg, dst_cfg)

        onnx_sha256 = hashlib.sha256(dst_onnx.read_bytes()).hexdigest()
        record = {
            "voice_name": slug,
            "onnx_path": str(dst_onnx),
            "config_path": str(dst_cfg),
            "sample_rate": sample_rate,
            "sha256": onnx_sha256,
            "tier": "tier_a_piper_zero_vram",
            "vram_required_gb": 0.0,
            "registered_at": time.time(),
        }
        self._voices[slug] = record
        self._save_registry()
        return record

    def activate_on_tts(self, tts_service: Any, voice_name_or_record: str | dict[str, Any]) -> dict[str, Any]:
        """Activate a registered Piper ONNX voice on `TTSService` (0 MiB VRAM)."""
        if isinstance(voice_name_or_record, dict):
            record = voice_name_or_record
        else:
            slug = _validate_safe_slug(voice_name_or_record, "voice_name")
            if slug not in self._voices:
                raise KeyError(f"Unknown registered voice: {slug}")
            record = self._voices[slug]

        tts_service.piper_model = str(record["onnx_path"])
        return {
            "activated": True,
            "voice_name": record["voice_name"],
            "piper_model": tts_service.piper_model,
            "sha256": record["sha256"],
            "active_backend": (
                tts_service.active_backend_name() if hasattr(tts_service, "active_backend_name") else "piper_onnx"
            ),
        }

    def list_voices(self) -> list[dict[str, Any]]:
        return list(self._voices.values())

    def get_cloning_capabilities(self, vram_used_gb: float = 0.0) -> dict[str, Any]:
        tier_b_installed = any(
            importlib.util.find_spec(pkg) is not None for pkg in ("openvoice", "chatterbox")
        )
        return {
            "tier_a_piper_zero_vram": {
                "ready": True,
                "vram_required_gb": 0.0,
                "registered_voices": len(self._voices),
            },
            "tier_b_zero_shot_cloning": {
                "installed": tier_b_installed,
                "vram_allowed": float(vram_used_gb) < 2.2,
                "current_vram_gb": round(float(vram_used_gb), 3),
            },
            "gcloud_cli_available": shutil.which("gcloud") is not None,
        }
