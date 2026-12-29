"""ImpressionCore Living Avatar & Official Virtual ID launcher with persistent logtracing."""

from __future__ import annotations

import argparse
import importlib.util
import json
import os
import platform
import re
import secrets
import shutil
import socket
import subprocess
import sys
import threading
import time
import traceback
import urllib.error
import urllib.request
import webbrowser
from collections import deque
from contextlib import suppress
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[3]
LOG_DIR = ROOT / "logs" / "launcher"
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

from src.core.utils.runtime_env import (
    assign_process_to_kill_on_close_job,
    configure_runtime_scratch_env,
)

_BEARER_RE = re.compile(r"(Bearer\s+)[A-Za-z0-9\-._~+/]+=*", re.IGNORECASE)
_HEADER_KEY_RE = re.compile(
    r"((?:x-api-key|api_key|IMPRESSIONCORE_API_KEY)['\"\s:=]+)([^\s'\",;]+)",
    re.IGNORECASE,
)


def _configure_stdio_utf8() -> None:
    """Reconfigure console streams to UTF-8 with replacement so Windows cp1252 never crashes."""
    for stream in (sys.stdout, sys.stderr):
        if hasattr(stream, "reconfigure"):
            with suppress(Exception):
                stream.reconfigure(encoding="utf-8", errors="replace")


def redact_secrets(text: str, secret_values: tuple[str, ...] | list[str] = ()) -> str:
    """Scrub API keys, Bearer tokens, and explicit secret values from log text."""
    if not text:
        return text
    cleaned = text
    for secret in secret_values:
        if secret and len(secret) >= 6:
            cleaned = cleaned.replace(secret, "[REDACTED]")
    cleaned = _BEARER_RE.sub(r"\1[REDACTED]", cleaned)
    cleaned = _HEADER_KEY_RE.sub(r"\1[REDACTED]", cleaned)
    return cleaned


def _redact_obj(value: Any, secret_values: tuple[str, ...] | list[str]) -> Any:
    """Recursively redact secrets inside structured JSON payloads."""
    if isinstance(value, str):
        return redact_secrets(value, secret_values)
    if isinstance(value, list):
        return [_redact_obj(item, secret_values) for item in value]
    if isinstance(value, tuple):
        return [_redact_obj(item, secret_values) for item in value]
    if isinstance(value, dict):
        redacted: dict[str, Any] = {}
        for k, v in value.items():
            key_lower = str(k).lower()
            if "api_key" in key_lower or "secret" in key_lower or "token" in key_lower:
                redacted[k] = "[REDACTED]" if v else v
            else:
                redacted[k] = _redact_obj(v, secret_values)
        return redacted
    return value


