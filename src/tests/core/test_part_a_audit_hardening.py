"""Regression tests for VibeAudit Part A pre-build hardening (HW-01, SEC-01, SEC-02, CORR-02, ARCH-01, DOC-01)."""

from __future__ import annotations

import base64
import json
import subprocess
import sys
import time
from pathlib import Path

import cv2
import numpy as np
import pytest
from fastapi.testclient import TestClient

from agent0core.core.llama_cpp_supervisor import LlamaCppSupervisor
from src.core.security.identity.virtual_id_vault import OfficialVirtualIDVault
from src.core.utils.runtime_env import (
    Win32ChildJobGuard,
    assign_process_to_kill_on_close_job,
    configure_runtime_scratch_env,
    prune_directory_ring_buffer,
)
from src.intelligence.lora_adapter_pipeline import _validate_slug
from src.intelligence.voice_cloning_pipeline import SovereignVoiceRegistry, _validate_safe_slug
from src.vision.biometric_encoders import FaceBiometricEncoder, cosine_similarity


def _textured_face_patch(seed: int = 42, size: int = 180) -> np.ndarray:
    rng = np.random.default_rng(seed)
    patch = rng.integers(55, 205, size=(size, size, 3), dtype=np.uint8)
    c = size // 2
    cv2.circle(patch, (c, c), int(size * 0.36), (175, 142, 122), -1)
    cv2.circle(patch, (int(size * 0.38), int(size * 0.42)), 8, (25, 25, 25), -1)
    cv2.circle(patch, (int(size * 0.62), int(size * 0.42)), 8, (25, 25, 25), -1)
    cv2.ellipse(patch, (c, int(size * 0.64)), (22, 10), 0, 0, 180, (68, 48, 58), 3)
    return patch


def test_hw01_runtime_scratch_off_c_drive_and_ring_buffer(tmp_path, monkeypatch):
    """HW-01 & CORR-03: Scratch/temp/Cargo paths route off C:\\ and audio cache evicts oldest files."""
    scratch_root = tmp_path / "g_runtime"
    monkeypatch.setenv("IMPRESSIONCORE_RUNTIME_ROOT", str(scratch_root))
    env: dict[str, str] = {"CARGO_HOME": r"C:\Users\placeholder\.cargo"}
    dirs = configure_runtime_scratch_env(env)

    assert dirs["root"] == scratch_root
    assert env["TEMP"] == str(scratch_root / "temp")
    assert env["TMP"] == str(scratch_root / "temp")
    assert env["CARGO_TARGET_DIR"] == str(scratch_root / "cargo_target")
    assert not env["TEMP"].upper().startswith("C:\\USERS")

    cache_dir = tmp_path / "audio_cache"
    cache_dir.mkdir()
    for idx in range(8):
        wav = cache_dir / f"tts_{1000 + idx}.wav"
        wav.write_bytes(b"RIFF" + b"\x00" * 64)
        ts = time.time() - (20 - idx)
        import os

        os.utime(wav, (ts, ts))

    removed = prune_directory_ring_buffer(cache_dir, pattern="tts_*.wav", max_files=5)
    assert removed == 3
    remaining = sorted(p.name for p in cache_dir.glob("tts_*.wav"))
    assert remaining == ["tts_1003.wav", "tts_1004.wav", "tts_1005.wav", "tts_1006.wav", "tts_1007.wav"]


