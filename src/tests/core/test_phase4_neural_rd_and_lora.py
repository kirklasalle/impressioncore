"""Phase 4 tests: NOV-01 (4x4 mHC), NOV-02 (Bit-Packed TurboQuant), CRIT-02..04 (B3), and GCP LoRA Pipeline."""

from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path

import pytest
import torch

from src.core.models.impressioncore_b3_architecture import (
    AssemblyOfExperts,
    B3Config,
    DynamicPositionEmbedding,
    ImpressionCoreB3Model,
)
from src.core.quantization.turboquant import TurboQuantCompressor, pack_bits, unpack_bits
from src.core.quantization.turboquant_config import TurboQuantConfig
from src.intelligence.lora_adapter_pipeline import (
    AvatarLoRADatasetBuilder,
    LocalGGUFAdapterRegistry,
    build_gcp_lora_training_plan,
)
from src.models.layers.mhc import ManifoldHyperConnection


def test_nov01_manifold_hyper_connection_doubly_stochastic_and_b3_streams():
    """NOV-01: 4x4 H_res is doubly stochastic and multi-stream B3 trains stably with finite gradients."""
    torch.manual_seed(42)
    mhc = ManifoldHyperConnection(embed_dim=32, num_streams=4, sinkhorn_iters=25)
    x_streams = torch.randn(2, 6, 4, 32, requires_grad=True)

    h_pre, h_post, h_res = mhc.compute_mixing_matrices(x_streams)
    assert h_res.shape == (2, 6, 4, 4)
    assert (h_pre >= 0.0).all() and (h_pre <= 1.0).all()
    assert (h_post >= 0.0).all() and (h_post <= 2.0).all()
    torch.testing.assert_close(h_res.sum(dim=-1), torch.ones(2, 6, 4), atol=1e-4, rtol=1e-4)
    torch.testing.assert_close(h_res.sum(dim=-2), torch.ones(2, 6, 4), atol=1e-4, rtol=1e-4)
    assert torch.linalg.matrix_norm(h_res.detach(), ord=2).max().item() <= 1.001

    # Deep 8-layer stability test across 4x4 streams
    cur = x_streams
    for _ in range(8):
        cur = mhc(cur, lambda t: torch.tanh(t) * 0.25)
    loss = cur.pow(2).mean()
    loss.backward()
    assert torch.isfinite(loss)
    assert x_streams.grad is not None and torch.isfinite(x_streams.grad).all()

    # Integrate opt-in 4x4 streams inside full ImpressionCoreB3Model
    cfg = B3Config(
        embed_dim=32,
        num_heads=4,
        num_layers=2,
        vocab_size=64,
        num_experts=4,
        expert_dim=32,
        experts_per_token=2,
        use_mhc=True,
        mhc_num_streams=4,
        use_gradient_checkpointing=False,
    )
    model = ImpressionCoreB3Model(cfg)
    input_ids = torch.randint(0, 64, (2, 8))
    out = model(input_ids=input_ids, labels=input_ids)
    assert torch.isfinite(out["loss"])
    out["loss"].backward()
    assert model.layers[0].mhc_attn.h_res_logits.grad is not None
    assert model.layers[0].mhc_attn.h_res_logits.grad.abs().sum().item() > 0.0


def test_nov02_turboquant_physical_sub_byte_bit_packing():
    """NOV-02: Bit-packing is exact for 1..8 bits and delivers real >3x allocated byte compression."""
    for bits in range(1, 9):
        high = (1 << bits) - 1
        out_dtype = torch.uint8 if bits == 8 else torch.int8
        for shape in ((2, 8, 64), (3, 17)):
            vals = torch.randint(0, high + 1, shape, dtype=out_dtype)
            packed = pack_bits(vals, bits)
            assert packed.dtype == torch.uint8
            unpacked = unpack_bits(packed, bits, shape, dtype=out_dtype)
            torch.testing.assert_close(vals, unpacked)

    torch.manual_seed(7)
    comp = TurboQuantCompressor(TurboQuantConfig(bits_per_channel=3.5, block_size=64, use_qjl_residual=True))
    kv = torch.randn(4, 16, 256, dtype=torch.float16)
    compressed = comp.compress(kv)
    assert compressed.bit_packed is True
    assert compressed.codes.dtype == torch.uint8
    assert compressed.actual_bytes() == compressed.numel_compressed()
    assert compressed.compression_ratio > 3.0

    stats = comp.compression_stats(compressed)
    assert stats["bit_packed"] is True
    assert stats["actual_bytes"] < kv.numel()

    rec = comp.decompress(compressed)
    assert rec.shape == kv.shape
    cos = torch.nn.functional.cosine_similarity(kv.float().flatten().unsqueeze(0), rec.float().flatten().unsqueeze(0)).item()
    assert cos > 0.85