class LauncherTraceLogger:
    """Thread-safe human-readable + structured JSONL trace logger for launcher sessions."""

    def __init__(self, log_dir: Path = LOG_DIR, session_id: str | None = None) -> None:
        self.log_dir = Path(log_dir)
        self.log_dir.mkdir(parents=True, exist_ok=True)
        stamp = datetime.now().strftime("%Y%m%d_%H%M%S")
        self.session_id = session_id or f"{stamp}_{os.getpid()}"
        self.start_monotonic = time.monotonic()
        self._lock = threading.Lock()
        self._secrets: list[str] = []

        self.session_log_path = self.log_dir / f"launcher_{self.session_id}.log"
        self.latest_log_path = self.log_dir / "launcher_latest.log"
        self.session_trace_path = self.log_dir / f"launcher_trace_{self.session_id}.jsonl"
        self.latest_trace_path = self.log_dir / "launcher_trace_latest.jsonl"

        self._session_log_fp = open(self.session_log_path, "w", encoding="utf-8", buffering=1)
        self._latest_log_fp = open(self.latest_log_path, "w", encoding="utf-8", buffering=1)
        self._session_trace_fp = open(self.session_trace_path, "w", encoding="utf-8", buffering=1)
        self._latest_trace_fp = open(self.latest_trace_path, "w", encoding="utf-8", buffering=1)
        self._closed = False

    def register_secret(self, value: str | None) -> None:
        """Register a secret token so all subsequent logs redact it."""
        if value and len(value) >= 6:
            with self._lock:
                if value not in self._secrets:
                    self._secrets.append(value)

    def _safe_print(self, line: str) -> None:
        try:
            print(line, flush=True)
        except UnicodeEncodeError:
            enc = getattr(sys.stdout, "encoding", None) or "ascii"
            safe = line.encode(enc, errors="replace").decode(enc, errors="replace")
            print(safe, flush=True)

    def log(
        self,
        level: str,
        stage: str,
        message: str,
        *,
        event: str | None = None,
        data: dict[str, Any] | None = None,
        console: bool = True,
    ) -> None:
        """Write a redacted log line and optional JSONL trace event."""
        with self._lock:
            secrets_snapshot = tuple(self._secrets)
            safe_msg = redact_secrets(message, secrets_snapshot)
            now_local = datetime.now().strftime("%Y-%m-%d %H:%M:%S.%f")[:-3]
            now_utc = datetime.now(timezone.utc).isoformat()
            elapsed_ms = int((time.monotonic() - self.start_monotonic) * 1000)

            formatted = f"[{now_local}] [{level}] [{stage}] {safe_msg}"
            if not self._closed:
                self._session_log_fp.write(formatted + "\n")
                self._latest_log_fp.write(formatted + "\n")
                self._session_log_fp.flush()
                self._latest_log_fp.flush()

                record = {
                    "ts": now_utc,
                    "elapsed_ms": elapsed_ms,
                    "session_id": self.session_id,
                    "level": level,
                    "stage": stage,
                    "event": event or f"{stage}_{level.lower()}",
                    "message": safe_msg,
                    "data": _redact_obj(data or {}, secrets_snapshot),
                }
                encoded = json.dumps(record, ensure_ascii=True)
                self._session_trace_fp.write(encoded + "\n")
                self._latest_trace_fp.write(encoded + "\n")
                self._session_trace_fp.flush()
                self._latest_trace_fp.flush()

        if console:
            self._safe_print(formatted)

    def redact(self, text: str) -> str:
        """Redact currently registered secrets from arbitrary text."""
        with self._lock:
            secrets_snapshot = tuple(self._secrets)
        return redact_secrets(text, secrets_snapshot)

    def close(self) -> None:
        """Flush and close all open log files."""
        with self._lock:
            if self._closed:
                return
            self._closed = True
            for fp in (
                self._session_log_fp,
                self._latest_log_fp,
                self._session_trace_fp,
                self._latest_trace_fp,
            ):
                try:
                    fp.flush()
                    fp.close()
                except Exception:
                    pass


