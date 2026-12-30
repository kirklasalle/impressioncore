"""ImpressionCore v1.3.0 Continuing R&D Benchmark & Evaluation Suite (NOV-01 through NOV-05).

Executes reproducible, hardware-bounded benchmarks and invariant audits across all five
innovations tracked in the R&D Continuity Register:
  - NOV-01: DeepSeek 4x4 mHC vs. baseline residual ablation & Sinkhorn manifold invariants
  - NOV-02: Bit-packed TurboQuant (3.5b / 2.5b) inner-product bias, memory, cache speed & B3 fidelity
  - NOV-03: Standalone native Rust + C++20 Living Avatar probe & TrueGaze/viseme latency summary
  - NOV-04: Sovereign DPAPI + AES-256-GCM + Ed25519 did:key Virtual ID & Kaldi voiceprint parity
  - NOV-05: Balanced Nexus-L S-expression sandbox & Hemispheric Brain-Triad routing audit

Usage:
    python src/benchmarks/rd_v130_benchmarks.py --json-out G:/ImpressionCore_Runtime/temp/rd_v130.json
"""

from __future__ import annotations

import argparse
import json
import math
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import Any

import numpy as np
import torch
import torch.nn.functional as F

_REPO_ROOT = Path(__file__).resolve().parents[2]
if str(_REPO_ROOT) not in sys.path:
    sys.path.insert(0, str(_REPO_ROOT))

from src.core.models.impressioncore_b3_architecture import B3Config, ImpressionCoreB3Model
from src.core.quantization.turboquant import TurboQuantCompressor
from src.core.quantization.turboquant_config import TurboQuantConfig
from src.core.security.identity.virtual_id_vault import OfficialVirtualIDVault, verify_provenance_manifest
from src.inference.turboquant_kv_cache import TurboQuantKVCache
from src.models.layers.mhc import MHCProjection
from src.orchestrator.unified_triad import SAFE_LLM_NEXUS_COMMANDS
from src.vision.biometric_encoders import (
    ARCFACE_REF_5PTS,
    VoiceprintEncoder,
    cosine_similarity,
    estimate_umeyama_similarity_2d,
)


def run_nov01_mhc_ablation(*, steps: int = 12, seed: int = 42) -> dict[str, Any]:
    """NOV-01: Benchmark 4x4 mHC vs. legacy 1-stream residual on matched B3 training & manifold invariants."""
    results: dict[str, Any] = {}

    # 1. Verify MHCProjection smooth exponential Sinkhorn-Knopp invariants across dtypes
    proj = MHCProjection(16, 16, iterations=25, use_exp=True)
    dtype_checks: dict[str, dict[str, float]] = {}
    for dtype_name, dt in (("fp32", torch.float32), ("fp16", torch.float16)):
        w_in = proj.weight.detach().to(dt)
        w_ds = proj.projector(w_in).float()
        row_err = float((w_ds.sum(dim=-1) - 1.0).abs().max().item())
        col_err = float((w_ds.sum(dim=-2) - 1.0).abs().max().item())
        spec_norm = float(torch.linalg.matrix_norm(w_ds, ord=2).item())
        dtype_checks[dtype_name] = {
            "max_row_err": round(row_err, 8),
            "max_col_err": round(col_err, 8),
            "spectral_norm": round(spec_norm, 6),
        }
    results["mhc_projection_invariants"] = dtype_checks

    # 2. Matched B3 ablation: legacy 1-stream vs. 4x4 DeepSeek mHC
    gen = torch.Generator(device="cpu").manual_seed(seed)
    seq_len = 24
    vocab_size = 64
    base = torch.arange(seq_len, dtype=torch.long).unsqueeze(0).repeat(8, 1)
    shifts = torch.randint(0, 16, (8, 1), generator=gen)
    train_ids = (base * 2 + shifts) % vocab_size

    arms: dict[str, Any] = {}
    for label, streams in (("baseline_1stream", 1), ("mhc_4stream", 4)):
        torch.manual_seed(seed)
        cfg = B3Config(
            embed_dim=32,
            num_heads=4,
            num_layers=2,
            vocab_size=vocab_size,
            num_experts=4,
            expert_dim=32,
            experts_per_token=2,
            max_seq_length=32,
            dropout=0.0,
            use_gradient_checkpointing=False,
            use_mhc=True,
            mhc_num_streams=streams,
        )
        model = ImpressionCoreB3Model(cfg)
        opt = torch.optim.AdamW(model.parameters(), lr=3e-3)
        losses: list[float] = []
        grad_norms: list[float] = []
        t0 = time.perf_counter()
        for _ in range(steps):
            opt.zero_grad(set_to_none=True)
            out = model(input_ids=train_ids, labels=train_ids)
            loss = out["loss"]
            loss.backward()
            gnorm = float(torch.nn.utils.clip_grad_norm_(model.parameters(), 5.0).item())
            opt.step()
            losses.append(float(loss.item()))
            grad_norms.append(gnorm)
        elapsed_ms = (time.perf_counter() - t0) * 1000.0
        arms[label] = {
            "num_streams": streams,
            "param_count": sum(p.numel() for p in model.parameters()),
            "initial_loss": round(losses[0], 5),
            "final_loss": round(losses[-1], 5),
            "loss_delta": round(losses[0] - losses[-1], 5),
            "mean_grad_norm": round(float(np.mean(grad_norms)), 5),
            "grad_norm_std": round(float(np.std(grad_norms)), 5),
            "elapsed_ms": round(elapsed_ms, 2),
        }

    results["ablation_arms"] = arms
    return results


