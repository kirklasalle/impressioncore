"""FastAPI endpoints & WebSocket stream for Dual-Mode Living Avatar and Robotics Telemetry."""

from __future__ import annotations

import asyncio
import json
from pathlib import Path
from typing import Any

from fastapi import APIRouter, HTTPException, WebSocket, WebSocketDisconnect
from fastapi.responses import Response, StreamingResponse
from pydantic import BaseModel

from src.interfaces import api_state
from src.interfaces.routes.identity import _resolve_live_sensor_media
from src.orchestrator.kinect_fusion_adapter import KinectFusionAdapter
from src.orchestrator.living_avatar_controller import LivingAvatarController
from src.orchestrator.system_logger import log_event
from src.vision.sensor_provider import SensorFrame, SensorProviderManager, VisionLayerSensorProvider

router = APIRouter()

_PROJECT_ROOT = Path(__file__).resolve().parents[3]
_AVATAR_MESH_DIR = _PROJECT_ROOT / "static" / "avatar_meshes"


def get_living_avatar_controller() -> LivingAvatarController:
    """Return shared LivingAvatarController, initializing lazily for decoupled routes/tests."""
    ctrl = getattr(api_state, "living_avatar_controller", None)
    if ctrl is None:
        fusion = getattr(api_state, "kinect_fusion_adapter", None) or KinectFusionAdapter()
        mode_ctrl = getattr(api_state, "runtime_mode_controller", None)
        sensor_mgr = SensorProviderManager(
            vision_provider=VisionLayerSensorProvider(
                lambda: getattr(api_state.triad_instance, "vision", None)
            )
        )
        ctrl = LivingAvatarController(
            mode_controller=mode_ctrl,
            sensor_manager=sensor_mgr,
            fusion_adapter=fusion,
        )
        api_state.living_avatar_controller = ctrl
    return ctrl


class AvatarModeRequest(BaseModel):
    mode: str  # 3d_twin | photoreal | auto
    allow_video: bool = False
    vram_used_gb: float = 0.0


class FusionCaptureRequest(BaseModel):
    source: str = "kinect_fusion"
    mesh_vertices: list[list[float]] | None = None
    head_pose: dict[str, float] | None = None


class PhotorealReferenceRequest(BaseModel):
    image_b64: str | None = None
    use_live_sensor: bool = False


@router.get("/v1/avatar/state")
async def get_avatar_state() -> dict[str, Any]:
    """Return canonical 60 Hz AvatarFrameState + active mode/VRAM capabilities."""
    ctrl = get_living_avatar_controller()
    state = ctrl.step()
    return {
        "status": "OK",
        "mode": ctrl.get_mode_summary(),
        "state": api_state.sanitize_numpy(state.to_dict()),
    }


@router.post("/v1/avatar/mode")
async def set_avatar_mode(req: AvatarModeRequest) -> dict[str, Any]:
    """Seamlessly toggle between `3d_twin`, `photoreal`, and `auto` renderers."""
    ctrl = get_living_avatar_controller()
    try:
        summary = ctrl.set_avatar_mode(
            req.mode,
            allow_video=req.allow_video,
            vram_used_gb=req.vram_used_gb,
        )
        return {"status": "OK", "mode": summary}
    except ValueError as exc:
        raise HTTPException(status_code=400, detail=str(exc)) from exc


@router.post("/v1/avatar/fusion/capture")
async def capture_fusion_head(req: FusionCaptureRequest | None = None) -> dict[str, Any]:
    """Capture a Kinect Fusion / Candide-3 3D head mesh artifact for Mode B likeness."""
    ctrl = get_living_avatar_controller()
    payload = req or FusionCaptureRequest()
    vertices = payload.mesh_vertices
    pose = payload.head_pose

    if not vertices:
        sensor_frame = ctrl.sensor_manager.read_frame()
        if sensor_frame.face_mesh_3d:
            vertices = sensor_frame.face_mesh_3d
        pose = pose or sensor_frame.head_pose

    result = ctrl.fusion_adapter.capture_3d_head_mesh(
        _AVATAR_MESH_DIR,
        mesh_vertices=vertices,
        head_pose=pose,
        source=payload.source,
    )
    ctrl.latest_state.fusion_mesh_url = result["mesh_url"]
    return result


@router.post("/v1/avatar/photoreal/reference")
async def set_photoreal_reference(req: PhotorealReferenceRequest | None = None) -> dict[str, Any]:
    """Register a portrait frame (base64 or active camera/Kinect buffer) for Mode B live video."""
    ctrl = get_living_avatar_controller()
    payload = req or PhotorealReferenceRequest()
    try:
        if payload.image_b64:
            info = ctrl.video_worker.set_reference_b64(payload.image_b64)
        elif payload.use_live_sensor:
            live_img, _ = _resolve_live_sensor_media()
            if live_img is None:
                raise HTTPException(
                    status_code=400,
                    detail="Live vision capture is not active or has no buffered camera frame.",
                )
            info = ctrl.video_worker.set_reference_image(live_img)
        else:
            raise HTTPException(status_code=400, detail="Provide image_b64 or use_live_sensor=true")
    except ValueError as exc:
        raise HTTPException(status_code=400, detail=str(exc)) from exc

    ctrl.set_avatar_mode("photoreal", allow_video=True)
    return {"status": "OK", "photoreal": info, "mode": ctrl.get_mode_summary()}


