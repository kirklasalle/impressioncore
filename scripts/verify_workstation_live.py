"""Live workstation verification script for ImpressionCore hardware & local AI stack."""

from __future__ import annotations

import asyncio
import json
import subprocess
import sys
import time
from pathlib import Path

_REPO_ROOT = Path(__file__).resolve().parents[1]
if str(_REPO_ROOT) not in sys.path:
    sys.path.insert(0, str(_REPO_ROOT))


def _nvidia_smi_snapshot() -> dict[str, object]:
    try:
        proc = subprocess.run(
            [
                "nvidia-smi",
                "--query-gpu=name,memory.total,memory.used,memory.free,driver_version",
                "--format=csv,noheader,nounits",
            ],
            capture_output=True,
            text=True,
            timeout=5,
            check=False,
        )
        if proc.returncode == 0 and proc.stdout.strip():
            parts = [p.strip() for p in proc.stdout.strip().splitlines()[0].split(",")]
            return {
                "gpu": parts[0],
                "total_mib": int(parts[1]),
                "used_mib": int(parts[2]),
                "free_mib": int(parts[3]),
                "driver": parts[4],
            }
    except Exception as exc:
        return {"error": str(exc)}
    return {"error": "nvidia-smi unavailable"}


def probe_gpu_and_display() -> dict[str, object]:
    snap = _nvidia_smi_snapshot()
    adapters: list[str] = []
    try:
        proc = subprocess.run(
            [
                "powershell",
                "-NoProfile",
                "-Command",
                "(Get-CimInstance Win32_VideoController | Select-Object -ExpandProperty Name) -join '; '",
            ],
            capture_output=True,
            text=True,
            timeout=5,
            check=False,
        )
        if proc.returncode == 0 and proc.stdout.strip():
            adapters = [x.strip() for x in proc.stdout.strip().split(";") if x.strip()]
    except Exception:
        pass
    snap["display_adapters"] = adapters
    snap["igpu_active"] = any("intel" in a.lower() for a in adapters)
    return snap