@pytest.mark.skipif(sys.platform != "win32", reason="Win32 Job Object test applies to Windows hosts")
def test_arch01_win32_job_object_binds_child_process_and_doc01_single_slot():
    """ARCH-01 & DOC-01: Win32 KILL_ON_JOB_CLOSE Job Object binds spawned subprocesses; supervisor defaults to 1 slot."""
    sup = LlamaCppSupervisor()
    assert sup.max_slots == 1

    guard = Win32ChildJobGuard()
    assert guard.active is True
    proc = subprocess.Popen(
        [sys.executable, "-c", "import time; time.sleep(0.2)"],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    try:
        assert assign_process_to_kill_on_close_job(proc) is True
    finally:
        proc.terminate()
        proc.wait(timeout=3)


def test_sec01_dotdot_slug_traversal_and_voice_source_confinement(tmp_path):
    """SEC-01: '.' and '..' slugs are rejected and SovereignVoiceRegistry confines source files & extensions."""
    for bad in ("", ".", "..", "...", "../etc", "a..b", ".hidden", "-dash"):
        with pytest.raises(ValueError):
            _validate_safe_slug(bad, "speaker_name")
        with pytest.raises(ValueError):
            _validate_slug(bad, "adapter_name")

    assert _validate_safe_slug("kirk_voice_v1", "speaker_name") == "kirk_voice_v1"

    allowed_dir = tmp_path / "allowed_voices"
    allowed_dir.mkdir()
    outside_dir = tmp_path / "outside_secrets"
    outside_dir.mkdir()

    reg = SovereignVoiceRegistry(allowed_dir, allowed_source_roots=[allowed_dir])

    secret_db = outside_dir / "vault.onnx"
    secret_cfg = outside_dir / "vault.onnx.json"
    secret_db.write_bytes(b"SECRET_DB_BYTES")
    secret_cfg.write_text(json.dumps({"audio": {"sample_rate": 22050}, "phoneme_type": "espeak"}), encoding="utf-8")

    with pytest.raises(ValueError, match="outside allowed directories"):
        reg.validate_and_register_piper_voice(secret_db, secret_cfg, voice_name="stolen")

    bad_ext = allowed_dir / "vault.sqlite3"
    bad_ext.write_bytes(b"SQLITE3")
    good_cfg = allowed_dir / "good.onnx.json"
    good_cfg.write_text(json.dumps({"audio": {"sample_rate": 22050}, "phoneme_type": "espeak"}), encoding="utf-8")

    with pytest.raises(ValueError, match=r"\.onnx extension"):
        reg.validate_and_register_piper_voice(bad_ext, good_cfg, voice_name="badext")


def test_corr02_face_roi_cropping_background_invariance():
    """CORR-02: Cropping face bbox from 640x480 room frames prevents background drift in 512-D embeddings."""
    enc = FaceBiometricEncoder()
    face = _textured_face_patch(seed=19, size=180)

    room_dark = np.full((480, 640, 3), 15, dtype=np.uint8)
    room_bright = np.full((480, 640, 3), 240, dtype=np.uint8)
    cv2.rectangle(room_bright, (0, 0), (639, 479), (20, 220, 40), 25)

    bbox = [230, 150, 180, 180]
    room_dark[150:330, 230:410] = face
    room_bright[150:330, 230:410] = face

    emb_dark = enc.encode(room_dark, bbox=bbox)
    emb_bright = enc.encode(room_bright, bbox=bbox)
    assert emb_dark.get("face_cropped") is True
    assert emb_bright.get("face_cropped") is True
    assert cosine_similarity(emb_dark["embedding"], emb_bright["embedding"]) > 0.96


def test_sec02_rejects_client_liveness_bypass_and_enforces_multimodal_verify(tmp_path, monkeypatch):
    """SEC-02: Client liveness_passed=True cannot bypass liveness, and Face+Voice DIDs reject Face-only verify."""
    orig_stdout, orig_stderr = sys.stdout, sys.stderr
    try:
        from agent0core.config import default_config as agent_config
        from src.interfaces import triad_api
        from src.interfaces.routes import identity as identity_route

        voices_dir = tmp_path / "voices"
        monkeypatch.setattr(agent_config, "api_key", "part-a-secret")
        monkeypatch.setattr(triad_api, "initialize_runtime", lambda: None)
        monkeypatch.setattr(triad_api.api_state, "virtual_id_vault", OfficialVirtualIDVault(tmp_path / "vault.db"))
        monkeypatch.setattr(
            triad_api.api_state,
            "voice_registry",
            SovereignVoiceRegistry(voices_dir, allowed_source_roots=[voices_dir]),
        )
        monkeypatch.setattr(identity_route, "_DEFAULT_VOICE_DATASETS_DIR", tmp_path / "voice_ds")

        headers = {"X-API-Key": "part-a-secret"}
        face_img = _textured_face_patch(seed=77, size=220)
        _, png_buf = cv2.imencode(".png", face_img)
        img_b64 = base64.b64encode(png_buf.tobytes()).decode("ascii")

        t = np.arange(24000, dtype=np.float32) / 16000.0
        pcm_b64 = base64.b64encode((np.sin(2.0 * np.pi * 185.0 * t) * 15000).astype(np.int16).tobytes()).decode("ascii")

        with TestClient(triad_api.app) as client:
            # 1. Raw vector + client liveness_passed=True MUST fail closed (403)
            raw_vec = [0.05] * 512
            bypass_attempt = client.post(
                "/v1/identity/enroll",
                headers=headers,
                json={"subject_name": "Attacker", "face_embedding": raw_vec, "liveness_passed": True},
            )
            assert bypass_attempt.status_code == 403

            # 2. Blank flat image + liveness_passed=True MUST fail passive liveness (403)
            blank = np.full((220, 220, 3), 120, dtype=np.uint8)
            _, blank_png = cv2.imencode(".png", blank)
            blank_b64 = base64.b64encode(blank_png.tobytes()).decode("ascii")
            flat_img_attempt = client.post(
                "/v1/identity/enroll",
                headers=headers,
                json={"subject_name": "FlatPhoto", "image_b64": blank_b64, "liveness_passed": True},
            )
            assert flat_img_attempt.status_code == 403

            # 3. '..' speaker_name traversal on /v1/voice/gcp/plan MUST fail with 400
            trav_plan = client.post(
                "/v1/voice/gcp/plan",
                headers=headers,
                json={"project_id": "ic-proj", "bucket_uri": "gs://ic-bkt", "speaker_name": ".."},
            )
            assert trav_plan.status_code == 400

            # 4. Enroll multimodal (Face + Voice) via active challenge
            chal = client.post("/v1/identity/challenge", headers=headers, json={"subject_hint": "Kirk"}).json()
            enrolled = client.post(
                "/v1/identity/enroll",
                headers=headers,
                json={
                    "subject_name": "Kirk LaSalle",
                    "image_b64": img_b64,
                    "audio_pcm16_b64": pcm_b64,
                    "challenge_id": chal["challenge_id"],
                    "observed_poses": chal["pose_sequence"],
                    "spoken_transcript": chal["spoken_phrase"],
                },
            )
            assert enrolled.status_code == 200
            did = enrolled.json()["did"]

            # 5. Face-only verification on a Face+Voice DID MUST reject single-factor downgrade
            face_only = client.post(
                "/v1/identity/verify",
                headers=headers,
                json={"did": did, "image_b64": img_b64},
            )
            assert face_only.status_code == 200
            assert face_only.json()["verified"] is False
            assert face_only.json()["reason"] == "missing_enrolled_voiceprint"

            # 6. Full Face + Voice verification succeeds at sovereign_multimodal tier
            full_multimodal = client.post(
                "/v1/identity/verify",
                headers=headers,
                json={"did": did, "image_b64": img_b64, "audio_pcm16_b64": pcm_b64},
            )
            assert full_multimodal.status_code == 200
            body = full_multimodal.json()
            assert body["verified"] is True
            assert body["assurance_tier"] == "sovereign_multimodal"
    finally:
        sys.stdout = orig_stdout
        sys.stderr = orig_stderr