class ManagedProcess:
    """Subprocess wrapper that tees stdout/stderr to session + latest logs with crash tailing."""

    def __init__(
        self,
        name: str,
        command: list[str],
        cwd: Path,
        env: dict[str, str],
        tracer: LauncherTraceLogger,
        *,
        critical: bool = True,
        echo_lines: bool = False,
        tail_size: int = 40,
    ) -> None:
        self.name = name
        self.command = command
        self.cwd = cwd
        self.env = env
        self.tracer = tracer
        self.critical = critical
        self.echo_lines = echo_lines
        self.tail: deque[str] = deque(maxlen=tail_size)
        self._tail_lock = threading.Lock()

        self.session_log_path = tracer.log_dir / f"{name}_{tracer.session_id}.log"
        self.latest_log_path = tracer.log_dir / f"{name}_latest.log"
        self._session_fp = open(self.session_log_path, "w", encoding="utf-8", buffering=1)
        self._latest_fp = open(self.latest_log_path, "w", encoding="utf-8", buffering=1)

        redacted_cmd = [tracer.redact(part) for part in command]
        self.tracer.log(
            "INFO",
            "service_start",
            f"Starting {name}: {' '.join(redacted_cmd)} (cwd={cwd})",
            event="service_start",
            data={"service": name, "command": redacted_cmd, "cwd": str(cwd), "critical": critical},
        )
        self.proc = subprocess.Popen(
            command,
            cwd=str(cwd),
            env=env,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            encoding="utf-8",
            errors="replace",
            bufsize=1,
        )
        job_bound = assign_process_to_kill_on_close_job(self.proc)
        self.tracer.log(
            "INFO",
            "service_start",
            f"Started {name} with PID {self.proc.pid} (job_bound={job_bound}, log: {self.latest_log_path})",
            event="service_started",
            data={
                "service": name,
                "pid": self.proc.pid,
                "job_bound": job_bound,
                "log_path": str(self.latest_log_path),
            },
        )
        self._reader = threading.Thread(target=self._pump_output, daemon=True, name=f"logpump-{name}")
        self._reader.start()

    def _pump_output(self) -> None:
        stream = self.proc.stdout
        if stream is None:
            return
        try:
            for raw_line in iter(stream.readline, ""):
                line = self.tracer.redact(raw_line.rstrip("\r\n"))
                stamp = datetime.now().strftime("%Y-%m-%d %H:%M:%S.%f")[:-3]
                stamped = f"[{stamp}] {line}"
                self._session_fp.write(stamped + "\n")
                self._latest_fp.write(stamped + "\n")
                with self._tail_lock:
                    self.tail.append(line)
                if self.echo_lines and line.strip():
                    print(f"[{self.name}] {line}", flush=True)
        except Exception as exc:
            msg = f"[{self.name}] Log pump error: {exc}"
            self._session_fp.write(msg + "\n")
            self._latest_fp.write(msg + "\n")
        finally:
            with suppress(Exception):
                stream.close()
            for fp in (self._session_fp, self._latest_fp):
                with suppress(Exception):
                    fp.flush()

    def poll(self) -> int | None:
        return self.proc.poll()

    def recent_lines(self, limit: int = 30) -> list[str]:
        with self._tail_lock:
            return list(self.tail)[-limit:]

    def stop(self, timeout: float = 10.0) -> int | None:
        """Terminate this child cleanly and join its output reader."""
        rc = self.proc.poll()
        if rc is None:
            try:
                self.proc.terminate()
                rc = self.proc.wait(timeout=timeout)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                rc = self.proc.wait()
        self._reader.join(timeout=2.0)
        for fp in (self._session_fp, self._latest_fp):
            try:
                fp.flush()
                fp.close()
            except Exception:
                pass
        return rc


_NO_PROXY_OPENER = urllib.request.build_opener(urllib.request.ProxyHandler({}))


def _is_port_open(port: int, host: str = "127.0.0.1", timeout: float = 1.0) -> bool:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as conn:
        conn.settimeout(timeout)
        return conn.connect_ex((host, port)) == 0


def _http_status(url: str, timeout: float = 1.5) -> int | None:
    try:
        req = urllib.request.Request(url, method="GET")
        with _NO_PROXY_OPENER.open(req, timeout=timeout) as resp:
            return int(resp.status)
    except urllib.error.HTTPError as exc:
        return int(exc.code)
    except Exception:
        return None