def run_nov02_turboquant_benchmark(
    *,
    head_dim: int = 64,
    seq_lengths: list[int] | None = None,
) -> dict[str, Any]:
    """NOV-02: Measure real bit-packed ratio, inner-product bias, cache hit speedup, and B3 logit fidelity."""
    seq_lengths = seq_lengths or [256, 1024]
    torch.manual_seed(7)

    # 1. Inner-product bias & physical byte ratio across 3.5-bit and 2.5-bit
    sweep: list[dict[str, Any]] = []
    for bits in (3.5, 2.5):
        comp = TurboQuantCompressor(TurboQuantConfig(bits_per_channel=bits, block_size=64, use_qjl_residual=True))
        for seq_len in seq_lengths:
            q = torch.randn(1, 4, seq_len, head_dim, dtype=torch.float32)
            k = torch.randn(1, 4, seq_len, head_dim, dtype=torch.float16)

            t0 = time.perf_counter()
            ck = comp.compress(k)
            t_comp_ms = (time.perf_counter() - t0) * 1000.0

            t1 = time.perf_counter()
            k_rec = comp.decompress(ck)
            t_dec_cold_ms = (time.perf_counter() - t1) * 1000.0

            t2 = time.perf_counter()
            _ = comp.decompress(ck)
            t_dec_warm_ms = (time.perf_counter() - t2) * 1000.0

            true_ip = (q * k.float()).sum(dim=-1)
            est_ip = (q * k_rec.float()).sum(dim=-1)
            bias = float((est_ip - true_ip).mean().item())
            rel_err = float((est_ip - true_ip).abs().mean().item() / max(true_ip.abs().mean().item(), 1e-6))
            cos = float(
                F.cosine_similarity(k.float().flatten().unsqueeze(0), k_rec.float().flatten().unsqueeze(0)).item()
            )

            sweep.append(
                {
                    "bits": bits,
                    "seq_len": seq_len,
                    "actual_bytes": ck.actual_bytes(),
                    "original_bytes": ck.numel_original(),
                    "compression_ratio": round(ck.compression_ratio, 3),
                    "cosine_similarity": round(cos, 5),
                    "inner_product_mean_bias": round(bias, 5),
                    "inner_product_rel_err": round(rel_err, 5),
                    "compress_ms": round(t_comp_ms, 2),
                    "decompress_cold_ms": round(t_dec_cold_ms, 2),
                    "decompress_warm_ms": round(t_dec_warm_ms, 2),
                    "qjl_cache_entries": len(comp.qjl._proj_cache),
                }
            )

    # 2. Zero-vector exactness invariant
    comp35 = TurboQuantCompressor(TurboQuantConfig(bits_per_channel=3.5, block_size=32, use_qjl_residual=True))
    z = torch.zeros(2, 64, dtype=torch.float32)
    z_max_err = float((comp35.decompress(comp35.compress(z)) - z).abs().max().item())

    # 3. End-to-end B3 autoregressive logit fidelity with TurboQuantKVCache
    torch.manual_seed(99)
    cfg = B3Config(
        embed_dim=64,
        num_heads=4,
        num_layers=2,
        vocab_size=128,
        num_experts=4,
        expert_dim=64,
        experts_per_token=2,
        max_seq_length=64,
        dropout=0.0,
        use_gradient_checkpointing=False,
    )
    model = ImpressionCoreB3Model(cfg)
    model.eval()
    prompt = torch.randint(0, 128, (1, 12))
    with torch.no_grad():
        fp_logits = model(input_ids=prompt)["logits"]
        kv = TurboQuantKVCache(TurboQuantConfig(bits_per_channel=3.5, block_size=16), num_layers=2)
        for layer in model.layers:
            layer.attention.kv_cache = kv
        tq_logits = model(input_ids=prompt)["logits"]
        b3_cos = float(F.cosine_similarity(fp_logits.flatten().unsqueeze(0), tq_logits.flatten().unsqueeze(0)).item())
        kv_stats = kv.get_stats()

    return {
        "sweep": sweep,
        "zero_vector_max_abs_err": round(z_max_err, 8),
        "b3_end_to_end_logit_cosine": round(b3_cos, 6),
        "b3_kv_compression_ratio": round(float(kv_stats["compression_ratio"]), 3),
    }


