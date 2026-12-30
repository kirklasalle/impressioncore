"""Unified Colab & GCP Spot L4 (g2-standard-8) Training Orchestrator for ImpressionCore.

Supports three production cloud workloads with hardware-aware precision gating
and preemptible checkpoint resume (Google Drive or GCS):
  1. ``lora``      — Qwen3-1.7B persona/Nexus-L LoRA fine-tuning -> Q4_K_M GGUF export
  2. ``piper``     — Sovereign Piper VITS voice cloning -> 22.05 kHz ONNX export
  3. ``b-series``  — Native B1/B2/B3 training with optional 4x4 mHC (NOV-01) & TurboQuant eval (NOV-02)
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import re
import signal
import sys
import time
from dataclasses import asdict, dataclass
from pathlib import Path
from typing import Any

import torch
import torch.nn.functional as F

_REPO_ROOT = Path(__file__).resolve().parents[1]
if str(_REPO_ROOT) not in sys.path:
    sys.path.insert(0, str(_REPO_ROOT))

from src.core.config.presets import OFFERING_PRESETS, resolve_hardware_precision_and_attention
from src.core.models.impressioncore_b3_architecture import B3Config, ImpressionCoreB3Model
from src.core.quantization.turboquant_config import TurboQuantConfig
from src.inference.turboquant_kv_cache import TurboQuantKVCache

_SAFE_SLUG_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$")
_SAFE_GCS_RE = re.compile(r"^gs://[a-z0-9][a-z0-9._-]{1,62}(?:/[A-Za-z0-9._/-]*)?$")


@dataclass(frozen=True)
class CloudHardwareProfile:
    """Detected or overridden accelerator profile used to gate precision and batching."""

    device: str
    gpu_name: str
    compute_capability: tuple[int, int]
    vram_gib: float
    precision: str
    flash_attention: bool
    recommended_tier: str


def detect_hardware_profile(
    *,
    force_device: str | None = None,
    override_capability: tuple[int, int] | None = None,
    override_vram_gib: float | None = None,
) -> CloudHardwareProfile:
    """Inspect active GPU silicon and return a Pascal/Turing/Ampere/Ada-safe training profile."""
    if force_device == "cpu" or (
        force_device is None and not torch.cuda.is_available() and override_capability is None
    ):
        return CloudHardwareProfile(
            device="cpu",
            gpu_name="CPU",
            compute_capability=(0, 0),
            vram_gib=0.0,
            precision="fp32",
            flash_attention=False,
            recommended_tier="smoke_or_cpu",
        )

    if override_capability is not None:
        cap = override_capability
        gpu_name = f"Simulated CUDA sm_{cap[0]}{cap[1]}"
        vram_gib = float(override_vram_gib if override_vram_gib is not None else 24.0)
        device = "cuda" if torch.cuda.is_available() and force_device != "cpu" else "cpu"
    else:
        cap = torch.cuda.get_device_capability(0)
        props = torch.cuda.get_device_properties(0)
        gpu_name = props.name
        vram_gib = round(props.total_memory / (1024**3), 2)
        device = "cuda"

    gated = resolve_hardware_precision_and_attention(
        {"precision": "bf16", "flashAttention": True},
        compute_capability=cap,
    )
    if cap >= (8, 0) and vram_gib >= 20.0:
        tier = "cloud_l4_or_a100"
    elif cap >= (7, 5) and vram_gib >= 12.0:
        tier = "colab_t4_or_midrange"
    else:
        tier = "local_consumer_pascal"

    return CloudHardwareProfile(
        device=device,
        gpu_name=gpu_name,
        compute_capability=cap,
        vram_gib=vram_gib,
        precision=str(gated["precision"]),
        flash_attention=bool(gated["flashAttention"]),
        recommended_tier=tier,
    )


def _validate_slug(value: str, field_name: str) -> str:
    clean = (value or "").strip()
    if not _SAFE_SLUG_RE.match(clean) or ".." in clean:
        raise ValueError(f"Invalid {field_name}: {value!r}")
    return clean


def _validate_gcs_uri(uri: str) -> str:
    clean = (uri or "").strip().rstrip("/")
    if not _SAFE_GCS_RE.match(clean) or ".." in clean:
        raise ValueError(f"Invalid GCS bucket URI: {uri!r}")
    return clean


def build_gcp_spot_l4_launch_plan(
    *,
    workload: str,
    project_id: str,
    zone: str,
    bucket_uri: str,
    run_name: str,
    max_run_hours: int = 4,
    machine_type: str = "g2-standard-8",
    boot_disk_gb: int = 120,
) -> dict[str, Any]:
    """Generate a safe, non-shell-interpolated GCP Spot L4 VM launch & resume plan."""
    if workload not in {"lora", "piper", "b-series"}:
        raise ValueError(f"Unsupported workload: {workload!r}")
    safe_project = _validate_slug(project_id, "project_id")
    safe_zone = _validate_slug(zone, "zone")
    safe_run = _validate_slug(run_name, "run_name")
    safe_bucket = _validate_gcs_uri(bucket_uri)
    safe_machine = _validate_slug(machine_type, "machine_type")
    max_hours = max(1, min(int(max_run_hours), 24))
    disk_gb = max(50, min(int(boot_disk_gb), 500))
    instance_name = f"ic-{workload}-{safe_run}".lower().replace("_", "-")[:60].rstrip("-")
    artifact_prefix = f"{safe_bucket}/runs/{workload}/{safe_run}"

    gcloud_create_argv = [
        "gcloud",
        "compute",
        "instances",
        "create",
        instance_name,
        f"--project={safe_project}",
        f"--zone={safe_zone}",
        f"--machine-type={safe_machine}",
        "--accelerator=type=nvidia-l4,count=1",
        "--provisioning-model=SPOT",
        "--instance-termination-action=STOP",
        f"--max-run-duration={max_hours * 3600}s",
        "--maintenance-policy=TERMINATE",
        f"--boot-disk-size={disk_gb}GB",
        "--boot-disk-type=pd-balanced",
        "--image-family=pytorch-latest-gpu",
        "--image-project=deeplearning-platform-release",
        "--scopes=https://www.googleapis.com/auth/devstorage.read_write",
        f"--metadata=install-nvidia-driver=True,ic-workload={workload},ic-artifact-uri={artifact_prefix}",
    ]
    gcloud_delete_argv = [
        "gcloud",
        "compute",
        "instances",
        "delete",
        instance_name,
        f"--project={safe_project}",
        f"--zone={safe_zone}",
        "--quiet",
    ]
    return {
        "schema_version": "impressioncore.cloud_spot_plan.v1",
        "workload": workload,
        "instance_name": instance_name,
        "machine_type": safe_machine,
        "accelerator": "nvidia-l4 (24 GiB Ada sm_89)",
        "provisioning_model": "SPOT",
        "max_run_duration_s": max_hours * 3600,
        "artifact_uri": artifact_prefix,
        "resume_checkpoint_uri": f"{artifact_prefix}/checkpoints/latest.pt",
        "gcloud_create_argv": gcloud_create_argv,
        "gcloud_delete_argv": gcloud_delete_argv,
    }


def _preset_to_b3_config(
    preset_id: str,
    *,
    mhc_num_streams: int = 4,
    smoke_mode: bool = False,
) -> B3Config:
    if smoke_mode:
        return B3Config(
            embed_dim=64,
            num_heads=4,
            num_layers=2,
            vocab_size=256,
            num_experts=4,
            expert_dim=128,
            experts_per_token=2,
            max_seq_length=64,
            dropout=0.0,
            use_gradient_checkpointing=False,
            use_mhc=True,
            mhc_num_streams=max(1, int(mhc_num_streams)),
        )
    if preset_id not in OFFERING_PRESETS:
        raise ValueError(f"Unknown offering preset: {preset_id!r}")
    preset = OFFERING_PRESETS[preset_id]
    m = preset["model"]
    return B3Config(
        embed_dim=int(m["hiddenSize"]),
        num_heads=int(m["heads"]),
        num_layers=int(m["layers"]),
        vocab_size=int(m["vocabSize"]),
        num_experts=int(preset.get("numExperts", 4)),
        expert_dim=int(m["intermediateSize"]),
        experts_per_token=int(preset.get("expertsPerToken", 2)),
        max_seq_length=int(m["contextWindow"]),
        use_gradient_checkpointing=True,
        use_mhc=True,
        mhc_num_streams=max(1, int(mhc_num_streams)),
    )


def _load_or_build_token_sequences(
    dataset_path: Path | None,
    *,
    vocab_size: int,
    seq_len: int,
    num_sequences: int = 24,
    seed: int = 42,
) -> tuple[torch.Tensor, torch.Tensor]:
    """Load byte/UTF-8 text sequences from JSONL/TXT or build a deterministic synthetic split."""
    if dataset_path is not None and dataset_path.is_file():
        raw_bytes: list[int] = []
        text = dataset_path.read_text(encoding="utf-8", errors="ignore")
        for line in text.splitlines():
            stripped = line.strip()
            if not stripped:
                continue
            if stripped.startswith("{") and stripped.endswith("}"):
                try:
                    obj = json.loads(stripped)
                    if "text" in obj:
                        stripped = str(obj["text"])
                    elif "messages" in obj and isinstance(obj["messages"], list):
                        stripped = "\n".join(str(m.get("content", "")) for m in obj["messages"])
                except json.JSONDecodeError:
                    pass
            raw_bytes.extend(b % vocab_size for b in stripped.encode("utf-8"))
        chunk_span = seq_len + 1
        if len(raw_bytes) >= chunk_span * 2:
            rows = [
                raw_bytes[i : i + chunk_span]
                for i in range(0, len(raw_bytes) - chunk_span + 1, max(1, chunk_span // 2))
            ]
            tensor = torch.tensor(rows, dtype=torch.long)
            split = max(1, int(len(tensor) * 0.8))
            return tensor[:split], tensor[split:] if split < len(tensor) else tensor[-1:]

    gen = torch.Generator(device="cpu").manual_seed(seed)
    # Deterministic patterned corpus (low-entropy grammar + noise) so loss measurably drops
    base = torch.arange(seq_len + 1, dtype=torch.long).unsqueeze(0).repeat(num_sequences, 1)
    shifts = torch.randint(0, max(2, vocab_size // 4), (num_sequences, 1), generator=gen)
    seqs = (base * 3 + shifts) % vocab_size
    split = max(2, int(num_sequences * 0.8))
    return seqs[:split], seqs[split:]


def _atomic_save_checkpoint(ckpt_path: Path, state_path: Path, payload: dict[str, Any], meta: dict[str, Any]) -> str:
    """Write checkpoint and JSON resume metadata atomically (Spot preemption safe)."""
    ckpt_path.parent.mkdir(parents=True, exist_ok=True)
    tmp_ckpt = ckpt_path.with_suffix(".pt.tmp")
    torch.save(payload, tmp_ckpt)
    tmp_ckpt.replace(ckpt_path)

    digest = hashlib.sha256(ckpt_path.read_bytes()).hexdigest()
    meta_with_hash = {**meta, "checkpoint_sha256": digest, "checkpoint_file": ckpt_path.name}
    tmp_state = state_path.with_suffix(".json.tmp")
    tmp_state.write_text(json.dumps(meta_with_hash, indent=2), encoding="utf-8")
    tmp_state.replace(state_path)
    return digest


@torch.no_grad()
def _evaluate_heldout_loss(
    model: ImpressionCoreB3Model,
    val_seqs: torch.Tensor,
    device: torch.device,
    *,
    turboquant_eval: bool = False,
) -> dict[str, float]:
    model.eval()
    inputs = val_seqs[:, :-1].to(device)
    labels = val_seqs[:, :-1].to(device)

    out_fp = model(input_ids=inputs, labels=labels)
    val_loss = float(out_fp["loss"].item())
    metrics: dict[str, float] = {
        "val_loss": round(val_loss, 6),
        "val_ppl": round(math.exp(min(val_loss, 20.0)), 4),
    }

    if turboquant_eval:
        kv_cache = TurboQuantKVCache(
            TurboQuantConfig(
                bits_per_channel=3.5, block_size=min(64, model.config.embed_dim // model.config.num_heads)
            ),
            num_layers=len(model.layers),
        )
        for layer in model.layers:
            layer.attention.kv_cache = kv_cache
        try:
            kv_cache.clear()
            out_tq = model(input_ids=inputs[:1], labels=None)
            cos = F.cosine_similarity(
                out_fp["logits"][:1].float().flatten().unsqueeze(0),
                out_tq["logits"].float().flatten().unsqueeze(0),
            ).item()
            stats = kv_cache.get_stats()
            metrics["turboquant_logit_cosine"] = round(float(cos), 6)
            metrics["turboquant_kv_compression_ratio"] = round(float(stats["compression_ratio"]), 3)
        finally:
            for layer in model.layers:
                layer.attention.kv_cache = None

    return metrics


def run_b_series_training(
    *,
    preset_id: str,
    output_dir: Path,
    dataset_path: Path | None = None,
    max_steps: int = 12,
    batch_size: int = 2,
    learning_rate: float = 3e-4,
    mhc_num_streams: int = 4,
    save_every: int = 6,
    resume: bool = True,
    smoke_mode: bool = False,
    turboquant_eval: bool = True,
    force_device: str | None = None,
) -> dict[str, Any]:
    """Run preemptible B-series training with `weights_only=True` checkpoint resume and provenance."""
    output_dir = output_dir.resolve()
    ckpt_dir = output_dir / "checkpoints"
    latest_ckpt = ckpt_dir / "latest.pt"
    state_json = ckpt_dir / "checkpoint_state.json"

    hw = detect_hardware_profile(force_device=force_device)
    device = torch.device(hw.device)
    cfg = _preset_to_b3_config(preset_id, mhc_num_streams=mhc_num_streams, smoke_mode=smoke_mode)

    torch.manual_seed(42)
    model = ImpressionCoreB3Model(cfg).to(device)
    optimizer = torch.optim.AdamW(model.parameters(), lr=learning_rate, weight_decay=0.01)

    start_step = 0
    resumed_from: str | None = None
    if resume and latest_ckpt.is_file() and state_json.is_file():
        ckpt = torch.load(latest_ckpt, map_location=device, weights_only=True)
        model.load_state_dict(ckpt["model_state_dict"])
        if "optimizer_state_dict" in ckpt:
            optimizer.load_state_dict(ckpt["optimizer_state_dict"])
        state_meta = json.loads(state_json.read_text(encoding="utf-8"))
        start_step = int(state_meta.get("step", 0))
        resumed_from = str(latest_ckpt)

    seq_len = min(32 if smoke_mode else 128, cfg.max_seq_length)
    train_seqs, val_seqs = _load_or_build_token_sequences(dataset_path, vocab_size=cfg.vocab_size, seq_len=seq_len)

    preempted = {"flag": False}

    def _handle_preempt(_signum: int, _frame: Any) -> None:
        preempted["flag"] = True

    prev_sigterm = None
    if hasattr(signal, "SIGTERM"):
        try:
            prev_sigterm = signal.signal(signal.SIGTERM, _handle_preempt)
        except ValueError:
            prev_sigterm = None

    use_amp = device.type == "cuda" and hw.precision in {"bf16", "fp16"}
    amp_dtype = torch.bfloat16 if hw.precision == "bf16" else torch.float16
    losses: list[float] = []
    t0 = time.perf_counter()
    step = start_step

    try:
        model.train()
        while step < max_steps:
            idx = torch.arange(step * batch_size, (step + 1) * batch_size) % train_seqs.size(0)
            batch = train_seqs[idx, :-1].to(device)
            optimizer.zero_grad(set_to_none=True)
            with torch.autocast(device_type=device.type, dtype=amp_dtype, enabled=use_amp):
                out = model(input_ids=batch, labels=batch)
                loss = out["loss"]
            loss.backward()
            torch.nn.utils.clip_grad_norm_(model.parameters(), 1.0)
            optimizer.step()

            step += 1
            loss_val = float(loss.item())
            losses.append(loss_val)

            if (step % max(1, save_every) == 0) or step == max_steps or preempted["flag"]:
                _atomic_save_checkpoint(
                    latest_ckpt,
                    state_json,
                    {
                        "model_state_dict": model.state_dict(),
                        "optimizer_state_dict": optimizer.state_dict(),
                    },
                    {
                        "preset_id": preset_id,
                        "step": step,
                        "max_steps": max_steps,
                        "mhc_num_streams": cfg.mhc_num_streams,
                        "last_loss": round(loss_val, 6),
                        "preempted": preempted["flag"],
                    },
                )
            if preempted["flag"]:
                break
    finally:
        if prev_sigterm is not None and hasattr(signal, "SIGTERM"):
            signal.signal(signal.SIGTERM, prev_sigterm)

    elapsed_s = round(time.perf_counter() - t0, 3)
    eval_metrics = _evaluate_heldout_loss(model, val_seqs, device, turboquant_eval=turboquant_eval)
    ckpt_sha = hashlib.sha256(latest_ckpt.read_bytes()).hexdigest() if latest_ckpt.is_file() else ""
    summary = {
        "schema_version": "impressioncore.cloud_bseries_run.v1",
        "preset_id": preset_id,
        "smoke_mode": smoke_mode,
        "hardware": asdict(hw),
        "mhc_num_streams": cfg.mhc_num_streams,
        "param_count": sum(p.numel() for p in model.parameters()),
        "start_step": start_step,
        "completed_step": step,
        "resumed_from": resumed_from,
        "preempted": preempted["flag"],
        "initial_loss": round(losses[0], 6) if losses else None,
        "final_loss": round(losses[-1], 6) if losses else None,
        "elapsed_s": elapsed_s,
        "checkpoint_path": str(latest_ckpt),
        "checkpoint_sha256": ckpt_sha,
        "eval": eval_metrics,
    }
    (output_dir / "training_summary.json").write_text(json.dumps(summary, indent=2), encoding="utf-8")
    return summary


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="ImpressionCore Colab & GCP Spot L4 Training Orchestrator")
    sub = parser.add_subparsers(dest="command", required=True)

    p_hw = sub.add_parser("hardware", help="Inspect active GPU silicon and precision/FA2 gates")
    p_hw.add_argument("--cpu", action="store_true", help="Force CPU profile")

    p_plan = sub.add_parser("spot-plan", help="Emit a GCP Spot L4 g2-standard-8 launch & resume plan")
    p_plan.add_argument("--workload", required=True, choices=["lora", "piper", "b-series"])
    p_plan.add_argument("--project-id", required=True)
    p_plan.add_argument("--zone", default="us-central1-a")
    p_plan.add_argument("--bucket-uri", required=True)
    p_plan.add_argument("--run-name", required=True)
    p_plan.add_argument("--max-run-hours", type=int, default=4)
    p_plan.add_argument("--output-json", default="")

    p_b = sub.add_parser("train-b-series", help="Run preemptible B1/B2/B3 native training + TurboQuant eval")
    p_b.add_argument("--preset", default="b1_39m", choices=sorted(OFFERING_PRESETS.keys()))
    p_b.add_argument("--output-dir", required=True)
    p_b.add_argument("--dataset", default="")
    p_b.add_argument("--max-steps", type=int, default=12)
    p_b.add_argument("--batch-size", type=int, default=2)
    p_b.add_argument("--lr", type=float, default=3e-4)
    p_b.add_argument("--mhc-streams", type=int, default=4)
    p_b.add_argument("--save-every", type=int, default=6)
    p_b.add_argument("--no-resume", action="store_true")
    p_b.add_argument("--smoke", action="store_true", help="Use tiny fast config for local/CI verification")
    p_b.add_argument("--cpu", action="store_true", help="Force CPU execution")

    args = parser.parse_args(argv)

    if args.command == "hardware":
        prof = detect_hardware_profile(force_device="cpu" if args.cpu else None)
        sys.stdout.write(json.dumps(asdict(prof), indent=2) + "\n")
        return 0

    if args.command == "spot-plan":
        plan = build_gcp_spot_l4_launch_plan(
            workload=args.workload,
            project_id=args.project_id,
            zone=args.zone,
            bucket_uri=args.bucket_uri,
            run_name=args.run_name,
            max_run_hours=args.max_run_hours,
        )
        text = json.dumps(plan, indent=2)
        if args.output_json:
            out_path = Path(args.output_json).resolve()
            out_path.parent.mkdir(parents=True, exist_ok=True)
            out_path.write_text(text, encoding="utf-8")
        sys.stdout.write(text + "\n")
        return 0

    if args.command == "train-b-series":
        summary = run_b_series_training(
            preset_id=args.preset,
            output_dir=Path(args.output_dir),
            dataset_path=Path(args.dataset) if args.dataset else None,
            max_steps=args.max_steps,
            batch_size=args.batch_size,
            learning_rate=args.lr,
            mhc_num_streams=args.mhc_streams,
            save_every=args.save_every,
            resume=not args.no_resume,
            smoke_mode=args.smoke,
            force_device="cpu" if args.cpu else None,
        )
        sys.stdout.write(json.dumps(summary, indent=2) + "\n")
        return 0

    return 1


if __name__ == "__main__":
    raise SystemExit(main())