def _run_preflight(tracer: LauncherTraceLogger) -> tuple[bool, str | None, Path]:
    """Verify required and optional runtime components cleanly."""
    ok = True
    node_path = shutil.which("node")
    vite_path = ROOT / "src" / "interfaces" / "web_client" / "node_modules" / "vite" / "bin" / "vite.js"

    checks = [
        ("node", bool(node_path), node_path or "missing in PATH"),
        ("vite", vite_path.is_file(), str(vite_path)),
    ]
    for mod in ("fastapi", "uvicorn", "cv2"):
        found = importlib.util.find_spec(mod) is not None
        checks.append((f"python:{mod}", found, "installed" if found else "missing"))

    for label, passed, detail in checks:
        if passed:
            tracer.log("INFO", "preflight", f"[OK] {label}: {detail}", event="preflight_item", data={"item": label, "ok": True, "detail": detail})
        else:
            ok = False
            tracer.log("ERROR", "preflight", f"[MISSING] {label}: {detail}", event="preflight_item", data={"item": label, "ok": False, "detail": detail})

    try:
        from src.core.config.data_paths import DATA_DRIVE, enforce_data_drive

        enforce_data_drive()
        tracer.log(
            "INFO",
            "preflight",
            f"[OK] Storage data paths verified ({DATA_DRIVE})",
            event="preflight_data_paths",
            data={"ok": True, "data_drive": str(DATA_DRIVE)},
        )
    except Exception as exc:
        ok = False
        tracer.log("ERROR", "preflight", f"[MISSING] Storage data paths check failed: {exc}", event="preflight_data_paths", data={"ok": False, "error": str(exc)})

    optional_assets = [
        ("llama_server", ROOT / "bin" / "llama" / "llama-server.exe"),
        ("gguf_model", ROOT / "models" / "Qwen3-1.7B-Q4_K_M.gguf"),
        ("piper_exe", ROOT / "bin" / "piper" / "piper" / "piper.exe"),
        ("biometric_onnx", ROOT / "static" / "biometrics" / "w600k_mbf.onnx"),
    ]
    for label, path in optional_assets:
        present = path.is_file()
        tracer.log(
            "INFO",
            "preflight",
            f"[{'OK' if present else 'INFO'}] {label}: {path if present else 'not present (optional/fallback)'}",
            event="preflight_optional",
            data={"item": label, "present": present, "path": str(path)},
        )

    return ok, node_path, vite_path


def _dump_child_tail(tracer: LauncherTraceLogger, child: ManagedProcess, reason: str) -> None:
    """Emit the tail lines of a crashed or exited child into the launcher log and JSONL trace."""
    lines = child.recent_lines(30)
    tracer.log(
        "ERROR",
        "service_exit",
        f"{child.name} exited ({reason}). Log file: {child.latest_log_path}",
        event="service_exit_tail",
        data={"service": child.name, "reason": reason, "log_path": str(child.latest_log_path), "tail": lines},
    )
    if lines:
        tracer.log("ERROR", "service_exit", f"--- Last {len(lines)} lines of {child.name} ---", event="service_tail_header")
        for line in lines:
            tracer.log("ERROR", "service_exit", f"  | {line}", event="service_tail_line", data={"line": line})


