"""
LlamaCppSupervisor - Python Port

Manages local llama-server processes. Spawns/terminates model slots,
manages model loading/unloading, and handles LRU model eviction.
Ported from Prism's TypeScript implementation.
"""

from __future__ import annotations

import collections
import contextlib
import logging
import re
import shutil
import subprocess
import sys
import threading
import time
from pathlib import Path
from typing import Any

logger = logging.getLogger("agent0core.supervisor")

class LlamaModelSlot:
    def __init__(self, slot_id: int, port: int):
        self.id = slot_id
        self.port = port
        self.model_alias: str | None = None
        self.model_path: str | None = None
        self.pid: int | None = None
        self.status: str = "empty"  # empty, loading, ready, error
        self.last_active: float = 0.0
        self.error: str | None = None
        self.draft_model_path: str | None = None
        self.draft_max: int = 16
        self.draft_min: int = 5
        self.draft_p_min: float = 0.9
        self.gpu_layers: int | None = None
        self.flash_attn: bool = False
        self.context_size: int = 4096
        self.cache_type_k: str = "q8_0"
        self.cache_type_v: str = "q8_0"
        self.jinja: bool = True

    def to_dict(self) -> dict[str, Any]:
        return {
            "id": self.id,
            "port": self.port,
            "modelAlias": self.model_alias,
            "modelPath": self.model_path,
            "pid": self.pid,
            "status": self.status,
            "lastActive": self.last_active,
            "error": self.error,
            "draftModelPath": self.draft_model_path,
            "draftMax": self.draft_max,
            "draftMin": self.draft_min,
            "draftPMin": self.draft_p_min,
            "gpuLayers": self.gpu_layers,
            "flashAttn": self.flash_attn,
            "contextSize": self.context_size,
            "cacheTypeK": self.cache_type_k,
            "cacheTypeV": self.cache_type_v,
            "jinja": self.jinja,
        }