@router.get("/v1/avatar/video/frame")
async def get_photoreal_video_frame() -> Response:
    """Render one Mode B photorealistic JPEG frame driven by current pose/visemes/blinks."""
    ctrl = get_living_avatar_controller()
    state = ctrl.step()
    jpeg_bytes = ctrl.video_worker.render_jpeg(state)
    return Response(content=jpeg_bytes, media_type="image/jpeg")


@router.get("/v1/avatar/video/stream")
async def stream_photoreal_video() -> StreamingResponse:
    """Stream 20 FPS MJPEG Mode B photorealistic avatar video."""
    ctrl = get_living_avatar_controller()

    async def _frames():
        while True:
            state = ctrl.step(dt=0.05)
            jpeg = await asyncio.to_thread(ctrl.video_worker.render_jpeg, state)
            yield (
                b"--frame\r\nContent-Type: image/jpeg\r\n"
                + f"Content-Length: {len(jpeg)}\r\n\r\n".encode("ascii")
                + jpeg
                + b"\r\n"
            )
            await asyncio.sleep(0.05)

    return StreamingResponse(
        _frames(),
        media_type="multipart/x-mixed-replace; boundary=frame",
    )


@router.get("/v1/avatar/robotics/telemetry")
async def get_robotics_telemetry() -> dict[str, Any]:
    """Expose Law-8-neutral HCEP + spatial DOA + XYZ telemetry for downstream robotics."""
    ctrl = get_living_avatar_controller()
    state = ctrl.latest_state
    return state.to_robotics_telemetry()


@router.websocket("/v1/avatar/stream")
async def stream_avatar(websocket: WebSocket) -> None:
    """Bidirectional 30 Hz AvatarFrameState stream with live mode & viseme updates."""
    ctrl = get_living_avatar_controller()
    await websocket.accept()
    try:
        initial = ctrl.step()
        await websocket.send_json({"type": "avatar_state", **api_state.sanitize_numpy(initial.to_dict())})

        while True:
            try:
                raw = await asyncio.wait_for(websocket.receive_text(), timeout=0.05)
            except asyncio.TimeoutError:
                frame = ctrl.step(dt=0.05)
                await websocket.send_json({"type": "avatar_state", **api_state.sanitize_numpy(frame.to_dict())})
                continue

            try:
                msg = json.loads(raw)
            except json.JSONDecodeError:
                await websocket.send_json({"type": "error", "detail": "Invalid JSON control payload"})
                continue

            if not isinstance(msg, dict):
                await websocket.send_json({"type": "error", "detail": "Control payload must be a JSON object"})
                continue

            msg_type = (msg.get("type") or "").strip().lower()
            if msg_type == "ping":
                await websocket.send_json({"type": "pong", "mode": ctrl.get_mode_summary()})
            elif msg_type == "set_mode":
                try:
                    summary = ctrl.set_avatar_mode(
                        str(msg.get("mode", "auto")),
                        allow_video=bool(msg.get("allow_video", False)),
                        vram_used_gb=float(msg.get("vram_used_gb", 0.0)),
                    )
                    frame = ctrl.step(dt=0.016, vram_used_gb=float(msg.get("vram_used_gb", 0.0)))
                    await websocket.send_json(
                        {"type": "avatar_state", "mode_summary": summary, **api_state.sanitize_numpy(frame.to_dict())}
                    )
                except ValueError as exc:
                    await websocket.send_json({"type": "error", "detail": str(exc)})
            elif msg_type == "set_viseme":
                ctrl.ingest_viseme(
                    str(msg.get("viseme", "sil")),
                    float(msg.get("weight", 0.85)),
                    speaking=msg.get("speaking"),
                )
                frame = ctrl.step(dt=0.016)
                await websocket.send_json({"type": "avatar_state", **api_state.sanitize_numpy(frame.to_dict())})
            elif msg_type == "set_speaking":
                ctrl.set_speaking(bool(msg.get("speaking", False)))
                frame = ctrl.step(dt=0.016)
                await websocket.send_json({"type": "avatar_state", **api_state.sanitize_numpy(frame.to_dict())})
            elif msg_type == "sensor_sample":
                sf = SensorFrame(
                    timestamp=ctrl.latest_state.timestamp,
                    source=str(msg.get("source", "remote")),
                    head_pose=dict(msg.get("head_pose") or ctrl.latest_state.head_pose),
                    audio_doa_deg=msg.get("audio_doa_deg"),
                    confidence=float(msg.get("confidence", 0.9)),
                )
                frame = ctrl.step(sf, dt=float(msg.get("dt", 0.016)))
                await websocket.send_json({"type": "avatar_state", **api_state.sanitize_numpy(frame.to_dict())})
            else:
                await websocket.send_json({"type": "error", "detail": f"Unknown avatar command: {msg_type}"})
    except WebSocketDisconnect:
        pass
    except Exception as exc:
        log_event("API", f"Avatar stream closed with error: {exc}", level="WARNING")
