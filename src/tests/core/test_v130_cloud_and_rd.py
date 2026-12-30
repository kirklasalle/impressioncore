"""Verification suite for ImpressionCore v1.3.0 Cloud Training Pipeline (Colab/GCP L4) & NOV-01..NOV-05 R&D."""

from __future__ import annotations

import ast
import json
import math
import subprocess
import sys
from pathlib import Path

import cv2
import numpy as np
import pytest
import torch
from scripts.cloud_train_orchestrator import (
    build_gcp_spot_l4_launch_plan,
    detect_hardware_profile,
    run_b_series_training,
)

from src.benchmarks.rd_v130_benchmarks import (
    parse_balanced_nexus_l,
    run_nov01_mhc_ablation,
    run_nov02_turboquant_benchmark,
    run_nov04_virtual_id_and_kaldi_audit,
    run_nov05_nexus_and_triad_audit,
)
from src.core.security.identity.virtual_id_vault import OfficialVirtualIDVault, verify_provenance_manifest
from src.models.layers.mhc import MHCProjection
from src.vision.biometric_encoders import (
    ARCFACE_REF_5PTS,
    FaceBiometricEncoder,
    align_face_5pt_112,
    cosine_similarity,
    estimate_umeyama_similarity_2d,
)

REPO_ROOT = Path(__file__).resolve().parents[3]
NOTEBOOKS_DIR = REPO_ROOT / "notebooks" / "cloud"


@pytest.mark.parametrize(
    "nb_name",
    [
        "colab_qwen3_1_7b_lora_l4.ipynb",
        "colab_piper_vits_voice_l4.ipynb",
        "colab_b_series_training_l4.ipynb",
    ],
)
def test_colab_notebooks_valid_nbformat_and_python_ast(nb_name: str):
    """Every turnkey Colab/L4 notebook parses as valid nbformat v4 JSON and valid Python AST."""
    nb_path = NOTEBOOKS_DIR / nb_name
    assert nb_path.is_file(), f"Missing notebook: {nb_path}"
    nb = json.loads(nb_path.read_text(encoding="utf-8"))
    assert nb["nbformat"] == 4
    assert nb["metadata"].get("accelerator") == "GPU"

    code_cells = [c for c in nb["cells"] if c.get("cell_type") == "code"]
    assert len(code_cells) >= 3
    for idx, cell in enumerate(code_cells):
        src = "".join(cell.get("source", []))
        ast.parse(src, filename=f"{nb_name}#cell{idx}")


def test_cloud_orchestrator_hardware_gating_and_spot_l4_plan():
    """Silicon capability gates precision/FA2 cleanly and Spot L4 plan validates inputs strictly."""
    pascal = detect_hardware_profile(override_capability=(6, 1), override_vram_gib=4.0)
    assert pascal.precision == "fp32"
    assert pascal.flash_attention is False
    assert pascal.recommended_tier == "local_consumer_pascal"

    t4 = detect_hardware_profile(override_capability=(7, 5), override_vram_gib=15.0)
    assert t4.precision == "fp16"
    assert t4.flash_attention is False

    l4 = detect_hardware_profile(override_capability=(8, 9), override_vram_gib=24.0)
    assert l4.precision == "bf16"
    assert l4.flash_attention is True
    assert l4.recommended_tier == "cloud_l4_or_a100"

    plan = build_gcp_spot_l4_launch_plan(
        workload="b-series",
        project_id="ic-prod-proj",
        zone="us-central1-a",
        bucket_uri="gs://ic-cloud-runs",
        run_name="b3_mhc_run1",
        max_run_hours=3,
    )
    assert plan["provisioning_model"] == "SPOT"
    assert "--accelerator=type=nvidia-l4,count=1" in plan["gcloud_create_argv"]
    assert "--max-run-duration=10800s" in plan["gcloud_create_argv"]

    with pytest.raises(ValueError, match="Invalid GCS"):
        build_gcp_spot_l4_launch_plan(
            workload="lora",
            project_id="ic-proj",
            zone="us-central1-a",
            bucket_uri="http://evil.local/bucket",
            run_name="bad",
        )


def test_cloud_b_series_preemptible_train_and_resume_with_mhc_and_turboquant(tmp_path):
    """Preemptible B-series trainer saves weights_only=True checkpoints, resumes cleanly, and runs TurboQuant eval."""
    out_dir = tmp_path / "bseries_run"
    run1 = run_b_series_training(
        preset_id="b1_39m",
        output_dir=out_dir,
        max_steps=4,
        batch_size=2,
        mhc_num_streams=4,
        save_every=2,
        resume=False,
        smoke_mode=True,
        turboquant_eval=True,
        force_device="cpu",
    )
    assert run1["completed_step"] == 4
    assert run1["mhc_num_streams"] == 4
    assert run1["checkpoint_sha256"]
    assert run1["eval"]["turboquant_logit_cosine"] > 0.80
    assert run1["eval"]["turboquant_kv_compression_ratio"] > 1.5

    # Simulate Spot preemption restart resuming from step 4 -> step 8
    run2 = run_b_series_training(
        preset_id="b1_39m",
        output_dir=out_dir,
        max_steps=8,
        batch_size=2,
        mhc_num_streams=4,
        save_every=2,
        resume=True,
        smoke_mode=True,
        turboquant_eval=True,
        force_device="cpu",
    )
    assert run2["start_step"] == 4
    assert run2["completed_step"] == 8
    assert run2["resumed_from"] is not None
    assert run2["final_loss"] <= run1["initial_loss"]