def probe_kinect_live() -> dict[str, object]:
    from src.orchestrator.kinect_connector import ORB_BRIDGE_PATH, KinectConnector
    from src.orchestrator.liveness_detector import LivenessDetector
    from src.orchestrator.living_avatar_controller import LivingAvatarController
    from src.vision.sensor_provider import SensorFrame, kinect_au_to_arkit_52

    result: dict[str, object] = {"bridge_path": ORB_BRIDGE_PATH}
    kc = KinectConnector()
    if kc.bridge is not None and hasattr(kc.bridge, "GetBridgeVersion"):
        try:
            import ctypes

            kc.bridge.GetBridgeVersion.restype = ctypes.c_char_p
            ver = kc.bridge.GetBridgeVersion()
            result["bridge_version"] = ver.decode("utf-8", errors="replace") if ver else None
        except Exception as exc:
            result["bridge_version_error"] = str(exc)

    try:
        opened = bool(kc.open())
        result["opened"] = opened
        result["face_tracking_enabled"] = bool(getattr(kc, "face_tracking_enabled", False))
        result["last_hr"] = hex(getattr(kc, "last_hr", 0) & 0xFFFFFFFF)
        if not opened:
            return result

        color_shape = None
        depth_shape = None
        valid_depth_mm = None
        depth_stats = None
        face_pose = None
        mesh_count = 0
        aus: list[float] = []
        skel_joints = 0
        audio_spatial = {}
        robotics_telem = None

        ctrl = LivingAvatarController()
        liveness = LivenessDetector()

        for _ in range(25):
            ok, data = kc.read()
            if ok and isinstance(data, dict):
                if data.get("color") is not None and color_shape is None:
                    color_shape = list(data["color"].shape)
                if data.get("raw_depth") is not None:
                    rd = data["raw_depth"]
                    depth_shape = list(rd.shape)
                    mm_vals = (rd >> 3).astype("float32")
                    valid = mm_vals[(mm_vals > 400) & (mm_vals < 4500)]
                    if valid.size > 50 and valid_depth_mm is None:
                        valid_depth_mm = {
                            "min_mm": round(float(valid.min()), 1),
                            "median_mm": round(float(valid.mean()), 1),
                            "max_mm": round(float(valid.max()), 1),
                        }
                        h, w = rd.shape[:2]
                        score, rms_mm, veto, reason = liveness.analyze_depth_surface(
                            rd, (w // 4, h // 4, w // 2, h // 2)
                        )
                        depth_stats = {
                            "score": round(score, 3),
                            "residual_rms_mm": round(rms_mm, 2),
                            "depth_veto": veto,
                            "reason": reason,
                        }
                if data.get("color") is not None and hasattr(kc, "process_face"):
                    pose = kc.process_face(data["color"], data.get("raw_depth"))
                    if isinstance(pose, dict) and pose.get("success"):
                        face_pose = pose
                        mesh_count = len(kc.get_face_mesh(121))
                        aus = kc.get_face_animation_units()
                if data.get("skeleton") is not None and hasattr(kc, "serialize_skeleton"):
                    skel = kc.serialize_skeleton(data["skeleton"])
                    if isinstance(skel, dict) and isinstance(skel.get("joints"), dict):
                        skel_joints = max(skel_joints, len(skel["joints"]))
                if hasattr(kc, "get_audio_spatial_data"):
                    sp = kc.get_audio_spatial_data()
                    if sp:
                        audio_spatial = sp

                sf = SensorFrame(
                    timestamp=time.time(),
                    source="kinect_v1",
                    head_pose=face_pose
                    or {"pitch": 0.0, "yaw": 0.0, "roll": 0.0, "tx": 0.0, "ty": 0.0, "tz": 1.0},
                    blendshapes=kinect_au_to_arkit_52(aus),
                    audio_doa_deg=audio_spatial.get("source_angle") if isinstance(audio_spatial, dict) else None,
                    audio_confidence=float(audio_spatial.get("confidence", 0.0))
                    if isinstance(audio_spatial, dict)
                    else 0.0,
                    confidence=0.92 if face_pose else 0.4,
                )
                frame_state = ctrl.step(sf)
                robotics_telem = frame_state.to_robotics_telemetry()
                if color_shape and depth_shape and (face_pose or audio_spatial):
                    break
            time.sleep(0.08)

        result.update(
            {
                "color_shape": color_shape,
                "depth_shape": depth_shape,
                "valid_depth_mm": valid_depth_mm,
                "depth_liveness": depth_stats,
                "face_pose": face_pose,
                "candide3_mesh_vertices": mesh_count,
                "animation_units": [round(float(x), 4) for x in aus],
                "skeleton_joints_tracked": skel_joints,
                "audio_spatial": audio_spatial,
                "robotics_telemetry": robotics_telem,
            }
        )
    finally:
        kc.close()

    return result


def probe_piper_tts() -> dict[str, object]:
    from src.intelligence.tts_service import TTSService

    vram_before = _nvidia_smi_snapshot().get("used_mib")
    tts = TTSService(persistent_piper=True)
    try:
        t0 = time.perf_counter()
        _ = tts.synthesize_chunk("ImpressionCore workstation warmup complete.", allow_pyttsx3=False)
        cold_ms = round((time.perf_counter() - t0) * 1000.0, 2)

        t1 = time.perf_counter()
        out2 = tts.synthesize_chunk("Persistent zero VRAM Piper synthesis is online.", allow_pyttsx3=False)
        warm_ms = round((time.perf_counter() - t1) * 1000.0, 2)
    finally:
        tts.close()
    vram_after = _nvidia_smi_snapshot().get("used_mib")
    return {
        "active_backend": tts.active_backend_name(),
        "piper_bin": tts.piper_bin,
        "piper_model": tts.piper_model,
        "synth_backend_used": out2["backend"],
        "cold_synth_wall_ms": cold_ms,
        "warm_synth_wall_ms": warm_ms,
        "sample_rate": out2["sample_rate"],
        "duration_ms": out2["duration_ms"],
        "wav_bytes": len(out2["audio_bytes"]),
        "viseme_count": len(out2["visemes"]),
        "vram_before_mib": vram_before,
        "vram_after_mib": vram_after,
    }


def probe_biometrics_and_photoreal() -> dict[str, object]:
    import numpy as np

    from src.vision.biometric_encoders import FaceBiometricEncoder, VoiceprintEncoder
    from src.vision.photoreal_video_worker import PhotorealVideoWorker

    t0 = time.perf_counter()
    face_enc = FaceBiometricEncoder()
    voice_enc = VoiceprintEncoder()
    face_img = np.full((128, 128, 3), 120, dtype=np.uint8)
    face_out = face_enc.encode(face_img)
    pcm = (np.sin(np.linspace(0, 60.0, 16000)) * 12000).astype(np.int16).tobytes()
    voice_out = voice_enc.encode_pcm16(pcm)
    bio_ms = round((time.perf_counter() - t0) * 1000.0, 2)

    worker = PhotorealVideoWorker()
    worker.set_reference_image(face_img)
    r0 = time.perf_counter()
    jpg = worker.render_jpeg({"head_pose": {"yaw": 4.0}, "blendshapes": {"jawOpen": 0.6}, "gaze": {"blink": 0.1}})
    render_ms = round((time.perf_counter() - r0) * 1000.0, 2)

    return {
        "face_backend": face_out["backend"],
        "face_dim": face_out["dim"],
        "voice_backend": voice_out["backend"],
        "voice_dim": voice_out["dim"],
        "biometric_cpu_ms": bio_ms,
        "photoreal_backend": worker.active_backend(),
        "photoreal_render_ms": render_ms,
        "photoreal_jpeg_bytes": len(jpg),
    }


async def _benchmark_stream(backend, model_label: str, *, no_think: bool = True) -> dict[str, object]:
    t0 = time.perf_counter()
    ttft_ms = None
    tokens: list[str] = []
    async for delta in backend.generate_stream(
        "Reply in one short sentence confirming you are ready.",
        system_prompt="Be concise.",
        max_tokens=48,
        temperature=0.2,
        no_think=no_think,
    ):
        if ttft_ms is None:
            ttft_ms = round((time.perf_counter() - t0) * 1000.0, 2)
        tokens.append(delta)
    total_ms = round((time.perf_counter() - t0) * 1000.0, 2)
    text = "".join(tokens).strip()
    approx_toks = max(1, len(text.split()))
    decode_s = max(0.001, (total_ms - (ttft_ms or 0.0)) / 1000.0)
    return {
        "backend": model_label,
        "ttft_ms": ttft_ms,
        "total_ms": total_ms,
        "chunks": len(tokens),
        "approx_words_per_s": round(approx_toks / decode_s, 1),
        "response_preview": text[:160],
    }


async def probe_llms() -> dict[str, object]:
    from agent0core.core.llama_cpp_supervisor import LlamaCppSupervisor
    from agent0core.core.llm_backend import LlamaCppBackend, OllamaBackend

    report: dict[str, object] = {}

    ollama_probe = OllamaBackend()
    report["ollama_available"] = ollama_probe.is_available()
    if ollama_probe.is_available():
        installed = ollama_probe.list_models()
        report["ollama_installed_count"] = len(installed)
        bench_targets = [m for m in ("gemma3:1b", "llama3.2:3b") if m in installed]
        ollama_runs = []
        for model_name in bench_targets:
            try:
                res = await _benchmark_stream(OllamaBackend(model=model_name), f"ollama:{model_name}")
                res["vram_mib"] = _nvidia_smi_snapshot().get("used_mib")
                ollama_runs.append(res)
            except Exception as exc:
                ollama_runs.append({"backend": f"ollama:{model_name}", "error": str(exc)})
        report["ollama_benchmarks"] = ollama_runs

    sup = LlamaCppSupervisor(base_port=8085, max_slots=1, default_context=2048)
    models = sup.discover_local_models()
    report["llama_binary"] = sup.binary_path
    report["discovered_ggufs"] = models
    gguf_path = sup.get_model_path("Qwen3-1.7B-Q4_K_M")
    if Path(sup.binary_path).exists() and gguf_path:
        try:
            await sup.load_model(
                gguf_path,
                "Qwen3-1.7B-Q4_K_M",
                ctx_size=2048,
                gpu_layers=99,
                cache_type_k="q8_0",
                cache_type_v="q8_0",
                jinja=True,
            )
            ready = False
            deadline = time.time() + 45.0
            last_snap = {}
            while time.time() < deadline:
                last_snap = sup.get_snapshot()[0]
                if last_snap["status"] == "ready":
                    ready = True
                    break
                if last_snap["status"] == "error":
                    report["llama_cpp_error"] = last_snap["error"]
                    break
                await asyncio.sleep(0.5)
            report["llama_cpp_slot"] = last_snap

            if ready:
                backend = LlamaCppBackend(port=sup.slots[0].port)
                bench = await _benchmark_stream(backend, "llama_cpp:Qwen3-1.7B-Q4_K_M", no_think=True)
                bench["vram_mib"] = _nvidia_smi_snapshot().get("used_mib")
                report["llama_cpp_benchmark"] = bench
            elif "llama_cpp_error" not in report:
                report["llama_cpp_error"] = "Timed out waiting for llama-server slot readiness"
        except Exception as exc:
            report["llama_cpp_error"] = str(exc)
        finally:
            sup.unload_model("Qwen3-1.7B-Q4_K_M")
    return report


def main() -> int:
    summary = {
        "gpu_display": probe_gpu_and_display(),
        "kinect_v1": probe_kinect_live(),
        "piper_tts": probe_piper_tts(),
        "biometrics_and_photoreal": probe_biometrics_and_photoreal(),
        "llms": asyncio.run(probe_llms()),
    }
    sys.stdout.write(json.dumps(summary, indent=2, default=str) + "\n")
    sys.stdout.flush()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