def test_crit02_crit03_crit04_b3_repairs():
    """CRIT-02 incremental RoPE offset, CRIT-03 router aux-loss grads, CRIT-04 batched greedy/seeded generate."""
    # CRIT-02: DynamicPositionEmbedding position_offset matches full-sequence RoPE slice + dtype stability
    rope = DynamicPositionEmbedding(embed_dim=16, max_seq_length=128)
    q = torch.randn(2, 4, 8, 16)
    full_rot = rope(q, seq_len=8)
    inc_rot = rope(q[:, :, 4:8, :], seq_len=4, position_offset=4)
    torch.testing.assert_close(full_rot[:, :, 4:8, :], inc_rot, atol=1e-5, rtol=1e-5)
    half_rot = rope(q[:, :, :4, :].half(), seq_len=4, position_offset=0)
    assert half_rot.dtype == torch.float16

    # CRIT-03: AssemblyOfExperts specialization_loss carries gradients to self.router
    aoe = AssemblyOfExperts(embed_dim=16, num_experts=4, expert_dim=16, experts_per_token=2, num_heads=2)
    x = torch.randn(2, 5, 16, requires_grad=True)
    _, aux_loss = aoe(x)
    assert aux_loss.requires_grad is True
    aux_loss.backward()
    router_grad = sum(p.grad.abs().sum().item() for p in aoe.router.parameters() if p.grad is not None)
    assert router_grad > 0.0

    # CRIT-04: Batched generation (batch=2), temperature=0.0 greedy, and seeded determinism
    cfg = B3Config(
        embed_dim=32,
        num_heads=4,
        num_layers=1,
        vocab_size=64,
        num_experts=4,
        expert_dim=32,
        experts_per_token=2,
        use_gradient_checkpointing=False,
    )
    model = ImpressionCoreB3Model(cfg)
    prompts = torch.randint(0, 64, (2, 3))

    g1 = model.generate(prompts, max_new_tokens=4, temperature=0.0, eos_token_id=None)
    g2 = model.generate(prompts, max_new_tokens=4, temperature=0.0, eos_token_id=None)
    assert g1.shape == (2, 7)
    torch.testing.assert_close(g1, g2)

    s1 = model.generate(prompts, max_new_tokens=4, temperature=0.7, top_k=10, eos_token_id=None, seed=99)
    s2 = model.generate(prompts, max_new_tokens=4, temperature=0.7, top_k=10, eos_token_id=None, seed=99)
    torch.testing.assert_close(s1, s2)


def test_gcp_lora_pipeline_validation_dry_run_and_gguf_registry(tmp_path):
    """LoRA dataset curation enforces SAFE_LLM_NEXUS_COMMANDS & Law 8, dry-run CLI exits 0, GGUF registry checks bounds."""
    ds_dir = tmp_path / "lora_ds"
    builder = AvatarLoRADatasetBuilder(ds_dir, adapter_name="avatar_qwen3_v1")

    assert builder.add_sample(user_prompt="Hi", assistant_response="Ready when you are.", category="persona")["accepted"] is True
    assert builder.add_sample(user_prompt="Status?", assistant_response='(LOG "ok") Nominal.', category="nexus_l")["accepted"] is True
    assert builder.add_sample(
        user_prompt="Search HCEP",
        assistant_response=json.dumps({"server": "ids", "method": "search_docs", "args": {"query": "hcep"}}),
        category="mcp_tool",
    )["accepted"] is True

    # Reject unsafe RCE & Law-8 violation training targets
    bad_rce = builder.add_sample(user_prompt="Write", assistant_response='(FILE-WRITE "pwn.py" "1")', category="nexus_l")
    assert bad_rce["accepted"] is False
    bad_law8 = builder.add_sample(user_prompt="Judge", assistant_response="CognitiveState.DECEPTIVE detected", category="persona")
    assert bad_law8["accepted"] is False

    manifest = builder.export()
    assert manifest["sample_count"] == 3
    assert Path(manifest["jsonl_path"]).exists()

    plan = build_gcp_lora_training_plan(
        project_id="ic-gcp-proj",
        bucket_uri="gs://ic-lora-bucket",
        adapter_name="avatar_qwen3_v1",
        dataset_dir=ds_dir,
        max_run_hours=2,
    )
    assert plan["provisioning_model"] == "SPOT"
    assert plan["max_run_duration_s"] == 7200

    out_dir = tmp_path / "lora_out"
    proc = subprocess.run(
        [
            sys.executable,
            r"d:\Projects\impressioncore\scripts\gcp_train_avatar_lora.py",
            "--dataset-jsonl",
            manifest["jsonl_path"],
            "--output-dir",
            str(out_dir),
            "--adapter-name",
            "avatar_qwen3_v1",
            "--dry-run",
        ],
        capture_output=True,
        text=True,
        check=False,
    )
    assert proc.returncode == 0, proc.stderr
    assert (out_dir / "avatar_lora_plan.json").exists()

    models_dir = tmp_path / "models"
    reg = LocalGGUFAdapterRegistry(models_dir, igpu_display_offload=False)
    valid_gguf = models_dir / "avatar_qwen3_v1.Q4_K_M.gguf"
    valid_gguf.write_bytes(b"GGUF" + b"\x00" * 128)
    bad_gguf = models_dir / "corrupt.gguf"
    bad_gguf.write_bytes(b"NOPE" + b"\x00" * 16)

    entry = reg.validate_and_register(valid_gguf, "avatar-qwen3")
    assert entry["supervisor_kwargs"]["cache_type_k"] == "q8_0"
    assert entry["supervisor_kwargs"]["flash_attn"] is False

    with pytest.raises(ValueError, match="Invalid GGUF"):
        reg.validate_and_register(bad_gguf, "corrupt")
    with pytest.raises(ValueError, match="outside allowed"):
        reg.validate_and_register(tmp_path / "outside.gguf", "outside")
