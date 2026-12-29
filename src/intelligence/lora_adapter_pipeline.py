"""GCP Spot LoRA Adapter Pipeline & Local GGUF Registry for Living Avatar & Nexus-L/MCP."""

from __future__ import annotations

import hashlib
import json
import re
from pathlib import Path
from typing import Any

from src.orchestrator.unified_triad import SAFE_LLM_NEXUS_COMMANDS

_SAFE_SLUG_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$")
_NEXUS_EXPR_RE = re.compile(r"\(([A-Z][A-Z0-9_-]*)\b")
_DISALLOWED_LAW8_TOKENS = ("COGNITIVESTATE.DECEPTIVE", "COGNITIVE_STATE.DECEPTIVE", "DECEPTIVE_GAZE", "DECEPTION_SCORE")
_CANONICAL_MCP_SERVERS = frozenset({"goliath", "ids", "eds", "ipa", "vrgc", "dpa", "web-search", "loc"})


def _validate_slug(value: str, field: str) -> str:
    cleaned = (value or "").strip()
    if not _SAFE_SLUG_RE.fullmatch(cleaned) or ".." in cleaned:
        raise ValueError(f"Unsafe {field}: {value!r}")
    return cleaned


def validate_training_assistant_text(text: str) -> tuple[bool, str | None]:
    """Ensure every Nexus-L S-expression in training targets uses `SAFE_LLM_NEXUS_COMMANDS` and Law 8 neutrality."""
    upper = (text or "").upper()
    for banned in _DISALLOWED_LAW8_TOKENS:
        if banned in upper:
            return False, f"disallowed_law8_token:{banned}"

    for match in _NEXUS_EXPR_RE.finditer(text or ""):
        verb = match.group(1)
        if verb not in SAFE_LLM_NEXUS_COMMANDS:
            return False, f"unsafe_nexus_command:{verb}"
    return True, None


class AvatarLoRADatasetBuilder:
    """Curates validated ChatML JSONL pairs for Qwen3-1.7B / Qwen2.5-3B persona, Nexus-L, and MCP dispatch."""

    def __init__(self, output_dir: Path | str, adapter_name: str = "avatar_persona_nexus") -> None:
        self.output_dir = Path(output_dir).resolve()
        self.output_dir.mkdir(parents=True, exist_ok=True)
        self.adapter_name = _validate_slug(adapter_name, "adapter_name")
        self.jsonl_path = self.output_dir / "dataset.jsonl"
        self.manifest_path = self.output_dir / "dataset_manifest.json"
        self._records: list[dict[str, Any]] = []

    def add_sample(
        self,
        *,
        user_prompt: str,
        assistant_response: str,
        system_prompt: str = "You are ImpressionCore, a helpful, concise living avatar aligned with the 10 Laws.",
        category: str = "persona",
    ) -> dict[str, Any]:
        cat = category.strip().lower()
        if cat not in {"persona", "nexus_l", "mcp_tool"}:
            raise ValueError(f"Unsupported category: {category}")
        user_clean = (user_prompt or "").strip()
        asst_clean = (assistant_response or "").strip()
        if not user_clean or not asst_clean:
            return {"accepted": False, "reason": "empty_prompt_or_response"}

        safe_ok, reason = validate_training_assistant_text(asst_clean)
        if not safe_ok:
            return {"accepted": False, "reason": reason}

        if cat == "mcp_tool":
            try:
                parsed = json.loads(asst_clean)
            except json.JSONDecodeError:
                return {"accepted": False, "reason": "mcp_tool_sample_not_json"}
            server = str(parsed.get("server") or "").strip()
            if server not in _CANONICAL_MCP_SERVERS or not parsed.get("method"):
                return {"accepted": False, "reason": "invalid_mcp_target"}

        record = {
            "category": cat,
            "messages": [
                {"role": "system", "content": system_prompt},
                {"role": "user", "content": user_clean},
                {"role": "assistant", "content": asst_clean},
            ],
        }
        self._records.append(record)
        return {"accepted": True, "count": len(self._records)}

    def export(self) -> dict[str, Any]:
        lines = [json.dumps(r, ensure_ascii=False, separators=(",", ":")) for r in self._records]
        content = ("\n".join(lines) + "\n") if lines else ""
        self.jsonl_path.write_text(content, encoding="utf-8")

        counts: dict[str, int] = {"persona": 0, "nexus_l": 0, "mcp_tool": 0}
        for rec in self._records:
            counts[rec["category"]] = counts.get(rec["category"], 0) + 1

        sha256 = hashlib.sha256(content.encode()).hexdigest()
        manifest = {
            "schema_version": "impressioncore.lora_dataset.v1",
            "adapter_name": self.adapter_name,
            "jsonl_path": str(self.jsonl_path),
            "sample_count": len(self._records),
            "category_counts": counts,
            "sha256": sha256,
        }
        self.manifest_path.write_text(json.dumps(manifest, indent=2), encoding="utf-8")
        return manifest