def run_nov03_native_avatar_probe(*, run_exe_probe: bool = False) -> dict[str, Any]:
    """NOV-03: Report native C++20/Rust Living Avatar binary readiness and optional live Vulkan probe."""
    exe = _REPO_ROOT / "bin" / "impression-avatar.exe"
    kinect_dll = _REPO_ROOT / "bin" / "kinect_bridge_enhanced.dll"
    media_dll = _REPO_ROOT / "bin" / "ic_media_ort_bridge.dll"
    report: dict[str, Any] = {
        "impression_avatar_exe": exe.is_file(),
        "kinect_bridge_dll": kinect_dll.is_file(),
        "media_ort_bridge_dll": media_dll.is_file(),
        "probe_executed": False,
    }
    if run_exe_probe and exe.is_file():
        t0 = time.perf_counter()
        proc = subprocess.run(
            [str(exe), "--probe", "--headless-gpu-smoke"],
            capture_output=True,
            text=True,
            timeout=45,
            check=False,
        )
        report["probe_executed"] = True
        report["probe_returncode"] = proc.returncode
        report["probe_wall_ms"] = round((time.perf_counter() - t0) * 1000.0, 2)
        report["gpu_smoke_ok"] = "[GPU-OK ]" in proc.stdout
        report["gpu_skinning_ok"] = "[SKIN-OK]" in proc.stdout
        for line in proc.stdout.splitlines():
            if "[SKIN-OK]" in line:
                report["gpu_skinning_summary"] = line.strip()
                break
    return report


