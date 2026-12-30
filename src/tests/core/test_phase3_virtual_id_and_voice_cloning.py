"""Phase 3 tests: 3D Depth Anti-Spoofing Veto, Windows DPAPI + AES-GCM Virtual ID Vault, and Piper Voice Cloning."""

from __future__ import annotations

import base64
import json
import sqlite3
import subprocess
import sys
import wave
from pathlib import Path

import cv2
import numpy as np
import pytest
from fastapi.testclient import TestClient

from src.core.security.identity.virtual_id_vault import (
    OfficialVirtualIDVault,
    WindowsDPAPISealer,
    verify_provenance_manifest,
)
from src.intelligence.tts_service import TTSService
from src.intelligence.voice_cloning_pipeline import (
    SovereignVoiceRegistry,
    VoiceDatasetCurator,
    build_gcp_piper_training_plan,
)
from src.orchestrator.liveness_detector import ActiveChallengeManager, LivenessDetector
from src.vision.biometric_encoders import (
    FaceBiometricEncoder,
    VoiceprintEncoder,
    cosine_similarity,
)


def _synthetic_face_image(seed: int = 7) -> np.ndarray:
    rng = np.random.default_rng(seed)
    img = rng.integers(40, 210, size=(240, 240, 3), dtype=np.uint8)
    cv2.circle(img, (120, 120), 80, (180, 140, 120), -1)
    cv2.circle(img, (90, 100), 10, (30, 30, 30), -1)
    cv2.circle(img, (150, 100), 10, (30, 30, 30), -1)
    cv2.ellipse(img, (120, 155), (28, 12), 0, 0, 180, (70, 50, 60), 3)
    return img


def test_depth_anti_spoofing_hard_veto_and_active_challenge():
    """Flat photos and tilted flat screens are hard-vetoed even with high RGB scores; convex D13P3 face passes."""
    det = LivenessDetector(enable_depth=True)
    rgb = _synthetic_face_image()

    # 1. Flat photo surface -> hard veto
    flat_depth = np.full((240, 320), 1100, dtype=np.uint16)
    res_flat = det.check_liveness(rgb, (20, 20, 200, 200), depth_frame=flat_depth)
    assert res_flat.depth_veto is True
    assert res_flat.is_live is False
    assert res_flat.confidence <= 0.15

    # 2. Tilted flat screen (plane gradient, zero curvature) -> ALSO hard-vetoed by plane residual fit
    yy, xx = np.meshgrid(np.linspace(-1.0, 1.0, 240), np.linspace(-1.0, 1.0, 320), indexing="ij")
    tilted_plane = (1100.0 + 95.0 * xx + 70.0 * yy).astype(np.uint16)
    res_tilted = det.check_liveness(rgb, (20, 20, 200, 200), depth_frame=tilted_plane)
    assert res_tilted.depth_veto is True
    assert res_tilted.is_live is False

    # 3. Convex 3D face relief encoded in Kinect v1 D13P3 bit-shifted uint16 (<< 3) on 320x240 grid
    face_3d_mm = 1100.0 - 95.0 * np.exp(-((xx * 2.2) ** 2 + (yy * 2.0) ** 2))
    d13p3 = (face_3d_mm.astype(np.uint16) << 3)
    score, residual_mm, veto, reason = det.analyze_depth_surface(d13p3, (120, 120, 400, 360), frame_shape=(480, 640))
    assert veto is False
    assert reason is None
    assert residual_mm is not None and residual_mm > 5.0
    assert score >= 0.7

    # ActiveChallengeManager single-use nonce validation
    mgr = ActiveChallengeManager(ttl_seconds=30.0)
    chal = mgr.issue_challenge("kirk")
    bad = mgr.verify_challenge(chal["challenge_id"], observed_poses=["wrong"], spoken_transcript=chal["spoken_phrase"])
    assert bad["passed"] is False

    chal2 = mgr.issue_challenge("kirk")
    ok = mgr.verify_challenge(
        chal2["challenge_id"],
        observed_poses=chal2["pose_sequence"],
        spoken_transcript=f"Ready {chal2['spoken_phrase']} now",
    )
    assert ok["passed"] is True
    replay = mgr.verify_challenge(
        chal2["challenge_id"],
        observed_poses=chal2["pose_sequence"],
        spoken_transcript=chal2["spoken_phrase"],
    )
    assert replay["passed"] is False
    assert replay["reason"] == "challenge_already_used"


