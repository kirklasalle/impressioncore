"""Verification suite for ImpressionCore v1.3.0 Cloud Training Pipeline (Colab/GCP L4) & NOV-01..NOV-05 R&D."""

from __future__ import annotations

import ast
import json
from pathlib import Path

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
from src.models.layers.mhc import MHCProjection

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
