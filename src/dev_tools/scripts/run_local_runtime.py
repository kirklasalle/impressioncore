"""Run the loopback sensory API/UI with a shared, memory-only service credential and launcher logtracing."""

from __future__ import annotations

import argparse
import os
import secrets
import shutil
import socket
import subprocess
import sys
import time
from contextlib import suppress
from datetime import datetime
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
LOCAL_RUNTIME_LOG = ROOT / "logs" / "launcher" / "local_runtime_latest.log"
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))


def _log(log_fp, level: str, message: str) -> None:
    stamp = datetime.now().strftime("%Y-%m-%d %H:%M:%S.%f")[:-3]
    line = f"[{stamp}] [{level}] {message}"
    stream = sys.stderr if level == "ERROR" else sys.stdout
    try:
        print(line, file=stream, flush=True)
    except UnicodeEncodeError:
        enc = getattr(stream, "encoding", None) or "ascii"
        print(line.encode(enc, errors="replace").decode(enc, errors="replace"), file=stream, flush=True)
    if log_fp is not None:
        log_fp.write(line + "\n")
        log_fp.flush()


def main() -> int:
    """Supervise only this launcher's children; never stop an existing service."""
    for stream in (sys.stdout, sys.stderr):
        if hasattr(stream, "reconfigure"):
            with suppress(Exception):
                stream.reconfigure(encoding="utf-8", errors="replace")

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--allow-downloads", action="store_true")
    parser.add_argument("--monitor", action="store_true")
    args = parser.parse_args()

    LOCAL_RUNTIME_LOG.parent.mkdir(parents=True, exist_ok=True)
    with open(LOCAL_RUNTIME_LOG, "w", encoding="utf-8", buffering=1) as log_fp:
        for port in (8000, 5173):
            with socket.socket() as connection:
                if connection.connect_ex(("127.0.0.1", port)) == 0:
                    _log(log_fp, "ERROR", f"Port {port} is already in use. Stop that specific runtime before relaunching.")
                    return 1

        node = shutil.which("node")
        vite = ROOT / "src" / "interfaces" / "web_client" / "node_modules" / "vite" / "bin" / "vite.js"
        if not node or not vite.is_file():
            _log(log_fp, "ERROR", "Node.js or the installed frontend Vite dependency is missing. Restore the frontend dependencies first.")
            return 1

        env = os.environ.copy()
        env["IMPRESSIONCORE_API_KEY"] = env.get("IMPRESSIONCORE_API_KEY") or secrets.token_urlsafe(48)
        env["PYTHONUTF8"] = "1"
        env["PYTHONIOENCODING"] = "utf-8"
        env["PYTHONUNBUFFERED"] = "1"
        env["IMPRESSIONCORE_NO_CLS"] = "1"
        existing_pp = env.get("PYTHONPATH", "")
        env["PYTHONPATH"] = f"{ROOT}{os.pathsep}{existing_pp}" if existing_pp else str(ROOT)
        for np_key in ("NO_PROXY", "no_proxy"):
            cur_np = env.get(np_key, "")
            parts = [p.strip() for p in cur_np.split(",") if p.strip()]
            for host_entry in ("127.0.0.1", "localhost"):
                if host_entry not in parts:
                    parts.append(host_entry)
            env[np_key] = ",".join(parts)
        if not args.allow_downloads:
            env["HF_HUB_OFFLINE"] = "1"
            env["TRANSFORMERS_OFFLINE"] = "1"

        specs: list[tuple[str, list[str], Path, bool]] = [
            ("triad_api", [sys.executable, str(ROOT / "src" / "interfaces" / "triad_api.py")], ROOT, True),
            ("vite", [node, str(vite), "--host", "127.0.0.1", "--port", "5173"], ROOT / "src" / "interfaces" / "web_client", True),
        ]
        if args.monitor:
            specs.append(("monitor", [sys.executable, str(ROOT / "src" / "core" / "utils" / "vrgc_autonomous_monitor.py")], ROOT, False))

        children: list[tuple[str, subprocess.Popen, bool]] = []
        try:
            for name, command, cwd, critical in specs:
                proc = subprocess.Popen(command, cwd=cwd, env=env)
                children.append((name, proc, critical))
                _log(log_fp, "INFO", f"Started {name} (PID {proc.pid}, critical={critical})")

            _log(log_fp, "INFO", "Local runtime: http://127.0.0.1:5173 (capture is off until explicitly started)")
            monitor_warned = False
            while True:
                for name, child, critical in children:
                    rc = child.poll()
                    if rc is not None:
                        if critical:
                            _log(log_fp, "ERROR", f"Critical service {name} (PID {child.pid}) exited with code {rc}; stopping remaining children.")
                            return 1
                        if not monitor_warned:
                            monitor_warned = True
                            _log(log_fp, "WARN", f"Optional sidecar {name} (PID {child.pid}) exited with code {rc}; API/UI remain running.")
                time.sleep(1)
        except KeyboardInterrupt:
            _log(log_fp, "INFO", "Ctrl+C received; stopping local runtime children.")
            return 0
        finally:
            for _, child, _ in children:
                if child.poll() is None:
                    child.terminate()
            for _, child, _ in children:
                try:
                    child.wait(timeout=15)
                except subprocess.TimeoutExpired:
                    child.kill()
                    child.wait()


if __name__ == "__main__":
    raise SystemExit(main())