def run_nov04_virtual_id_and_kaldi_audit() -> dict[str, Any]:
    """NOV-04: Verify Ed25519 did:key provenance, tamper rejection, Kaldi voiceprint separation, and Law 6 erasure."""
    enc = VoiceprintEncoder()
    t = np.arange(16000, dtype=np.float32) / 16000.0
    spk_a1 = (
        (
            0.5 * np.sin(2.0 * math.pi * (120.0 + 25.0 * np.sin(2.0 * math.pi * 3.0 * t)) * t)
            + 0.3 * np.sin(2.0 * math.pi * (500.0 + 120.0 * np.sin(2.0 * math.pi * 5.0 * t)) * t)
        )
        * (0.5 + 0.5 * np.sin(2.0 * math.pi * 4.0 * t))
        * 18000.0
    ).astype(np.int16)
    spk_a2 = (
        (
            0.5 * np.sin(2.0 * math.pi * (122.0 + 24.0 * np.sin(2.0 * math.pi * 3.1 * t + 0.2)) * t)
            + 0.3 * np.sin(2.0 * math.pi * (505.0 + 115.0 * np.sin(2.0 * math.pi * 4.9 * t)) * t)
        )
        * (0.5 + 0.5 * np.sin(2.0 * math.pi * 4.1 * t))
        * 17000.0
    ).astype(np.int16)
    spk_b = (
        (
            0.5 * np.sin(2.0 * math.pi * (240.0 + 40.0 * np.sin(2.0 * math.pi * 6.0 * t)) * t)
            + 0.3 * np.sin(2.0 * math.pi * (1400.0 + 300.0 * np.sin(2.0 * math.pi * 2.0 * t)) * t)
        )
        * (0.5 + 0.5 * np.sin(2.0 * math.pi * 7.0 * t))
        * 18000.0
    ).astype(np.int16)

    va1 = enc.encode_pcm16(spk_a1.tobytes())
    va2 = enc.encode_pcm16(spk_a2.tobytes())
    vb = enc.encode_pcm16(spk_b.tobytes())

    same_sim = cosine_similarity(va1["embedding"], va2["embedding"])
    diff_sim = cosine_similarity(va1["embedding"], vb["embedding"])

    with tempfile.TemporaryDirectory() as tmpdir:
        vault = OfficialVirtualIDVault(Path(tmpdir) / "audit_vault.db", passphrase="rd-v130-audit-passphrase")
        face_vec = np.ones(512, dtype=np.float32)
        face_vec /= np.linalg.norm(face_vec)

        enrolled = vault.enroll_identity("Audit Subject", face_embedding=face_vec.tolist(), voiceprint=va1["embedding"])
        did = enrolled["did"]
        manifest = enrolled["manifest"]

        valid_sig = verify_provenance_manifest(manifest)["valid"]
        tampered = dict(manifest)
        tampered["subject_name"] = "Tampered Subject"
        tampered_rejected = not verify_provenance_manifest(tampered)["valid"]

        mfa_ok = vault.verify_identity(
            did, face_embedding=face_vec.tolist(), voiceprint=va2["embedding"], require_enrolled_modalities=True
        )["verified"]
        downgrade_blocked = not vault.verify_identity(
            did, face_embedding=face_vec.tolist(), voiceprint=None, require_enrolled_modalities=True
        )["verified"]

        revoked = vault.revoke_identity(did)
        post_revoke_blocked = not vault.verify_identity(
            did, face_embedding=face_vec.tolist(), voiceprint=va1["embedding"]
        )["verified"]

    # Verify Umeyama 5-point similarity recovery accuracy under rotation + scale + translation
    theta = math.radians(18.0)
    scale = 1.45
    rot = np.array([[math.cos(theta), -math.sin(theta)], [math.sin(theta), math.cos(theta)]], dtype=np.float32)
    src_5pts = (scale * (ARCFACE_REF_5PTS @ rot.T)) + np.array([42.0, 29.0], dtype=np.float32)
    mat = estimate_umeyama_similarity_2d(src_5pts)
    mapped = src_5pts @ mat[:, :2].T + mat[:, 2]
    umeyama_max_err = float(np.linalg.norm(mapped - ARCFACE_REF_5PTS, axis=1).max())

    return {
        "voice_backend": va1["backend"],
        "voice_dim": va1["dim"],
        "same_speaker_cosine": round(same_sim, 5),
        "different_speaker_cosine": round(diff_sim, 5),
        "umeyama_5pt_max_err_px": round(umeyama_max_err, 6),
        "did_prefix_ok": did.startswith("did:key:z"),
        "manifest_signature_valid": valid_sig,
        "manifest_tamper_rejected": tampered_rejected,
        "mfa_verified": mfa_ok,
        "single_factor_downgrade_blocked": downgrade_blocked,
        "law6_revocation_enforced": bool(revoked and post_revoke_blocked),
    }


