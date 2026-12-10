"""GCP Spot GPU LoRA Fine-Tuning & GGUF Q4_K_M Export CLI for Avatar Persona + Nexus-L/MCP."""

from __future__ import annotations

import argparse
import hashlib
import json
import sys
from pathlib import Path
from typing import Any

_REPO_ROOT = Path(__file__).resolve().parents[1]
if str(_REPO_ROOT) not in sys.path:
    sys.path.insert(0, str(_REPO_ROOT))

from src.intelligence.lora_adapter_pipeline import validate_training_assistant_text


def validate_chatml_jsonl(jsonl_path: Path) -> dict[str, Any]:
    """Verify ChatML JSONL format, safety allowlist, and Law 8 neutrality before GPU launch."""
    if not jsonl_path.is_file():
        raise FileNotFoundError(f"Dataset JSONL not found: {jsonl_path}")

    sample_count = 0
    for idx, raw_line in enumerate(jsonl_path.read_text(encoding="utf-8").splitlines(), start=1):
        line = raw_line.strip()
        if not line:
            continue
        obj = json.loads(line)
        messages = obj.get("messages")
        if not isinstance(messages, list) or len(messages) < 2:
            raise ValueError(f"Line {idx}: missing valid ChatML messages list")
        for msg in messages:
            if msg.get("role") == "assistant":
                ok, reason = validate_training_assistant_text(str(msg.get("content") or ""))
                if not ok:
                    raise ValueError(f"Line {idx}: unsafe training target ({reason})")
        sample_count += 1

    if sample_count == 0:
        raise ValueError("Dataset JSONL contains zero training samples")
    return {
        "sample_count": sample_count,
        "dataset_sha256": hashlib.sha256(jsonl_path.read_bytes()).hexdigest(),
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="GCP Spot LoRA trainer and Q4_K_M GGUF exporter")
    parser.add_argument("--dataset-jsonl", required=True, help="Path to validated ChatML JSONL dataset")
    parser.add_argument("--output-dir", required=True, help="Output directory for LoRA/merged/GGUF artifacts")
    parser.add_argument("--base-model", default="Qwen/Qwen3-1.7B", help="Base HuggingFace model ID")
    parser.add_argument("--adapter-name", default="avatar_persona_nexus", help="Adapter output slug")
    parser.add_argument("--lora-rank", type=int, default=16, help="LoRA rank r")
    parser.add_argument("--max-steps", type=int, default=600, help="Maximum training optimizer steps")
    parser.add_argument("--dry-run", action="store_true", help="Validate dataset and write execution plan only")
    args = parser.parse_args(argv)

    jsonl_path = Path(args.dataset_jsonl).resolve()
    output_dir = Path(args.output_dir).resolve()
    output_dir.mkdir(parents=True, exist_ok=True)

    summary = validate_chatml_jsonl(jsonl_path)
    merged_dir = output_dir / "merged_hf"
    f16_gguf = output_dir / f"{args.adapter_name}.f16.gguf"
    q4_gguf = output_dir / f"{args.adapter_name}.Q4_K_M.gguf"

    plan = {
        "base_model": args.base_model,
        "adapter_name": args.adapter_name,
        "lora_rank": int(args.lora_rank),
        "max_steps": int(args.max_steps),
        "dataset": summary,
        "commands": [
            [
                sys.executable,
                "-m",
                "trl.scripts.sft",
                "--model_name_or_path",
                args.base_model,
                "--dataset_name",
                str(jsonl_path),
                "--use_peft",
                "--lora_r",
                str(int(args.lora_rank)),
                "--max_steps",
                str(int(args.max_steps)),
                "--output_dir",
                str(output_dir / "lora_ckpt"),
            ],
            [
                sys.executable,
                "convert_hf_to_gguf.py",
                str(merged_dir),
                "--outfile",
                str(f16_gguf),
                "--outtype",
                "f16",
            ],
            [
                "llama-quantize",
                str(f16_gguf),
                str(q4_gguf),
                "Q4_K_M",
            ],
        ],
    }

    plan_path = output_dir / "avatar_lora_plan.json"
    plan_path.write_text(json.dumps(plan, indent=2), encoding="utf-8")
    sys.stdout.write(f"Validated {summary['sample_count']} ChatML sample(s); wrote plan to {plan_path}\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