def test_biometric_encoders_face_and_voice():
    """FaceBiometricEncoder (512-D) and VoiceprintEncoder (192-D) discriminate self vs impostor."""
    face_enc = FaceBiometricEncoder()
    img_a = _synthetic_face_image(seed=11)
    img_b = np.zeros((240, 240, 3), dtype=np.uint8)
    cv2.rectangle(img_b, (40, 40), (200, 200), (220, 90, 40), 4)

    emb_a1 = face_enc.encode(img_a)
    emb_a2 = face_enc.encode(cv2.GaussianBlur(img_a, (3, 3), 0))
    emb_b = face_enc.encode(img_b)
    assert emb_a1["dim"] == 512
    assert cosine_similarity(emb_a1["embedding"], emb_a2["embedding"]) > cosine_similarity(
        emb_a1["embedding"], emb_b["embedding"]
    )

    voice_enc = VoiceprintEncoder()
    t = np.arange(16000, dtype=np.float32) / 16000.0
    # Modulated formant speech-like signals (stationary unmodulated tones cancel under Kaldi CMVN)
    pcm_self = (
        (0.5 * np.sin(2.0 * np.pi * (120.0 + 25.0 * np.sin(2.0 * np.pi * 3.0 * t)) * t)
         + 0.3 * np.sin(2.0 * np.pi * (500.0 + 120.0 * np.sin(2.0 * np.pi * 5.0 * t)) * t))
        * (0.5 + 0.5 * np.sin(2.0 * np.pi * 4.0 * t))
        * 18000.0
    ).astype(np.int16)
    pcm_other = (
        (0.5 * np.sin(2.0 * np.pi * (240.0 + 40.0 * np.sin(2.0 * np.pi * 6.0 * t)) * t)
         + 0.3 * np.sin(2.0 * np.pi * (1400.0 + 300.0 * np.sin(2.0 * np.pi * 2.0 * t)) * t))
        * (0.5 + 0.5 * np.sin(2.0 * np.pi * 7.0 * t))
        * 18000.0
    ).astype(np.int16)

    vp_self = voice_enc.encode_pcm16(pcm_self.tobytes())
    vp_other = voice_enc.encode_pcm16(pcm_other.tobytes())
    assert vp_self["dim"] in {192, 256}
    assert cosine_similarity(vp_self["embedding"], vp_self["embedding"]) == pytest.approx(1.0, abs=1e-4)
    assert cosine_similarity(vp_self["embedding"], vp_other["embedding"]) < 0.85


def test_virtual_id_vault_dpapi_aes_gcm_ed25519_and_erasure(tmp_path):
    """Virtual ID Vault seals keys via Windows DPAPI, encrypts templates via AES-256-GCM, signs did:key, and erases cleanly."""
    sealer = WindowsDPAPISealer()
    if sys.platform == "win32":
        assert sealer.sealing_method == "windows_dpapi"
    secret_bytes = b"sovereign-32-byte-secret-material"
    assert sealer.unprotect(sealer.protect(secret_bytes)) == secret_bytes

    db_path = tmp_path / "vault.db"
    vault = OfficialVirtualIDVault(db_path)

    face_vec = FaceBiometricEncoder().encode(_synthetic_face_image(seed=3))["embedding"]
    t = np.arange(16000, dtype=np.float32) / 16000.0
    voice_pcm = (np.sin(2.0 * np.pi * 180.0 * t) * 16000).astype(np.int16).tobytes()
    voice_vec = VoiceprintEncoder().encode_pcm16(voice_pcm)["embedding"]

    with pytest.raises(ValueError, match="depth anti-spoofing veto"):
        vault.enroll_identity("Kirk", face_embedding=face_vec, depth_veto=True)

    enrolled = vault.enroll_identity(
        "Kirk LaSalle",
        face_embedding=face_vec,
        voiceprint=voice_vec,
        avatar_mesh_sha256="a" * 64,
        voice_model_sha256="b" * 64,
        uks_namespace="kirk_home",
    )
    did = enrolled["did"]
    assert did.startswith("did:key:z")
    manifest = enrolled["manifest"]
    assert verify_provenance_manifest(manifest)["valid"] is True

    # Tampering manifest must invalidate Ed25519 signature
    tampered = dict(manifest)
    tampered["subject_name"] = "Impostor"
    assert verify_provenance_manifest(tampered)["valid"] is False

    # Verify raw SQLite storage has NO plaintext embedding or raw private key
    conn = sqlite3.connect(str(db_path))
    row = conn.execute("SELECT template_ciphertext, manifest_json FROM identities WHERE did = ?", (did,)).fetchone()
    conn.close()
    assert b"face_embedding" not in bytes(row[0])
    assert b"kirk_home" not in bytes(row[0])

    # Biometric verification & anti-spoofing gates
    ok_res = vault.verify_identity(did, face_embedding=face_vec, voiceprint=voice_vec)
    assert ok_res["verified"] is True
    assert ok_res["face_similarity"] > 0.99

    veto_res = vault.verify_identity(did, face_embedding=face_vec, depth_veto=True)
    assert veto_res["verified"] is False
    assert veto_res["reason"] == "depth_anti_spoofing_veto"

    impostor_vec = [-x for x in face_vec]
    bad_res = vault.verify_identity(did, face_embedding=impostor_vec)
    assert bad_res["verified"] is False

    updated = vault.update_provenance_hashes(did, voice_model_sha256="c" * 64)
    assert updated["voice_model_sha256"] == "c" * 64
    assert verify_provenance_manifest(updated)["valid"] is True

    # Law 6 right-to-erasure
    assert vault.revoke_identity(did) is True
    revoked_check = vault.verify_identity(did, face_embedding=face_vec)
    assert revoked_check["verified"] is False
    assert revoked_check["reason"] == "identity_revoked"