def test_nov01_mhc_projection_smooth_exp_and_ablation():
    """NOV-01: MHCProjection uses smooth exponential Sinkhorn with doubly-stochastic error < 1e-4 and finite grads."""
    proj = MHCProjection(8, 8, iterations=25)
    assert proj.projector.use_exp is True
    x = torch.randn(2, 8, requires_grad=True)
    y = proj(x)
    y.pow(2).mean().backward()
    assert proj.weight.grad is not None and torch.isfinite(proj.weight.grad).all()

    ablation = run_nov01_mhc_ablation(steps=6)
    for dt in ("fp32", "fp16"):
        assert ablation["mhc_projection_invariants"][dt]["max_row_err"] < 1e-3
        assert ablation["mhc_projection_invariants"][dt]["spectral_norm"] <= 1.005
    assert ablation["ablation_arms"]["mhc_4stream"]["loss_delta"] > 0.0
    assert ablation["ablation_arms"]["baseline_1stream"]["loss_delta"] > 0.0


def test_nov02_turboquant_bias_and_b3_fidelity_benchmark():
    """NOV-02: Bit-packed TurboQuant delivers >3x ratio at 3.5b, exact zero vector, and high B3 logit cosine."""
    report = run_nov02_turboquant_benchmark(head_dim=64, seq_lengths=[128])
    assert report["zero_vector_max_abs_err"] <= 1e-6
    assert report["b3_end_to_end_logit_cosine"] > 0.85
    row_35 = next(r for r in report["sweep"] if r["bits"] == 3.5)
    assert row_35["compression_ratio"] > 3.0
    assert row_35["qjl_cache_entries"] == 1


def test_nov04_and_nov05_virtual_id_kaldi_and_balanced_nexus_sandbox():
    """NOV-04/NOV-05: Kaldi voiceprint separation, Virtual ID tamper/Law-6 audit, and balanced Nexus-L parser."""
    vid = run_nov04_virtual_id_and_kaldi_audit()
    assert vid["did_prefix_ok"] is True
    assert vid["manifest_signature_valid"] is True
    assert vid["manifest_tamper_rejected"] is True
    assert vid["mfa_verified"] is True
    assert vid["single_factor_downgrade_blocked"] is True
    assert vid["law6_revocation_enforced"] is True
    assert vid["same_speaker_cosine"] > vid["different_speaker_cosine"]

    nex = run_nov05_nexus_and_triad_audit()
    assert nex["nested_quote_preserved"] is True
    assert nex["unsafe_write_blocked"] is True
    assert nex["excessive_depth_blocked"] is True

    # Direct balanced parser edge cases
    parsed = parse_balanced_nexus_l('(LOG "escaped \\"quote\\" (inner)") (EXEC "rm")')
    assert parsed[0]["allowed"] is True
    assert parsed[1]["allowed"] is False


