"""GCP Spot GPU Piper VITS Voice Fine-Tuning & ONNX Export Wrapper."""

from __future__ import annotations

import argparse
import hashlib
import json
import sys
from pathlib import Path
from typing import Any


def inspect_ljspeech_dataset(dataset_dir: Path) -> dict[str, Any]:
    """Validate LJSpeech `metadata.csv` + `wavs/*.wav` before starting GPU training."""
    meta_path = dataset_dir / "metadata.csv"
    if not meta_path.is_file():
        raise FileNotFoundError(f"Missing dataset metadata.csv at {meta_path}")

    entries: list[dict[str, str]] = []
    for raw_line in meta_path.read_text(encoding="utf-8").splitlines():
        line = raw_line.strip()
        if not line or "|" not in line:
            continue
        clip_id, transcript = line.split("|", 1)
        wav_path = dataset_dir / "wavs" / f"{clip_id.strip()}.wav"
        if not wav_path.is_file():
            raise FileNotFoundError(f"Missing wav listed in metadata.csv: {wav_path}")
        entries.append({"clip_id": clip_id.strip(), "transcript": transcript.strip()})

    if not entries:
        raise ValueError("Dataset metadata.csv contains zero valid training pairs")
    return {
        "clip_count": len(entries),
        "metadata_sha256": hashlib.sha256(meta_path.read_bytes()).hexdigest(),
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="GCP Piper VITS voice trainer and ONNX exporter")
    parser.add_argument("--dataset-dir", required=True, help="Path to curated LJSpeech dataset")
    parser.add_argument("--output-dir", required=True, help="Directory for exported .onnx + .onnx.json")
    parser.add_argument("--speaker-name", default="sovereign_user", help="Output model slug")
    parser.add_argument("--base-checkpoint", default="en_US-lessac-medium.ckpt", help="Base Piper checkpoint")
    parser.add_argument("--max-epochs", type=int, default=250, help="Fine-tuning epochs")
    parser.add_argument("--dry-run", action="store_true", help="Validate dataset and emit plan without training")
    args = parser.parse_args(argv)

    dataset_dir = Path(args.dataset_dir).resolve()
    output_dir = Path(args.output_dir).resolve()
    output_dir.mkdir(parents=True, exist_ok=True)

    summary = inspect_ljspeech_dataset(dataset_dir)
    plan = {
        "speaker_name": args.speaker_name,
        "dataset": summary,
        "base_checkpoint": args.base_checkpoint,
        "max_epochs": int(args.max_epochs),
        "commands": [
            [
                sys.executable,
                "-m",
                "piper_train.preprocess",
                "--language",
                "en-us",
                "--input-dir",
                str(dataset_dir),
                "--output-dir",
                str(output_dir / "preprocessed"),
                "--dataset-format",
                "ljspeech",
                "--single-speaker",
                "--sample-rate",
                "22050",
            ],
            [
                sys.executable,
                "-m",
                "piper_train",
                "--dataset-dir",
                str(output_dir / "preprocessed"),
                "--accelerator",
                "gpu",
                "--devices",
                "1",
                "--max_epochs",
                str(int(args.max_epochs)),
                "--resume_from_checkpoint",
                args.base_checkpoint,
                "--quality",
                "medium",
            ],
            [
                sys.executable,
                "-m",
                "piper_train.export_onnx",
                str(output_dir / "lightning_logs" / "version_0" / "checkpoints" / "last.ckpt"),
                str(output_dir / f"{args.speaker_name}.onnx"),
            ],
        ],
    }

    plan_path = output_dir / "voice_training_plan.json"
    plan_path.write_text(json.dumps(plan, indent=2), encoding="utf-8")
    sys.stdout.write(f"Validated {summary['clip_count']} clip(s); wrote training plan to {plan_path}\n")
    if args.dry_run:
        return 0

    sys.stdout.write("Execute the generated commands inside a GCP Spot GPU environment with piper-train installed.\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
