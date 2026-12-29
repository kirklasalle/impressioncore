"""System-wide NVIDIA GPU VRAM telemetry via nvidia-ml-py (NVML) with 1s caching."""

from __future__ import annotations

import threading
import time
from typing import Any

_CACHE_LOCK = threading.Lock()
_CACHE_TTL_S = 1.0
_LAST_SNAPSHOT_TS = 0.0
_LAST_SNAPSHOT: dict[str, Any] = {
    "available": False,
    "gpu_name": None,
    "vram_used_gb": 0.0,
    "vram_total_gb": 0.0,
    "vram_free_gb": 0.0,
    "vram_percent": 0.0,
}
_NVML_INITIALIZED = False


def get_system_vram_snapshot(*, force: bool = False) -> dict[str, Any]:
    """Return physical GPU VRAM usage across all processes (including external C++ llama-server)."""
    global _LAST_SNAPSHOT_TS, _LAST_SNAPSHOT, _NVML_INITIALIZED

    now = time.monotonic()
    with _CACHE_LOCK:
        if not force and (now - _LAST_SNAPSHOT_TS) < _CACHE_TTL_S:
            return dict(_LAST_SNAPSHOT)

        snapshot = _query_nvml() or _query_torch_fallback()
        _LAST_SNAPSHOT = snapshot
        _LAST_SNAPSHOT_TS = now
        return dict(snapshot)


def _query_nvml() -> dict[str, Any] | None:
    global _NVML_INITIALIZED
    try:
        import pynvml

        if not _NVML_INITIALIZED:
            pynvml.nvmlInit()
            _NVML_INITIALIZED = True

        handle = pynvml.nvmlDeviceGetHandleByIndex(0)
        raw_name = pynvml.nvmlDeviceGetName(handle)
        gpu_name = raw_name.decode("utf-8", errors="replace") if isinstance(raw_name, bytes) else str(raw_name)
        mem = pynvml.nvmlDeviceGetMemoryInfo(handle)
        total_gb = float(mem.total) / (1024**3)
        used_gb = float(mem.used) / (1024**3)
        free_gb = float(mem.free) / (1024**3)
        pct = round((used_gb / total_gb) * 100.0, 1) if total_gb > 0 else 0.0
        return {
            "available": True,
            "gpu_name": gpu_name,
            "vram_used_gb": round(used_gb, 2),
            "vram_total_gb": round(total_gb, 2),
            "vram_free_gb": round(free_gb, 2),
            "vram_percent": pct,
        }
    except Exception:
        return None


def _query_torch_fallback() -> dict[str, Any]:
    try:
        import torch

        if torch.cuda.is_available():
            free_b, total_b = torch.cuda.mem_get_info(0)
            used_b = max(0, total_b - free_b)
            total_gb = float(total_b) / (1024**3)
            used_gb = float(used_b) / (1024**3)
            free_gb = float(free_b) / (1024**3)
            pct = round((used_gb / total_gb) * 100.0, 1) if total_gb > 0 else 0.0
            return {
                "available": True,
                "gpu_name": torch.cuda.get_device_name(0),
                "vram_used_gb": round(used_gb, 2),
                "vram_total_gb": round(total_gb, 2),
                "vram_free_gb": round(free_gb, 2),
                "vram_percent": pct,
            }
    except Exception:
        pass

    return {
        "available": False,
        "gpu_name": None,
        "vram_used_gb": 0.0,
        "vram_total_gb": 0.0,
        "vram_free_gb": 0.0,
        "vram_percent": 0.0,
    }
