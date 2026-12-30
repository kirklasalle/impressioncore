# ImpressionCore Cloud Training Suite (Google Colab & GCP Spot L4)

All heavy model training, LoRA fine-tuning, and Piper VITS voice cloning run on cloud Ampere/Ada GPUs (**Google Colab T4/L4** or **GCP Spot `g2-standard-8` NVIDIA L4 24 GiB**) while keeping your local workstation strictly inside the **GTX 1050 Ti 3.0 GiB safe active VRAM** envelope for 60 FPS native inference.

## Turnkey Notebooks

| Notebook | Workload | Recommended Silicon | Local Artifact Target |
| --- | --- | --- | --- |
| [`colab_qwen3_1_7b_lora_l4.ipynb`](colab_qwen3_1_7b_lora_l4.ipynb) | `Qwen/Qwen3-1.7B` Persona + Nexus-L/MCP LoRA + `Q4_K_M` GGUF export | Colab L4 / T4 or GCP Spot L4 | `models/<adapter>.Q4_K_M.gguf` |
| [`colab_piper_vits_voice_l4.ipynb`](colab_piper_vits_voice_l4.ipynb) | Sovereign Piper VITS voice fine-tuning (`22,050 Hz` mono) + ONNX export | Colab L4 / T4 or GCP Spot L4 | `static/voices/<speaker>.onnx` + `.onnx.json` |
| [`colab_b_series_training_l4.ipynb`](colab_b_series_training_l4.ipynb) | Native `B1/B2/B3` training with 4×4 `mHC` (`NOV-01`) & TurboQuant 3.5-bit eval (`NOV-02`) | Colab L4 (`b1`/`b2`/`b3_504m`) or A100 (`b3_3b`) | `checkpoints/<preset>/latest.pt` |

## Shared CLI & GCP Spot L4 Orchestrator

Inspect active hardware capability and precision/FA2 gates:

```bash
python scripts/cloud_train_orchestrator.py hardware
```

Generate a preemptible GCP Spot L4 (`g2-standard-8`, `nvidia-l4`) launch & resume plan:

```bash
python scripts/cloud_train_orchestrator.py spot-plan \
  --workload lora \
  --project-id your-gcp-project \
  --zone us-central1-a \
  --bucket-uri gs://your-impressioncore-bucket \
  --run-name qwen3-avatar-v1 \
  --max-run-hours 2
```

Run a fast local/CI smoke test of the preemptible B-Series trainer with 4×4 `mHC` and TurboQuant KV evaluation:

```bash
python scripts/cloud_train_orchestrator.py train-b-series \
  --preset b1_39m \
  --output-dir G:\ImpressionCore_Runtime\tmp\bseries_smoke \
  --max-steps 8 \
  --mhc-streams 4 \
  --smoke
```