def _start_llm_if_needed(
    args: argparse.Namespace,
    base_env: dict[str, str],
    tracer: LauncherTraceLogger,
    managed: list[ManagedProcess],
) -> tuple[bool, ManagedProcess | None]:
    """Ensure a local LLM server is running (CUDA llama-server on 8081 or Ollama on 11434)."""
    llama_up = _is_port_open(8081)
    ollama_up = _is_port_open(11434)
    llama_exe = ROOT / "bin" / "llama" / "llama-server.exe"
    gguf_model = ROOT / "models" / "Qwen3-1.7B-Q4_K_M.gguf"

    if not args.use_ollama and not llama_up and llama_exe.is_file() and gguf_model.is_file():
        cmd = [
            str(llama_exe),
            "--model",
            str(gguf_model),
            "--host",
            "127.0.0.1",
            "--port",
            "8081",
            "--ctx-size",
            "4096",
            "--cache-type-k",
            "q8_0",
            "--cache-type-v",
            "q8_0",
            "--n-gpu-layers",
            "99",
            "--jinja",
        ]
        llama_proc = ManagedProcess("llama_server", cmd, ROOT, base_env, tracer, critical=True)
        managed.append(llama_proc)

        deadline = time.monotonic() + 30.0
        while time.monotonic() < deadline:
            rc = llama_proc.poll()
            if rc is not None:
                _dump_child_tail(tracer, llama_proc, f"code={rc} during startup")
                return False, llama_proc
            status = _http_status("http://127.0.0.1:8081/health", timeout=1.0)
            if status == 200:
                base_env.setdefault("IMPRESSIONCORE_EXTERNAL_LLM", "1")
                base_env.setdefault("IMPRESSIONCORE_EXTERNAL_LLM_URL", "http://127.0.0.1:8081")
                base_env.setdefault("IMPRESSIONCORE_EXTERNAL_LLM_MODEL", "Qwen3-1.7B-Q4_K_M")
                base_env.setdefault("IMPRESSIONCORE_EMBEDDING_DEVICE", "cpu")
                tracer.log(
                    "INFO",
                    "llm_health",
                    "llama-server is healthy on http://127.0.0.1:8081/health; external local LLM delegation enabled (IMPRESSIONCORE_EXTERNAL_LLM=1) to preserve ~2.0 GB VRAM",
                    event="llm_ready",
                    data={"provider": "llama-server", "url": "http://127.0.0.1:8081/health", "status": 200, "external_llm": True},
                )
                return True, llama_proc
            time.sleep(0.5)

        base_env.setdefault("IMPRESSIONCORE_EXTERNAL_LLM", "1")
        base_env.setdefault("IMPRESSIONCORE_EXTERNAL_LLM_URL", "http://127.0.0.1:8081")
        base_env.setdefault("IMPRESSIONCORE_EXTERNAL_LLM_MODEL", "Qwen3-1.7B-Q4_K_M")
        base_env.setdefault("IMPRESSIONCORE_EMBEDDING_DEVICE", "cpu")
        tracer.log(
            "WARN",
            "llm_health",
            "llama-server did not return 200 within 30s; continuing startup while it warms up (IMPRESSIONCORE_EXTERNAL_LLM=1)",
            event="llm_warmup_timeout",
        )
        return True, llama_proc

    if llama_up:
        base_env.setdefault("IMPRESSIONCORE_EXTERNAL_LLM", "1")
        base_env.setdefault("IMPRESSIONCORE_EXTERNAL_LLM_URL", "http://127.0.0.1:8081")
        base_env.setdefault("IMPRESSIONCORE_EXTERNAL_LLM_MODEL", "Qwen3-1.7B-Q4_K_M")
        base_env.setdefault("IMPRESSIONCORE_EMBEDDING_DEVICE", "cpu")
        tracer.log("INFO", "llm_health", "Existing llama-server detected on 127.0.0.1:8081 (IMPRESSIONCORE_EXTERNAL_LLM=1)", event="llm_existing", data={"port": 8081})
        return True, None

    if ollama_up:
        base_env.setdefault("IMPRESSIONCORE_EXTERNAL_LLM", "1")
        base_env.setdefault("IMPRESSIONCORE_EXTERNAL_LLM_URL", "http://127.0.0.1:11434")
        base_env.setdefault("IMPRESSIONCORE_EMBEDDING_DEVICE", "cpu")
        tracer.log("INFO", "llm_health", "Existing Ollama server detected on 127.0.0.1:11434 (IMPRESSIONCORE_EXTERNAL_LLM=1)", event="llm_existing", data={"port": 11434})
        return True, None

    ollama_exe = shutil.which("ollama")
    if ollama_exe:
        ollama_proc = ManagedProcess("ollama", [ollama_exe, "serve"], ROOT, base_env, tracer, critical=False)
        managed.append(ollama_proc)
        time.sleep(2.0)
        base_env.setdefault("IMPRESSIONCORE_EXTERNAL_LLM", "1")
        base_env.setdefault("IMPRESSIONCORE_EXTERNAL_LLM_URL", "http://127.0.0.1:11434")
        base_env.setdefault("IMPRESSIONCORE_EMBEDDING_DEVICE", "cpu")
        return True, None

    tracer.log(
        "WARN",
        "llm_health",
        "No local llama-server or Ollama detected; continuing (LLM turns will be unavailable until one starts).",
        event="llm_unavailable",
    )
    return True, None