class LlamaCppSupervisor:
    def __init__(
        self,
        binary_path: str = "llama-server",
        base_port: int = 8081,
        max_slots: int = 1,
        default_context: int = 4096,
        models_dir: str | None = None
    ):
        project_root = Path(__file__).resolve().parents[2]
        if binary_path == "llama-server" and not shutil.which("llama-server"):
            local_llama = project_root / "bin" / "llama" / "llama-server.exe"
            if local_llama.exists():
                binary_path = str(local_llama)
        self.binary_path = binary_path
        self.base_port = base_port
        self.max_slots = max_slots
        self.default_context = default_context

        # Resolve models directory
        if models_dir is None:
            self.models_dir = str(project_root / "models")
        else:
            self.models_dir = models_dir

        self.slots: list[LlamaModelSlot] = [
            LlamaModelSlot(i, base_port + i) for i in range(max_slots)
        ]
        self.processes: dict[int, subprocess.Popen] = {}
        self._lock = threading.Lock()

    def get_config(self) -> dict[str, Any]:
        return {
            "binaryPath": self.binary_path,
            "basePort": self.base_port,
            "maxSlots": self.max_slots,
            "defaultContext": self.default_context,
            "modelsDir": self.models_dir
        }

    def set_binary_path(self, path: str) -> None:
        self.binary_path = path

    def get_snapshot(self) -> list[dict[str, Any]]:
        with self._lock:
            return [s.to_dict() for s in self.slots]

    def discover_local_models(self) -> list[str]:
        p = Path(self.models_dir)
        if not p.exists():
            return []
        try:
            models = []
            for f in p.iterdir():
                if f.suffix == ".gguf" and not f.name.lower().startswith("mmproj-"):
                    models.append(f.stem)
            return sorted(models)
        except Exception as e:
            logger.warning(f"Error discovering local models: {e}")
            return []

    _SAFE_ALIAS_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$")

    def get_model_path(self, alias: str) -> str | None:
        if not isinstance(alias, str) or not self._SAFE_ALIAS_RE.fullmatch(alias) or ".." in alias:
            logger.warning("Rejected unsafe model alias: %r", alias)
            return None
        base_dir = Path(self.models_dir).resolve()
        full_path = (base_dir / f"{alias}.gguf").resolve(strict=False)
        if not full_path.is_relative_to(base_dir):
            logger.warning("Rejected out-of-root model path for alias: %r", alias)
            return None
        return str(full_path) if full_path.exists() else None

    def get_port_for_alias(self, model_alias: str) -> int | None:
        with self._lock:
            for slot in self.slots:
                if slot.model_alias == model_alias and slot.status == "ready":
                    slot.last_active = time.time()
                    return slot.port
            return None

    async def load_model(
        self,
        model_path: str,
        model_alias: str,
        ctx_size: int | None = None,
        draft_model_path: str | None = None,
        draft_max: int = 16,
        draft_min: int = 5,
        draft_p_min: float = 0.9,
        gpu_layers: int | None = None,
        flash_attn: bool = False,
        cache_type_k: str = "q8_0",
        cache_type_v: str = "q8_0",
        jinja: bool = True,
    ) -> dict[str, Any]:
        """Loads a model into a slot. Evicts oldest slot using LRU if needed."""
        base_dir = Path(self.models_dir).resolve()
        resolved_model = Path(model_path).resolve(strict=False)
        if not resolved_model.is_relative_to(base_dir):
            raise ValueError(f"Model path outside allowed models directory: {model_path}")
        if not resolved_model.exists():
            raise FileNotFoundError(f"Model file not found: {model_path}")
        model_path = str(resolved_model)

        if draft_model_path:
            resolved_draft = Path(draft_model_path).resolve(strict=False)
            if not resolved_draft.is_relative_to(base_dir):
                raise ValueError(f"Draft model path outside allowed models directory: {draft_model_path}")
            if not resolved_draft.exists():
                raise FileNotFoundError(f"Draft model file not found: {draft_model_path}")
            draft_model_path = str(resolved_draft)

        ctx_size = ctx_size or self.default_context

        with self._lock:
            # 1. Is it already loaded?
            for slot in self.slots:
                if slot.model_alias == model_alias or slot.model_path == model_path:
                    if slot.status == "error":
                        slot.status = "loading"
                        slot.error = None
                        slot.last_active = time.time()
                        # Apply new parameters
                        slot.draft_model_path = draft_model_path
                        slot.draft_max = draft_max
                        slot.draft_min = draft_min
                        slot.draft_p_min = draft_p_min
                        slot.gpu_layers = gpu_layers
                        slot.flash_attn = flash_attn
                        slot.context_size = ctx_size
                        slot.cache_type_k = cache_type_k
                        slot.cache_type_v = cache_type_v
                        slot.jinja = jinja
                        # Start process in background
                        self._spawn_process(slot)
                    else:
                        slot.last_active = time.time()
                    return slot.to_dict()

            # 2. Find empty or error slot
            target_slot = None
            for slot in self.slots:
                if slot.status in ("empty", "error"):
                    target_slot = slot
                    break

            # 3. LRU eviction
            if target_slot is None:
                evictable = sorted(self.slots, key=lambda s: s.last_active)
                target_slot = evictable[0]
                self._unload_slot_under_lock(target_slot.id)

            # Configure slot
            target_slot.model_alias = model_alias
            target_slot.model_path = model_path
            target_slot.status = "loading"
            target_slot.last_active = time.time()
            target_slot.error = None
            target_slot.draft_model_path = draft_model_path
            target_slot.draft_max = draft_max
            target_slot.draft_min = draft_min
            target_slot.draft_p_min = draft_p_min
            target_slot.gpu_layers = gpu_layers
            target_slot.flash_attn = flash_attn
            target_slot.context_size = ctx_size
            target_slot.cache_type_k = cache_type_k
            target_slot.cache_type_v = cache_type_v
            target_slot.jinja = jinja

            self._spawn_process(target_slot)
            return target_slot.to_dict()

    def unload_model(self, model_alias: str) -> bool:
        with self._lock:
            for slot in self.slots:
                if slot.model_alias == model_alias:
                    return self._unload_slot_under_lock(slot.id)
            return False

    def _unload_slot_under_lock(self, slot_id: int) -> bool:
        slot = next((s for s in self.slots if s.id == slot_id), None)
        if not slot:
            return False

        proc = self.processes.pop(slot.id, None)
        if proc:
            with contextlib.suppress(Exception):
                proc.kill()
                proc.wait(timeout=2)

        slot.status = "empty"
        slot.model_alias = None
        slot.model_path = None
        slot.pid = None
        slot.error = None
        slot.draft_model_path = None
        slot.gpu_layers = None
        slot.flash_attn = False
        slot.context_size = self.default_context
        slot.cache_type_k = "q8_0"
        slot.cache_type_v = "q8_0"
        slot.jinja = True
        return True

    def build_launch_args(self, slot: LlamaModelSlot) -> list[str]:
        """Build loopback-pinned CLI arguments optimized for Pascal sm_61 inference."""
        args = [
            self.binary_path,
            "--model", slot.model_path,
            "--alias", slot.model_alias,
            "--host", "127.0.0.1",
            "--port", str(slot.port),
            "--ctx-size", str(slot.context_size),
        ]
        if slot.jinja:
            args.append("--jinja")
        if slot.cache_type_k:
            args.extend(["--cache-type-k", slot.cache_type_k])
        if slot.cache_type_v:
            args.extend(["--cache-type-v", slot.cache_type_v])

        # Speculative decoding
        if slot.draft_model_path:
            args.extend([
                "--model-draft", slot.draft_model_path,
                "--draft-max", str(slot.draft_max),
                "--draft-min", str(slot.draft_min),
                "--draft-p-min", str(slot.draft_p_min)
            ])

        # GPU offload
        if slot.gpu_layers is not None:
            args.extend(["--n-gpu-layers", str(slot.gpu_layers)])

        # Flash attention (keep disabled by default on Pascal sm_61)
        if slot.flash_attn:
            args.append("--flash-attn")

        # Check for Multimodal Projector
        if slot.model_path and "vl" in slot.model_path.lower():
            model_dir = Path(slot.model_path).parent
            mmproj_path = model_dir / "mmproj-model-f16.gguf"
            if mmproj_path.exists():
                args.extend(["--mmproj", str(mmproj_path)])

        return args

    def _spawn_process(self, slot: LlamaModelSlot) -> None:
        """Helper to spawn the llama-server process in a separate monitoring thread."""
        thread = threading.Thread(
            target=self._run_and_monitor_process,
            args=(slot,),
            daemon=True
        )
        thread.start()

    def _run_and_monitor_process(self, slot: LlamaModelSlot) -> None:
        is_ready = [False]
        ready_event = threading.Event()
        captured_logs: collections.deque[str] = collections.deque(maxlen=500)

        # Build args (bind loopback only)
        args = self.build_launch_args(slot)

        logger.info(f"Spawning slot {slot.id} process: {' '.join(args)}")

        proc = None
        try:
            # Set startupinfo on Windows to avoid console window popping up
            startupinfo = None
            if sys.platform == "win32":
                startupinfo = subprocess.STARTUPINFO()
                startupinfo.dwFlags |= subprocess.STARTF_USESHOWWINDOW
                startupinfo.wShowWindow = subprocess.SW_HIDE

            proc = subprocess.Popen(
                args,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
                bufsize=1,
                startupinfo=startupinfo,
                encoding="utf-8",
                errors="replace"
            )
            with contextlib.suppress(Exception):
                from src.core.utils.runtime_env import assign_process_to_kill_on_close_job

                assign_process_to_kill_on_close_job(proc)

            with self._lock:
                self.processes[slot.id] = proc
                slot.pid = proc.pid

            # Monitor stdout and stderr in separate readers
            def read_stream(stream, is_stderr):
                for line in iter(stream.readline, ''):
                    if not line:
                        break
                    line_str = line.strip()
                    captured_logs.append(line_str)

                    if not is_ready[0]:
                        # Check ready signals across legacy & modern llama-server log formats
                        lower_line = line_str.lower()
                        if (
                            "http server listening" in lower_line
                            or "listening on http" in lower_line
                            or "server is listening on" in lower_line
                        ):
                            is_ready[0] = True
                            ready_event.set()
                        if "error" in line_str.lower():
                            # Keep track of error lines during startup
                            pass

            stdout_thread = threading.Thread(target=read_stream, args=(proc.stdout, False), daemon=True)
            stderr_thread = threading.Thread(target=read_stream, args=(proc.stderr, True), daemon=True)

            stdout_thread.start()
            stderr_thread.start()

            # Timeout wait for 90 seconds
            success = ready_event.wait(timeout=90.0)
            if not success or not is_ready[0]:
                if proc.poll() is None:
                    proc.kill()
                error_msg = "Timeout waiting for llama-server to report ready."
                if captured_logs:
                    error_msg += f" Last logs: {list(captured_logs)[-5:]}"
                raise TimeoutError(error_msg)

            # Process successfully launched
            with self._lock:
                slot.status = "ready"
                slot.error = None
            logger.info(f"Model slot {slot.id} ({slot.model_alias}) is ready on port {slot.port}")

            # Keep monitoring process termination
            proc.wait()

            # If we reach here, the process terminated
            with self._lock:
                # If it was not manually emptied, it is an unexpected crash
                if slot.status != "empty":
                    slot.status = "error"
                    exit_code = proc.poll()
                    slot.error = f"Process crashed with exit code {exit_code}."
                    logger.error(f"Model slot {slot.id} process crashed with code {exit_code}")

        except Exception as e:
            with self._lock:
                slot.status = "error"
                slot.error = str(e)
            logger.error(f"Failed to start llama-server on slot {slot.id}: {e}")
            if proc and proc.poll() is None:
                with contextlib.suppress(Exception):
                    proc.kill()

    def shutdown_all(self) -> None:
        with self._lock:
            for slot_id in list(self.processes.keys()):
                proc = self.processes.pop(slot_id, None)
                if proc:
                    with contextlib.suppress(Exception):
                        proc.kill()
            for slot in self.slots:
                slot.status = "empty"
                slot.model_alias = None
                slot.model_path = None
                slot.pid = None
                slot.error = None
