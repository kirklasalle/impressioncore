"""Tests for launcher logtracing, secret redaction, and Windows console safety."""

from __future__ import annotations

import io
import json
import os
import sys
import threading
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

from src.core.utils.vrgc_autonomous_monitor import VRGCSimpleMonitor
from src.dev_tools.scripts.launch_living_avatar import (
    LauncherTraceLogger,
    ManagedProcess,
    _http_status,
    redact_secrets,
)
from src.dev_tools.scripts.launch_living_avatar import (
    main as launcher_main,
)
from src.interfaces.triad_api import ConsoleLogger


def test_tracer_writes_log_and_jsonl(tmp_path: Path) -> None:
    tracer = LauncherTraceLogger(log_dir=tmp_path, session_id="unit_01")
    tracer.log("INFO", "boot", "Launcher initialized", event="boot", data={"pid": 1234})
    tracer.close()

    for rel in (
        "launcher_unit_01.log",
        "launcher_latest.log",
        "launcher_trace_unit_01.jsonl",
        "launcher_trace_latest.jsonl",
    ):
        assert (tmp_path / rel).is_file()

    log_text = (tmp_path / "launcher_latest.log").read_text(encoding="utf-8")
    assert "[INFO] [boot] Launcher initialized" in log_text

    records = [
        json.loads(line)
        for line in (tmp_path / "launcher_trace_latest.jsonl").read_text(encoding="utf-8").splitlines()
        if line.strip()
    ]
    assert len(records) == 1
    assert records[0]["event"] == "boot"
    assert records[0]["session_id"] == "unit_01"
    assert records[0]["data"]["pid"] == 1234


def test_secret_redaction_scrubs_api_key_everywhere(tmp_path: Path) -> None:
    secret = "secret_key_for_unit_test_do_not_leak_999"
    tracer = LauncherTraceLogger(log_dir=tmp_path, session_id="sec_01")
    tracer.register_secret(secret)
    tracer.log(
        "INFO",
        "service_start",
        f"Authorization: Bearer {secret} x-api-key={secret} IMPRESSIONCORE_API_KEY={secret}",
        event="cmd",
        data={
            "IMPRESSIONCORE_API_KEY": secret,
            "cmd": ["python", f"--token={secret}"],
            "nested": {"authorization": f"Bearer {secret}"},
        },
    )
    tracer.close()

    assert secret not in redact_secrets(f"token {secret}", (secret,))
    for fname in ("launcher_latest.log", "launcher_trace_latest.jsonl"):
        content = (tmp_path / fname).read_text(encoding="utf-8")
        assert secret not in content
        assert "[REDACTED]" in content


def test_managed_process_captures_output_and_exit_code(tmp_path: Path) -> None:
    tracer = LauncherTraceLogger(log_dir=tmp_path, session_id="proc_01")
    cmd = [
        sys.executable,
        "-c",
        "import sys; print('line one'); print('line two err', file=sys.stderr); sys.exit(7)",
    ]
    proc = ManagedProcess("dummy_svc", cmd, tmp_path, os.environ.copy(), tracer)
    rc = proc.proc.wait(timeout=10)
    proc.stop()
    tracer.close()

    assert rc == 7
    tail = proc.recent_lines(10)
    joined_tail = "\n".join(tail)
    assert "line one" in joined_tail
    assert "line two err" in joined_tail

    svc_log = (tmp_path / "dummy_svc_latest.log").read_text(encoding="utf-8")
    assert "line one" in svc_log
    assert "line two err" in svc_log


def test_launcher_check_only_exits_zero_and_writes_trace() -> None:
    rc = launcher_main(["--check-only", "--no-pause"])
    assert rc == 0

    latest_trace = Path("logs/launcher/launcher_trace_latest.jsonl")
    assert latest_trace.is_file()
    events = [
        json.loads(line)["event"]
        for line in latest_trace.read_text(encoding="utf-8").splitlines()
        if line.strip()
    ]
    assert "boot" in events
    assert "check_only_passed" in events


def test_console_logger_survives_cp1252_emoji(tmp_path: Path) -> None:
    raw_buf = io.BytesIO()
    cp1252_stream = io.TextIOWrapper(raw_buf, encoding="cp1252", errors="strict")

    orig_stdout = sys.stdout
    orig_stderr = sys.stderr
    log_file = tmp_path / "triad_console.log"
    try:
        sys.stdout = cp1252_stream
        sys.stderr = cp1252_stream
        logger = ConsoleLogger(str(log_file))
        logger.write("Launcher emoji test 🚀 ✅ \n")
        logger.flush()
        logger.log.close()
    finally:
        sys.stdout = orig_stdout
        sys.stderr = orig_stderr

    written = log_file.read_text(encoding="utf-8")
    assert "🚀" in written
    decoded_console = raw_buf.getvalue().decode("cp1252")
    assert "Launcher emoji test" in decoded_console


def test_monitor_clear_screen_noop_when_disabled(monkeypatch) -> None:
    monkeypatch.setenv("IMPRESSIONCORE_NO_CLS", "1")
    called = []
    monkeypatch.setattr(os, "system", lambda cmd: called.append(cmd) or 0)
    monitor = VRGCSimpleMonitor()
    monitor.clear_screen()
    assert called == []


def test_http_status_bypasses_env_http_proxy(monkeypatch) -> None:
    class _Handler(BaseHTTPRequestHandler):
        def do_GET(self) -> None:
            self.send_response(200)
            self.end_headers()
            self.wfile.write(b"ok")

        def log_message(self, format: str, *args: object) -> None:
            return

    server = HTTPServer(("127.0.0.1", 0), _Handler)
    port = server.server_address[1]
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        monkeypatch.setenv("HTTP_PROXY", "http://127.0.0.1:1")
        monkeypatch.setenv("http_proxy", "http://127.0.0.1:1")
        assert _http_status(f"http://127.0.0.1:{port}/health", timeout=2.0) == 200
    finally:
        server.shutdown()
        server.server_close()