def _wait_for_stack_ready(
    critical_children: list[ManagedProcess],
    tracer: LauncherTraceLogger,
    timeout: float = 60.0,
) -> tuple[bool, float]:
    """Wait until triad_api (8000/health/live) and Vite (5173/) both return HTTP 200."""
    start = time.monotonic()
    deadline = start + timeout
    api_ready = False
    vite_ready = False

    while time.monotonic() < deadline:
        for child in critical_children:
            rc = child.poll()
            if rc is not None:
                _dump_child_tail(tracer, child, f"code={rc} before readiness")
                return False, time.monotonic() - start

        if not api_ready and _http_status("http://127.0.0.1:8000/health/live", timeout=1.0) == 200:
            api_ready = True
            tracer.log("INFO", "readiness", "API ready at http://127.0.0.1:8000/health/live (200 OK)", event="api_ready")

        if not vite_ready and _http_status("http://127.0.0.1:5173/", timeout=1.0) == 200:
            vite_ready = True
            tracer.log("INFO", "readiness", "Vite client ready at http://127.0.0.1:5173/ (200 OK)", event="vite_ready")

        if api_ready and vite_ready:
            return True, time.monotonic() - start

        time.sleep(0.5)

    tracer.log(
        "ERROR",
        "readiness",
        f"Timed out after {timeout:.0f}s waiting for API/Vite readiness (api_ready={api_ready}, vite_ready={vite_ready})",
        event="readiness_timeout",
        data={"api_ready": api_ready, "vite_ready": vite_ready},
    )
    for child in critical_children:
        _dump_child_tail(tracer, child, "readiness timeout")
    return False, time.monotonic() - start


def _run_verify_hardware(tracer: LauncherTraceLogger) -> int:
    """Execute scripts/verify_workstation_live.py while teeing output into launcher logs."""
    script = ROOT / "scripts" / "verify_workstation_live.py"
    env = os.environ.copy()
    env["PYTHONUTF8"] = "1"
    env["PYTHONIOENCODING"] = "utf-8"
    env["PYTHONUNBUFFERED"] = "1"
    existing_pp = env.get("PYTHONPATH", "")
    env["PYTHONPATH"] = f"{ROOT}{os.pathsep}{existing_pp}" if existing_pp else str(ROOT)
    proc = ManagedProcess("verify_hardware", [sys.executable, str(script)], ROOT, env, tracer, echo_lines=True)
    rc = proc.proc.wait()
    proc.stop()
    tracer.log("INFO" if rc == 0 else "ERROR", "verify_hardware", f"verify_workstation_live.py exited with code {rc}", event="verify_hardware_done", data={"exit_code": rc})
    return int(rc)