def build_gcp_lora_training_plan(
    *,
    project_id: str,
    bucket_uri: str,
    adapter_name: str,
    dataset_dir: Path | str,
    base_model: str = "Qwen/Qwen3-1.7B",
    gpu_type: str = "nvidia-l4",
    zone: str = "us-central1-a",
    lora_rank: int = 16,
    max_steps: int = 600,
    max_run_hours: int = 3,
) -> dict[str, Any]:
    """Generate a cost-capped GCP Spot GPU QLoRA -> merged GGUF Q4_K_M pipeline plan."""
    proj = _validate_slug(project_id, "project_id")
    adapter = _validate_slug(adapter_name, "adapter_name")
    gpu = _validate_slug(gpu_type, "gpu_type")
    zone_clean = _validate_slug(zone, "zone")

    bucket = (bucket_uri or "").strip().rstrip("/")
    if not bucket.startswith("gs://"):
        raise ValueError("bucket_uri must begin with gs://")

    max_sec = max(1800, min(43200, int(max_run_hours) * 3600))
    gguf_name = f"{adapter}.Q4_K_M.gguf"
    remote_ds = f"{bucket}/lora_datasets/{adapter}"
    remote_out = f"{bucket}/lora_models/{adapter}"
    instance_name = f"ic-lora-{adapter.lower().replace('_', '-')}"[:50]

    return {
        "schema_version": "impressioncore.gcp_lora_plan.v1",
        "project_id": proj,
        "zone": zone_clean,
        "gpu_type": gpu,
        "provisioning_model": "SPOT",
        "max_run_duration_s": max_sec,
        "base_model": base_model,
        "lora_rank": int(lora_rank),
        "max_steps": int(max_steps),
        "expected_local_artifact": gguf_name,
        "steps": [
            {
                "name": "upload_chatml_dataset",
                "command": ["gcloud", "storage", "cp", "--recursive", str(Path(dataset_dir).resolve()), remote_ds],
            },
            {
                "name": "launch_spot_gpu_worker",
                "command": [
                    "gcloud",
                    "compute",
                    "instances",
                    "create",
                    instance_name,
                    f"--project={proj}",
                    f"--zone={zone_clean}",
                    "--machine-type=g2-standard-8" if gpu == "nvidia-l4" else "--machine-type=n1-standard-8",
                    f"--accelerator=type={gpu},count=1",
                    "--provisioning-model=SPOT",
                    "--instance-termination-action=DELETE",
                    f"--max-run-duration={max_sec}s",
                    "--maintenance-policy=TERMINATE",
                ],
            },
            {
                "name": "train_merge_and_quantize_q4_k_m",
                "command": [
                    "python3",
                    "scripts/gcp_train_avatar_lora.py",
                    "--dataset-jsonl",
                    "./dataset/dataset.jsonl",
                    "--output-dir",
                    "./out",
                    "--base-model",
                    base_model,
                    "--adapter-name",
                    adapter,
                    "--lora-rank",
                    str(int(lora_rank)),
                    "--max-steps",
                    str(int(max_steps)),
                ],
            },
            {
                "name": "download_gguf_q4_k_m",
                "command": ["gcloud", "storage", "cp", f"{remote_out}/{gguf_name}", "models/"],
            },
        ],
    }


class LocalGGUFAdapterRegistry:
    """Validates quantized GGUF artifacts against GTX 1050 Ti VRAM budgets and path confinement."""

    STOCK_VRAM_BUDGET_GB = 2.65
    IGPU_OFFLOAD_VRAM_BUDGET_GB = 3.25

    def __init__(self, models_dir: Path | str, *, igpu_display_offload: bool = False) -> None:
        self.models_dir = Path(models_dir).resolve()
        self.models_dir.mkdir(parents=True, exist_ok=True)
        self.igpu_display_offload = igpu_display_offload

    @property
    def max_model_file_gb(self) -> float:
        return self.IGPU_OFFLOAD_VRAM_BUDGET_GB if self.igpu_display_offload else self.STOCK_VRAM_BUDGET_GB

    def validate_and_register(self, gguf_path: Path | str, alias: str) -> dict[str, Any]:
        clean_alias = _validate_slug(alias, "alias")
        path = Path(gguf_path).resolve(strict=False)
        if not path.is_relative_to(self.models_dir):
            raise ValueError(f"GGUF path '{path}' outside allowed models directory '{self.models_dir}'")
        if not path.is_file() or path.stat().st_size < 4:
            raise FileNotFoundError(f"GGUF file missing or empty: {path}")

        with open(path, "rb") as f:
            magic = f.read(4)
        if magic != b"GGUF":
            raise ValueError(f"Invalid GGUF header magic {magic!r} in {path.name}")

        size_gb = path.stat().st_size / float(1024**3)
        if size_gb > self.max_model_file_gb:
            raise ValueError(
                f"Model '{path.name}' ({size_gb:.2f} GiB) exceeds GTX 1050 Ti duplex budget ({self.max_model_file_gb:.2f} GiB)"
            )

        digest = hashlib.sha256(path.read_bytes()).hexdigest()
        return {
            "alias": clean_alias,
            "model_path": str(path),
            "size_gb": round(size_gb, 4),
            "sha256": digest,
            "supervisor_kwargs": {
                "model_path": str(path),
                "model_alias": clean_alias,
                "ctx_size": 4096,
                "flash_attn": False,
                "cache_type_k": "q8_0",
                "cache_type_v": "q8_0",
                "jinja": True,
            },
        }