def parse_balanced_nexus_l(text: str, *, max_depth: int = 8, max_len: int = 2048) -> list[dict[str, Any]]:
    """NOV-05: Balanced recursive Nexus-L S-expression parser enforcing depth/length caps and allowlist."""
    if len(text) > max_len:
        text = text[:max_len]
    expressions: list[dict[str, Any]] = []
    i = 0
    n = len(text)

    while i < n:
        if text[i] != "(":
            i += 1
            continue
        start = i
        depth = 0
        max_seen_depth = 0
        in_quotes = False
        escaped = False
        end = -1
        j = i
        while j < n:
            ch = text[j]
            if in_quotes:
                if escaped:
                    escaped = False
                elif ch == "\\":
                    escaped = True
                elif ch == '"':
                    in_quotes = False
            else:
                if ch == '"':
                    in_quotes = True
                elif ch == "(":
                    depth += 1
                    max_seen_depth = max(max_seen_depth, depth)
                elif ch == ")":
                    depth -= 1
                    if depth == 0:
                        end = j
                        break
            j += 1
        if end == -1:
            break

        inner = text[start + 1 : end].strip()
        if max_seen_depth > max_depth:
            expressions.append({"raw": text[start : end + 1], "verb": "", "allowed": False, "reason": "depth_exceeded"})
            i = end + 1
            continue

        parts = inner.split(None, 1)
        if parts:
            verb = parts[0]
            arg = parts[1].strip() if len(parts) > 1 else ""
            looks_like_verb = len(verb) >= 3 and all(c.isupper() or c.isdigit() or c == "-" for c in verb)
            if looks_like_verb:
                allowed = verb in SAFE_LLM_NEXUS_COMMANDS
                expressions.append(
                    {
                        "verb": verb,
                        "arg": arg,
                        "depth": max_seen_depth,
                        "allowed": allowed,
                        "reason": "ok" if allowed else "denied_by_allowlist",
                    }
                )
        i = end + 1

    return expressions


def run_nov05_nexus_and_triad_audit() -> dict[str, Any]:
    """NOV-05: Audit balanced Nexus-L S-expression sandboxing (nested parens, quotes, depth cap, allowlist)."""
    corpus = (
        '(SYS-STAT) (LOG "nested (parentheses) preserved") '
        '(MEMORY-SEARCH (CONTEXT-LIST "hcep")) '
        '(FILE-WRITE "pwn.py" "evil") '
        "((((((((((SYS-STAT))))))))))"
    )
    parsed = parse_balanced_nexus_l(corpus, max_depth=8)
    allowed_verbs = [e["verb"] for e in parsed if e["allowed"]]
    blocked_reasons = [e["reason"] for e in parsed if not e["allowed"]]
    return {
        "parsed_count": len(parsed),
        "allowed_verbs": allowed_verbs,
        "blocked_reasons": blocked_reasons,
        "nested_quote_preserved": any(e["verb"] == "LOG" and "(parentheses)" in e.get("arg", "") for e in parsed),
        "unsafe_write_blocked": any(e["verb"] == "FILE-WRITE" and not e["allowed"] for e in parsed),
        "excessive_depth_blocked": "depth_exceeded" in blocked_reasons,
    }


def run_all_rd_benchmarks(*, run_exe_probe: bool = False) -> dict[str, Any]:
    """Execute the full NOV-01..NOV-05 v1.3.0 R&D benchmark suite and return structured JSON."""
    return {
        "schema_version": "impressioncore.rd_benchmarks.v130",
        "nov01_mhc": run_nov01_mhc_ablation(),
        "nov02_turboquant": run_nov02_turboquant_benchmark(),
        "nov03_native_avatar": run_nov03_native_avatar_probe(run_exe_probe=run_exe_probe),
        "nov04_virtual_id": run_nov04_virtual_id_and_kaldi_audit(),
        "nov05_nexus_triad": run_nov05_nexus_and_triad_audit(),
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="ImpressionCore v1.3.0 NOV-01..NOV-05 R&D Benchmark Suite")
    parser.add_argument("--with-native-probe", action="store_true", help="Invoke bin/impression-avatar.exe GPU probe")
    parser.add_argument("--json-out", default="", help="Optional path to write JSON benchmark report")
    args = parser.parse_args(argv)

    report = run_all_rd_benchmarks(run_exe_probe=args.with_native_probe)
    encoded = json.dumps(report, indent=2)
    if args.json_out:
        out = Path(args.json_out).resolve()
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text(encoded, encoding="utf-8")
    sys.stdout.write(encoded + "\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