def test_voice_cloning_dataset_curator_gcp_plan_and_dry_run_cli(tmp_path):
    """VoiceDatasetCurator filters DOA/noise, resamples 22.05 kHz WAV, plans GCP Spot run, and activates Piper ONNX."""
    ds_dir = tmp_path / "ds"
    curator = VoiceDatasetCurator(ds_dir, speaker_name="kirk_voice")

    t = np.arange(32000, dtype=np.float32) / 16000.0  # 2.0s @ 16kHz
    clean_pcm = (np.sin(2.0 * np.pi * 210.0 * t) * 14000).astype(np.int16).tobytes()
    silent_pcm = np.zeros(32000, dtype=np.int16).tobytes()
    short_pcm = clean_pcm[:8000]  # 0.25s

    assert curator.add_clip(silent_pcm, "Quiet clip")["reason"] == "clip_too_quiet"
    assert curator.add_clip(short_pcm, "Too short")["reason"] == "clip_too_short"
    assert (
        curator.add_clip(clean_pcm, "Wrong speaker", doa_deg=42.0, target_doa_deg=0.0)["reason"]
        == "off_axis_background_speaker"
    )

    accepted = curator.add_clip(clean_pcm, "ImpressionCore online and ready.", doa_deg=4.0, target_doa_deg=0.0)
    assert accepted["accepted"] is True
    wav_out = ds_dir / "wavs" / "clip_0001.wav"
    assert wav_out.exists()
    with wave.open(str(wav_out), "rb") as wf:
        assert wf.getframerate() == 22050
        assert wf.getnchannels() == 1
    assert "clip_0001|ImpressionCore online and ready." in (ds_dir / "metadata.csv").read_text(encoding="utf-8")

    plan = build_gcp_piper_training_plan(
        project_id="ic-gcp-project",
        bucket_uri="gs://ic-voices",
        speaker_name="kirk_voice",
        dataset_dir=ds_dir,
        max_run_hours=3,
    )
    assert plan["provisioning_model"] == "SPOT"
    assert plan["max_run_duration_s"] == 10800

    # Dry-run CLI verification
    out_dir = tmp_path / "gcp_out"
    proc = subprocess.run(
        [
            sys.executable,
            r"d:\Projects\impressioncore\scripts\gcp_train_piper_voice.py",
            "--dataset-dir",
            str(ds_dir),
            "--output-dir",
            str(out_dir),
            "--speaker-name",
            "kirk_voice",
            "--dry-run",
        ],
        capture_output=True,
        text=True,
        check=False,
    )
    assert proc.returncode == 0, proc.stderr
    assert (out_dir / "voice_training_plan.json").exists()

    # Register & activate local zero-VRAM Piper ONNX voice on TTSService
    src_onnx = tmp_path / "kirk_voice.onnx"
    src_cfg = tmp_path / "kirk_voice.onnx.json"
    src_onnx.write_bytes(b"PIPER_ONNX_PLACEHOLDER")
    src_cfg.write_text(
        json.dumps({"audio": {"sample_rate": 22050}, "phoneme_type": "espeak", "num_symbols": 256}),
        encoding="utf-8",
    )
    reg = SovereignVoiceRegistry(tmp_path / "voices")
    rec = reg.validate_and_register_piper_voice(src_onnx, src_cfg, voice_name="kirk_voice")
    tts = TTSService()
    act = reg.activate_on_tts(tts, rec)
    assert act["activated"] is True
    assert tts.piper_model.endswith("kirk_voice.onnx")


