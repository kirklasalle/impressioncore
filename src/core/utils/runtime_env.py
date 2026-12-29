"""Runtime scratch storage routing (G:\\ off C:\\) and Win32 Job Object process containment."""

from __future__ import annotations

import ctypes
import ctypes.wintypes
import logging
import os
import subprocess
import sys
from pathlib import Path
from typing import Any

logger = logging.getLogger("ImpressionCore.RuntimeEnv")

_PROJECT_ROOT = Path(__file__).resolve().parents[3]
_JOB_OBJECT_EXTENDED_LIMIT_INFORMATION = 9
_JOB_OBJECT_LIMIT_BREAKAWAY_OK = 0x00000800
_JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE = 0x00002000


class _IO_COUNTERS(ctypes.Structure):
    _fields_ = [
        ("ReadOperationCount", ctypes.c_uint64),
        ("WriteOperationCount", ctypes.c_uint64),
        ("OtherOperationCount", ctypes.c_uint64),
        ("ReadTransferCount", ctypes.c_uint64),
        ("WriteTransferCount", ctypes.c_uint64),
        ("OtherTransferCount", ctypes.c_uint64),
    ]


class _JOBOBJECT_BASIC_LIMIT_INFORMATION(ctypes.Structure):
    _fields_ = [
        ("PerProcessUserTimeLimit", ctypes.c_int64),
        ("PerJobUserTimeLimit", ctypes.c_int64),
        ("LimitFlags", ctypes.wintypes.DWORD),
        ("MinimumWorkingSetSize", ctypes.c_size_t),
        ("MaximumWorkingSetSize", ctypes.c_size_t),
        ("ActiveProcessLimit", ctypes.wintypes.DWORD),
        ("Affinity", ctypes.c_size_t),
        ("PriorityClass", ctypes.wintypes.DWORD),
        ("SchedulingClass", ctypes.wintypes.DWORD),
    ]


class _JOBOBJECT_EXTENDED_LIMIT_INFORMATION(ctypes.Structure):
    _fields_ = [
        ("BasicLimitInformation", _JOBOBJECT_BASIC_LIMIT_INFORMATION),
        ("IoInfo", _IO_COUNTERS),
        ("ProcessMemoryLimit", ctypes.c_size_t),
        ("JobMemoryLimit", ctypes.c_size_t),
        ("PeakProcessMemoryUsed", ctypes.c_size_t),
        ("PeakJobMemoryUsed", ctypes.c_size_t),
    ]


def resolve_runtime_root() -> Path:
    """Select `G:\\ImpressionCore_Runtime` when `G:\\` is mounted, else fallback off `C:\\`."""
    override = os.environ.get("IMPRESSIONCORE_RUNTIME_ROOT", "").strip()
    if override:
        root = Path(override)
    elif Path("G:/").is_dir():
        root = Path("G:/ImpressionCore_Runtime")
    else:
        root = _PROJECT_ROOT / ".runtime_scratch"
    root.mkdir(parents=True, exist_ok=True)
    return root


def configure_runtime_scratch_env(target_env: dict[str, str] | None = None) -> dict[str, Path]:
    """Ensure temp, audio scratch, and Cargo/Rust build paths live on `G:\\` instead of `C:\\`."""
    root = resolve_runtime_root()
    dirs = {
        "root": root,
        "temp": root / "temp",
        "audio_temp": root / "audio_temp",
        "cargo_home": root / "cargo_home",
        "cargo_target": root / "cargo_target",
        "cmake_build": root / "cmake_build",
        "vector_db": root / "vector_db",
    }
    for folder in dirs.values():
        folder.mkdir(parents=True, exist_ok=True)

    env = target_env if target_env is not None else os.environ
    temp_str = str(dirs["temp"])
    env["TEMP"] = temp_str
    env["TMP"] = temp_str
    env["TMPDIR"] = temp_str
    env.setdefault("IMPRESSIONCORE_RUNTIME_ROOT", str(root))
    env.setdefault("CARGO_TARGET_DIR", str(dirs["cargo_target"]))
    cur_cargo_home = env.get("CARGO_HOME", "")
    if not cur_cargo_home or cur_cargo_home.upper().startswith("C:"):
        default_rustup_cargo = Path("G:/ImpressionCore_Runtime/cargo_home")
        if Path("G:/").is_dir():
            env["CARGO_HOME"] = str(default_rustup_cargo)
    return dirs


