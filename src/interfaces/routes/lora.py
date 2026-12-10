"""FastAPI endpoints for Avatar Persona & Nexus-L/MCP GCP Spot LoRA Training."""

from __future__ import annotations

import json
import shutil
from pathlib import Path
from typing import Any

from fastapi import APIRouter, HTTPException
from pydantic import BaseModel

from src.intelligence.lora_adapter_pipeline import (
    AvatarLoRADatasetBuilder,
    LocalGGUFAdapterRegistry,
    build_gcp_lora_training_plan,
)

router = APIRouter()

_PROJECT_ROOT = Path(__file__).resolve().parents[3]
_DEFAULT_LORA_DIR = _PROJECT_ROOT / "data" / "lora_datasets" / "avatar_persona"
_DEFAULT_ADAPTERS_DIR = _PROJECT_ROOT / "models"


class LoRASampleRequest(BaseModel):
    user_prompt: str
    assistant_response: str
    category: str = "persona"
    system_prompt: str | None = None
    adapter_name: str = "avatar_persona_nexus"


class GCPLoRAPlanRequest(BaseModel):
    project_id: str
    bucket_uri: str
    adapter_name: str = "avatar_persona_nexus"
    base_model: str = "Qwen/Qwen3-1.7B"
    gpu_type: str = "nvidia-l4"
    zone: str = "us-central1-a"
    max_steps: int = 400
    max_run_hours: int = 3


class RegisterLoRARequest(BaseModel):
    adapter_name: str
    gguf_path: str
    vram_ceiling_gb: float = 3.0


def _load_curated_builder(dataset_dir: Path, adapter_name: str = "avatar_persona_nexus") -> AvatarLoRADatasetBuilder:
    builder = AvatarLoRADatasetBuilder(dataset_dir, adapter_name=adapter_name)
    if builder.jsonl_path.exists():
        with open(builder.jsonl_path, encoding="utf-8") as fh:
            for line in fh:
                raw = line.strip()
                if raw:
                    builder._records.append(json.loads(raw))
    return builder


def _list_gguf_models(models_dir: Path) -> list[dict[str, Any]]:
    if not models_dir.exists():
        return []
    out: list[dict[str, Any]] = []
    for p in sorted(models_dir.glob("*.gguf")):
        if p.name.lower().startswith("mmproj-"):
            continue
        out.append({"alias": p.stem, "path": str(p), "size_mb": round(p.stat().st_size / (1024**2), 2)})
    return out


@router.get("/v1/lora/status")
async def get_lora_status() -> dict[str, Any]:
    builder = _load_curated_builder(_DEFAULT_LORA_DIR)
    reg = LocalGGUFAdapterRegistry(_DEFAULT_ADAPTERS_DIR)
    return {
        "status": "OK",
        "gcloud_installed": shutil.which("gcloud") is not None,
        "dataset_dir": str(builder.output_dir),
        "sample_count": len(builder._records),
        "models_dir": str(reg.models_dir),
        "registered_adapters": _list_gguf_models(reg.models_dir),
    }


@router.post("/v1/lora/sample")
async def add_lora_sample(req: LoRASampleRequest) -> dict[str, Any]:
    try:
        builder = _load_curated_builder(_DEFAULT_LORA_DIR, adapter_name=req.adapter_name)
        kwargs: dict[str, Any] = {
            "user_prompt": req.user_prompt,
            "assistant_response": req.assistant_response,
            "category": req.category,
        }
        if req.system_prompt:
            kwargs["system_prompt"] = req.system_prompt
        res = builder.add_sample(**kwargs)
    except ValueError as exc:
        raise HTTPException(status_code=400, detail=str(exc)) from exc

    if not res.get("accepted"):
        raise HTTPException(status_code=400, detail=str(res.get("reason") or "Sample rejected"))

    manifest = builder.export()
    return {"accepted": True, "sample_count": manifest["sample_count"], "manifest": manifest}


@router.post("/v1/lora/gcp/plan")
async def generate_gcp_lora_plan(req: GCPLoRAPlanRequest) -> dict[str, Any]:
    try:
        return build_gcp_lora_training_plan(
            project_id=req.project_id,
            bucket_uri=req.bucket_uri,
            adapter_name=req.adapter_name,
            dataset_dir=_DEFAULT_LORA_DIR,
            base_model=req.base_model,
            gpu_type=req.gpu_type,
            zone=req.zone,
            max_steps=req.max_steps,
            max_run_hours=req.max_run_hours,
        )
    except ValueError as exc:
        raise HTTPException(status_code=400, detail=str(exc)) from exc


@router.post("/v1/lora/register")
async def register_local_lora_adapter(req: RegisterLoRARequest) -> dict[str, Any]:
    reg = LocalGGUFAdapterRegistry(
        _DEFAULT_ADAPTERS_DIR,
        igpu_display_offload=float(req.vram_ceiling_gb) >= 3.1,
    )
    try:
        rec = reg.validate_and_register(req.gguf_path, alias=req.adapter_name)
        return {"status": "REGISTERED", "adapter": rec}
    except (ValueError, FileNotFoundError) as exc:
        raise HTTPException(status_code=400, detail=str(exc)) from exc