def test_identity_and_voice_api_routes(tmp_path, monkeypatch):
    """REST /v1/identity/* and /v1/voice/* enforce auth, depth veto, DID manifest verify, and voice activation."""
    orig_stdout, orig_stderr = sys.stdout, sys.stderr
    try:
        from agent0core.config import default_config as agent_config
        from src.interfaces import triad_api
        from src.interfaces.routes import identity as identity_route

        monkeypatch.setattr(agent_config, "api_key", "identity-secret-key")
        monkeypatch.setattr(triad_api, "initialize_runtime", lambda: None)
        monkeypatch.setattr(triad_api.api_state, "virtual_id_vault", OfficialVirtualIDVault(tmp_path / "api_vault.db"))
        monkeypatch.setattr(triad_api.api_state, "voice_registry", SovereignVoiceRegistry(tmp_path / "api_voices"))
        monkeypatch.setattr(identity_route, "_DEFAULT_VOICE_DATASETS_DIR", tmp_path / "api_datasets")

        rgb = _synthetic_face_image(seed=21)
        ok_enc, png_buf = cv2.imencode(".png", rgb)
        assert ok_enc
        img_b64 = base64.b64encode(png_buf.tobytes()).decode("ascii")
        flat_depth_b64 = base64.b64encode(np.full((120, 120), 1100, dtype=np.uint16).tobytes()).decode("ascii")

        with TestClient(triad_api.app) as client:
            assert client.get("/v1/identity/status").status_code == 401
            headers = {"X-API-Key": "identity-secret-key"}

            st = client.get("/v1/identity/status", headers=headers)
            assert st.status_code == 200
            assert "key_protection" in st.json()

            # Flat depth fails closed with 403
            veto_resp = client.post(
                "/v1/identity/enroll",
                headers=headers,
                json={"subject_name": "Spoof", "image_b64": img_b64, "depth_b64": flat_depth_b64, "depth_shape": [120, 120]},
            )
            assert veto_resp.status_code == 403

            # Active challenge + face image enrollment succeeds
            chal = client.post("/v1/identity/challenge", headers=headers, json={"subject_hint": "Kirk"}).json()
            enroll_resp = client.post(
                "/v1/identity/enroll",
                headers=headers,
                json={
                    "subject_name": "Kirk",
                    "image_b64": img_b64,
                    "challenge_id": chal["challenge_id"],
                    "observed_poses": chal["pose_sequence"],
                    "spoken_transcript": chal["spoken_phrase"],
                },
            )
            assert enroll_resp.status_code == 200
            did = enroll_resp.json()["did"]
            manifest = enroll_resp.json()["manifest"]

            ver = client.post("/v1/identity/verify", headers=headers, json={"did": did, "image_b64": img_b64})
            assert ver.status_code == 200
            assert ver.json()["verified"] is True

            mver = client.post("/v1/identity/manifest/verify", headers=headers, json={"manifest": manifest})
            assert mver.json()["valid"] is True

            t = np.arange(24000, dtype=np.float32) / 16000.0
            pcm_b64 = base64.b64encode((np.sin(2.0 * np.pi * 195.0 * t) * 14000).astype(np.int16).tobytes()).decode("ascii")
            clip_resp = client.post(
                "/v1/voice/dataset/clip",
                headers=headers,
                json={"speaker_name": "kirk", "transcript": "Sovereign voice active.", "audio_pcm16_b64": pcm_b64},
            )
            assert clip_resp.status_code == 200
            assert clip_resp.json()["accepted"] is True

            plan_resp = client.post(
                "/v1/voice/gcp/plan",
                headers=headers,
                json={"project_id": "ic-proj", "bucket_uri": "gs://ic-bucket", "speaker_name": "kirk"},
            )
            assert plan_resp.status_code == 200
            assert plan_resp.json()["provisioning_model"] == "SPOT"

            onnx_file = tmp_path / "k.onnx"
            cfg_file = tmp_path / "k.onnx.json"
            onnx_file.write_bytes(b"ONNX_DATA")
            cfg_file.write_text(json.dumps({"audio": {"sample_rate": 22050}, "phoneme_type": "espeak"}), encoding="utf-8")
            act_resp = client.post(
                "/v1/voice/activate",
                headers=headers,
                json={"voice_name": "kirk", "onnx_path": str(onnx_file), "config_json_path": str(cfg_file), "did": did},
            )
            assert act_resp.status_code == 200
            assert act_resp.json()["status"] == "ACTIVATED"

            rev = client.delete(f"/v1/identity/{did}", headers=headers)
            assert rev.status_code == 200
            assert rev.json()["status"] == "REVOKED"
    finally:
        sys.stdout = orig_stdout
        sys.stderr = orig_stderr