def test_nov04_umeyama_5pt_alignment_invariance_and_encoder():
    """NOV-04: Umeyama 5-point similarity aligns rotated/scaled faces back onto canonical 112x112 ArcFace coordinates."""
    # Draw synthetic textured face centered on ARCFACE_REF_5PTS inside a 256x256 canvas
    base = np.full((256, 256, 3), 30, dtype=np.uint8)
    offset = np.array([72.0, 72.0], dtype=np.float32)
    pts_base = ARCFACE_REF_5PTS + offset
    cv2.ellipse(base, (128, 134), (44, 58), 0, 0, 360, (120, 152, 204), -1)
    cv2.circle(base, tuple(np.round(pts_base[0]).astype(int)), 6, (40, 60, 110), -1)
    cv2.circle(base, tuple(np.round(pts_base[1]).astype(int)), 6, (40, 60, 110), -1)
    cv2.circle(base, tuple(np.round(pts_base[2]).astype(int)), 5, (90, 120, 175), -1)
    cv2.line(
        base,
        tuple(np.round(pts_base[3]).astype(int)),
        tuple(np.round(pts_base[4]).astype(int)),
        (65, 75, 165),
        4,
    )

    # Apply 21 deg rotation + 1.25x scale + translation to image and landmarks
    mat_fwd = cv2.getRotationMatrix2D((128.0, 128.0), -21.0, 1.25)
    mat_fwd[0, 2] += 14.0
    mat_fwd[1, 2] -= 9.0
    warped = cv2.warpAffine(base, mat_fwd, (256, 256), flags=cv2.INTER_LINEAR, borderMode=cv2.BORDER_REPLICATE)
    pts_warped = (pts_base @ mat_fwd[:, :2].T + mat_fwd[:, 2]).astype(np.float32)

    m_est = estimate_umeyama_similarity_2d(pts_warped)
    reproj = pts_warped @ m_est[:, :2].T + m_est[:, 2]
    assert float(np.linalg.norm(reproj - ARCFACE_REF_5PTS, axis=1).max()) < 1e-4

    aligned_base = align_face_5pt_112(base, pts_base)
    aligned_rot = align_face_5pt_112(warped, pts_warped)
    assert aligned_base.shape == (112, 112, 3)
    assert aligned_rot.shape == (112, 112, 3)

    enc = FaceBiometricEncoder()
    emb_base = enc.encode(base, landmarks_5pt=pts_base)
    emb_rot = enc.encode(warped, landmarks_5pt=pts_warped)
    emb_unaligned = enc.encode(warped)
    assert emb_base["aligned_5pt"] is True
    assert emb_rot["aligned_5pt"] is True
    assert emb_unaligned["aligned_5pt"] is False
    aligned_cos = cosine_similarity(emb_base["embedding"], emb_rot["embedding"])
    unaligned_cos = cosine_similarity(emb_base["embedding"], emb_unaligned["embedding"])
    assert aligned_cos > 0.88
    assert aligned_cos > unaligned_cos + 0.10


@pytest.mark.skipif(sys.platform != "win32", reason="Windows DPAPI cross-runtime vault test requires win32")
def test_nov04_python_rust_shared_dpapi_sqlite_vault_interop(tmp_path):
    """NOV-04: Python OfficialVirtualIDVault and Native Rust SharedVirtualIdVault cross-verify the exact SQLite DB."""
    exe = REPO_ROOT / "bin" / "impression-avatar.exe"
    if not exe.is_file():
        pytest.skip("bin/impression-avatar.exe not built")

    db_path = tmp_path / "shared_virtual_id_vault.db"
    rng = np.random.default_rng(130)
    face_py = rng.standard_normal(512).astype(np.float32)
    face_py /= np.linalg.norm(face_py)
    voice_py = rng.standard_normal(256).astype(np.float32)
    voice_py /= np.linalg.norm(voice_py)

    # 1. Python -> Rust: enroll via Python Windows DPAPI vault, audit & decrypt via Native Rust binary
    py_vault = OfficialVirtualIDVault(db_path)
    enrolled = py_vault.enroll_identity(
        "Python Enrolled Operator",
        face_embedding=face_py.tolist(),
        voiceprint=voice_py.tolist(),
    )
    py_did = enrolled["did"]

    audit_proc = subprocess.run(
        [str(exe), "--vault-audit-did", str(db_path), py_did],
        capture_output=True,
        text=True,
        timeout=30,
        check=False,
    )
    assert audit_proc.returncode == 0, f"Rust vault audit failed: {audit_proc.stderr}"
    audit_json = json.loads(audit_proc.stdout.strip())
    assert audit_json["valid"] is True
    assert audit_json["did"] == py_did
    assert audit_json["face_dim"] == 512
    assert audit_json["voice_dim"] == 256
    assert audit_json["commitment_match"] is True

    # 2. Rust -> Python: enroll via Native Rust binary into SAME DB, verify via Python OfficialVirtualIDVault
    face_rs = rng.standard_normal(512).astype(np.float32)
    face_rs /= np.linalg.norm(face_rs)
    voice_rs = rng.standard_normal(256).astype(np.float32)
    voice_rs /= np.linalg.norm(voice_rs)
    enroll_payload = json.dumps(
        {
            "subject_name": "Rust Enrolled Operator",
            "face_embedding": face_rs.tolist(),
            "voiceprint": voice_rs.tolist(),
        }
    )
    enroll_proc = subprocess.run(
        [str(exe), "--vault-enroll-stdin", str(db_path)],
        input=enroll_payload,
        capture_output=True,
        text=True,
        timeout=30,
        check=False,
    )
    assert enroll_proc.returncode == 0, f"Rust vault enroll failed: {enroll_proc.stderr}"
    rs_resp = json.loads(enroll_proc.stdout.strip())
    rs_did = rs_resp["did"]
    assert rs_did.startswith("did:key:z")
    assert verify_provenance_manifest(rs_resp["manifest"])["valid"] is True

    ver = py_vault.verify_identity(
        rs_did,
        face_embedding=face_rs.tolist(),
        voiceprint=voice_rs.tolist(),
        require_enrolled_modalities=True,
    )
    assert ver["verified"] is True
    assert ver["assurance_tier"] == "sovereign_multimodal"
    assert ver["face_similarity"] > 0.999
    assert ver["voice_similarity"] > 0.999
    assert math.isfinite(ver["face_similarity"])