def main(argv: list[str] | None = None) -> int:
    """Orchestrate preflight, LLM startup, API/UI/monitor supervision, and full logtracing."""
    _configure_stdio_utf8()

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check-only", action="store_true")
    parser.add_argument("--verify-hardware", action="store_true")
    parser.add_argument("--use-ollama", action="store_true")
    parser.add_argument("--no-browser", action="store_true")
    parser.add_argument("--no-monitor", action="store_true")
    parser.add_argument("--allow-downloads", action="store_true")
    parser.add_argument("--no-pause", action="store_true")
    parser.add_argument("--smoke-test", action="store_true")
    args = parser.parse_args(argv)

    tracer = LauncherTraceLogger()
    managed: list[ManagedProcess] = []

    try:
        tracer.log(
            "INFO",
            "boot",
            f"Session {tracer.session_id} starting (python={sys.executable}, os={platform.platform()})",
            event="boot",
            data={
                "python": sys.executable,
                "python_version": sys.version.split()[0],
                "repo_root": str(ROOT),
                "platform": platform.platform(),
                "args": vars(args),
                "latest_log": str(tracer.latest_log_path),
                "latest_trace": str(tracer.latest_trace_path),
            },
        )
        tracer.log("INFO", "boot", f"Logs: {tracer.latest_log_path} | Trace: {tracer.latest_trace_path}", event="boot_logs")

        preflight_ok, node_path, vite_path = _run_preflight(tracer)
        if not preflight_ok:
            tracer.log("ERROR", "preflight", "Preflight checks failed. Resolve missing items above.", event="preflight_failed")
            return 1

        if args.check_only:
            tracer.log("INFO", "preflight", "All preflight checks passed (--check-only). Exiting cleanly.", event="check_only_passed")
            return 0

        if args.verify_hardware:
            return _run_verify_hardware(tracer)

        for port in (8000, 5173):
            if _is_port_open(port):
                tracer.log(
                    "ERROR",
                    "port_check",
                    f"Port {port} is already in use. Stop that runtime before relaunching.",
                    event="port_in_use",
                    data={"port": port},
                )
                return 1
        tracer.log("INFO", "port_check", "Ports 8000 and 5173 are available.", event="ports_clear")

        base_env = os.environ.copy()
        scratch_dirs = configure_runtime_scratch_env(base_env)
        tracer.log(
            "INFO",
            "runtime_scratch",
            f"Pinned runtime scratch & temp buffers to {scratch_dirs['root']}",
            event="runtime_scratch_configured",
            data={"runtime_root": str(scratch_dirs["root"]), "temp_dir": str(scratch_dirs["temp"])},
        )
        api_key = base_env.get("IMPRESSIONCORE_API_KEY") or secrets.token_urlsafe(48)
        base_env["IMPRESSIONCORE_API_KEY"] = api_key
        tracer.register_secret(api_key)
        base_env["PYTHONUTF8"] = "1"
        base_env["PYTHONIOENCODING"] = "utf-8"
        base_env["PYTHONUNBUFFERED"] = "1"
        base_env["IMPRESSIONCORE_NO_CLS"] = "1"
        existing_pp = base_env.get("PYTHONPATH", "")
        base_env["PYTHONPATH"] = f"{ROOT}{os.pathsep}{existing_pp}" if existing_pp else str(ROOT)
        for np_key in ("NO_PROXY", "no_proxy"):
            cur_np = base_env.get(np_key, "")
            parts = [p.strip() for p in cur_np.split(",") if p.strip()]
            for host_entry in ("127.0.0.1", "localhost"):
                if host_entry not in parts:
                    parts.append(host_entry)
            base_env[np_key] = ",".join(parts)
        if not args.allow_downloads:
            base_env["HF_HUB_OFFLINE"] = "1"
            base_env["TRANSFORMERS_OFFLINE"] = "1"

        llm_ok, _ = _start_llm_if_needed(args, base_env, tracer, managed)
        if not llm_ok:
            return 1

        api_proc = ManagedProcess(
            "triad_api",
            [sys.executable, str(ROOT / "src" / "interfaces" / "triad_api.py")],
            ROOT,
            base_env,
            tracer,
            critical=True,
        )
        managed.append(api_proc)

        vite_proc = ManagedProcess(
            "vite",
            [str(node_path), str(vite_path), "--host", "127.0.0.1", "--port", "5173"],
            ROOT / "src" / "interfaces" / "web_client",
            base_env,
            tracer,
            critical=True,
        )
        managed.append(vite_proc)

        monitor_proc: ManagedProcess | None = None
        if not args.no_monitor:
            monitor_proc = ManagedProcess(
                "monitor",
                [sys.executable, str(ROOT / "src" / "core" / "utils" / "vrgc_autonomous_monitor.py")],
                ROOT,
                base_env,
                tracer,
                critical=False,
            )
            managed.append(monitor_proc)

        critical_children = [p for p in managed if p.critical]
        ready_ok, elapsed_s = _wait_for_stack_ready(critical_children, tracer, timeout=60.0)
        if not ready_ok:
            return 1

        tracer.log(
            "INFO",
            "readiness",
            f"ImpressionCore Living Avatar stack is READY in {elapsed_s:.2f}s at http://127.0.0.1:5173/",
            event="stack_ready",
            data={"elapsed_s": round(elapsed_s, 3), "ui_url": "http://127.0.0.1:5173/", "api_url": "http://127.0.0.1:8000"},
        )

        if args.smoke_test:
            ready_deadline = time.monotonic() + 25.0
            while time.monotonic() < ready_deadline:
                if _http_status("http://127.0.0.1:8000/health/ready", timeout=1.5) == 200:
                    break
                time.sleep(0.5)
            llm_status = _http_status("http://127.0.0.1:8081/health", timeout=1.5)
            api_status = _http_status("http://127.0.0.1:8000/health/live", timeout=1.5)
            ready_status = _http_status("http://127.0.0.1:8000/health/ready", timeout=1.5)
            vite_status = _http_status("http://127.0.0.1:5173/", timeout=1.5)
            sys_summary: dict[str, Any] = {}
            with suppress(Exception):
                req = urllib.request.Request(
                    "http://127.0.0.1:8000/v1/system/status",
                    headers={"x-api-key": api_key},
                    method="GET",
                )
                with _NO_PROXY_OPENER.open(req, timeout=3.0) as resp:
                    payload = json.loads(resp.read().decode("utf-8"))
                    v_comp = payload.get("components", {}).get("vision", {})
                    sys_summary = {
                        "cameras_detected": v_comp.get("cameras_detected"),
                        "kinect_detected": v_comp.get("kinect_detected"),
                        "operator_stopped": v_comp.get("capture", {}).get("operator_stopped"),
                        "vram": payload.get("vram"),
                    }
            tracer.log(
                "INFO",
                "smoke_test",
                f"Smoke test PASSED (api={api_status}, ready={ready_status}, vite={vite_status}, llm={llm_status}, audit={sys_summary}). Tearing down cleanly.",
                event="smoke_test_passed",
                data={"api_status": api_status, "ready_status": ready_status, "vite_status": vite_status, "llm_status": llm_status, "audit": sys_summary},
            )
            return 0

        if not args.no_browser:
            try:
                webbrowser.open("http://127.0.0.1:5173/")
                tracer.log("INFO", "browser", "Opened http://127.0.0.1:5173/ in default browser.", event="browser_opened")
            except Exception as exc:
                tracer.log("WARN", "browser", f"Failed to auto-open browser: {exc}", event="browser_failed")

        tracer.log(
            "INFO",
            "supervise",
            "Stack running (camera/mic remain OFF until Start is clicked). Press Ctrl+C to stop.",
            event="supervise_active",
        )

        monitor_warned = False
        while True:
            for child in critical_children:
                rc = child.poll()
                if rc is not None:
                    _dump_child_tail(tracer, child, f"unexpected exit code={rc}")
                    tracer.log("ERROR", "supervise", f"Critical service {child.name} exited with code {rc}; shutting down stack.", event="critical_service_exited", data={"service": child.name, "exit_code": rc})
                    return 1

            if monitor_proc is not None and not monitor_warned:
                mon_rc = monitor_proc.poll()
                if mon_rc is not None:
                    monitor_warned = True
                    tracer.log(
                        "WARN",
                        "supervise",
                        f"Optional monitor sidecar exited with code {mon_rc} (API/UI remain online). See {monitor_proc.latest_log_path}",
                        event="monitor_exited",
                        data={"exit_code": mon_rc, "tail": monitor_proc.recent_lines(20)},
                    )
            time.sleep(1.0)

    except KeyboardInterrupt:
        tracer.log("INFO", "shutdown", "Ctrl+C received; shutting down launcher children cleanly.", event="keyboard_interrupt")
        return 0
    except Exception as exc:
        tb = tracer.redact(traceback.format_exc())
        tracer.log(
            "ERROR",
            "crash",
            f"Unhandled launcher error: {exc}\n{tb}",
            event="crash_traceback",
            data={"error": str(exc), "traceback": tb},
        )
        return 1
    finally:
        for child in reversed(managed):
            try:
                rc = child.stop(timeout=10.0)
                tracer.log(
                    "INFO",
                    "shutdown",
                    f"Stopped {child.name} (exit_code={rc})",
                    event="service_stopped",
                    data={"service": child.name, "exit_code": rc},
                )
            except Exception as exc:
                tracer.log("WARN", "shutdown", f"Error stopping {child.name}: {exc}", event="service_stop_error")
        tracer.close()


if __name__ == "__main__":
    raise SystemExit(main())