def prune_directory_ring_buffer(directory: Path | str, *, pattern: str = "tts_*.wav", max_files: int = 50) -> int:
    """Evict oldest matching files so runtime caches never grow without bound."""
    folder = Path(directory)
    if not folder.is_dir() or max_files < 1:
        return 0
    entries = sorted(
        (p for p in folder.glob(pattern) if p.is_file()),
        key=lambda p: p.stat().st_mtime,
    )
    excess = len(entries) - max_files
    removed = 0
    if excess > 0:
        for victim in entries[:excess]:
            try:
                victim.unlink()
                removed += 1
            except OSError:
                pass
    return removed


class Win32ChildJobGuard:
    """Win32 Job Object with `KILL_ON_JOB_CLOSE` so child daemons never orphan on crash."""

    def __init__(self) -> None:
        self.handle: int | None = None
        if sys.platform != "win32" or not hasattr(ctypes, "windll"):
            return
        kernel32 = ctypes.windll.kernel32
        kernel32.CreateJobObjectW.argtypes = [ctypes.c_void_p, ctypes.wintypes.LPCWSTR]
        kernel32.CreateJobObjectW.restype = ctypes.wintypes.HANDLE
        kernel32.SetInformationJobObject.argtypes = [
            ctypes.wintypes.HANDLE,
            ctypes.c_int,
            ctypes.c_void_p,
            ctypes.wintypes.DWORD,
        ]
        kernel32.SetInformationJobObject.restype = ctypes.wintypes.BOOL
        kernel32.AssignProcessToJobObject.argtypes = [ctypes.wintypes.HANDLE, ctypes.wintypes.HANDLE]
        kernel32.AssignProcessToJobObject.restype = ctypes.wintypes.BOOL
        kernel32.CloseHandle.argtypes = [ctypes.wintypes.HANDLE]
        kernel32.CloseHandle.restype = ctypes.wintypes.BOOL

        h_job = kernel32.CreateJobObjectW(None, None)
        if not h_job:
            return
        info = _JOBOBJECT_EXTENDED_LIMIT_INFORMATION()
        info.BasicLimitInformation.LimitFlags = (
            _JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | _JOB_OBJECT_LIMIT_BREAKAWAY_OK
        )
        ok = kernel32.SetInformationJobObject(
            h_job,
            _JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
            ctypes.byref(info),
            ctypes.sizeof(info),
        )
        if not ok:
            kernel32.CloseHandle(h_job)
            return
        self.handle = int(h_job)

    @property
    def active(self) -> bool:
        return self.handle is not None and self.handle != 0

    def assign_popen(self, proc: subprocess.Popen[Any]) -> bool:
        """Bind a spawned `subprocess.Popen` handle to this kill-on-close Job Object."""
        if not self.active or sys.platform != "win32":
            return False
        proc_handle = getattr(proc, "_handle", None)
        if not proc_handle:
            return False
        ok = ctypes.windll.kernel32.AssignProcessToJobObject(
            ctypes.wintypes.HANDLE(self.handle),
            ctypes.wintypes.HANDLE(int(proc_handle)),
        )
        return bool(ok)


_GLOBAL_JOB_GUARD: Win32ChildJobGuard | None = None


def assign_process_to_kill_on_close_job(proc: subprocess.Popen[Any]) -> bool:
    """Assign `proc` to the singleton Win32 `KILL_ON_JOB_CLOSE` Job Object."""
    global _GLOBAL_JOB_GUARD
    if _GLOBAL_JOB_GUARD is None:
        _GLOBAL_JOB_GUARD = Win32ChildJobGuard()
    return _GLOBAL_JOB_GUARD.assign_popen(proc)
