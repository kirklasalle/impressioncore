"""Unified camera & Kinect v1 sensor abstraction producing canonical ARKit-52 frames."""

from __future__ import annotations

import logging
import os
import time
from abc import ABC, abstractmethod
from collections.abc import Callable, Sequence
from dataclasses import dataclass, field
from typing import Any

import numpy as np

try:
    import cv2
except ImportError:
    cv2 = None

logger = logging.getLogger("ImpressionCore.SensorProvider")

ARKIT_52_BLENDSHAPES: tuple[str, ...] = (
    "browDownLeft",
    "browDownRight",
    "browInnerUp",
    "browOuterUpLeft",
    "browOuterUpRight",
    "cheekPuff",
    "cheekSquintLeft",
    "cheekSquintRight",
    "eyeBlinkLeft",
    "eyeBlinkRight",
    "eyeLookDownLeft",
    "eyeLookDownRight",
    "eyeLookInLeft",
    "eyeLookInRight",
    "eyeLookOutLeft",
    "eyeLookOutRight",
    "eyeLookUpLeft",
    "eyeLookUpRight",
    "eyeSquintLeft",
    "eyeSquintRight",
    "eyeWideLeft",
    "eyeWideRight",
    "jawForward",
    "jawLeft",
    "jawOpen",
    "jawRight",
    "mouthClose",
    "mouthDimpleLeft",
    "mouthDimpleRight",
    "mouthFrownLeft",
    "mouthFrownRight",
    "mouthFunnel",
    "mouthLeft",
    "mouthLowerDownLeft",
    "mouthLowerDownRight",
    "mouthPressLeft",
    "mouthPressRight",
    "mouthPucker",
    "mouthRight",
    "mouthRollLower",
    "mouthRollUpper",
    "mouthShrugLower",
    "mouthShrugUpper",
    "mouthSmileLeft",
    "mouthSmileRight",
    "mouthStretchLeft",
    "mouthStretchRight",
    "mouthUpperUpLeft",
    "mouthUpperUpRight",
    "noseSneerLeft",
    "noseSneerRight",
    "tongueOut",
)


def empty_arkit_52() -> dict[str, float]:
    """Return zero-initialized ARKit 52 blendshape dictionary."""
    return {name: 0.0 for name in ARKIT_52_BLENDSHAPES}


def _clamp01(val: float) -> float:
    return float(max(0.0, min(1.0, val)))


def kinect_au_to_arkit_52(au_6: Sequence[float]) -> dict[str, float]:
    """Map Kinect SDK Candide-3 6 Animation Units [-1, +1] to ARKit 52 weights [0, 1].

    Kinect v1 FaceTrackLib order:
    AU0: Upper Lip Raiser
    AU1: Jaw Lowerer
    AU2: Lip Stretcher (negative = corner pull / smile)
    AU3: Brow Lowerer
    AU4: Lip Corner Depressor
    AU5: Outer Brow Raiser
    """
    bs = empty_arkit_52()
    if not au_6:
        return bs

    au = [float(au_6[i]) if i < len(au_6) else 0.0 for i in range(6)]
    upper_lip = _clamp01(au[0])
    jaw_open = _clamp01(au[1])
    lip_stretch = max(-1.0, min(1.0, au[2]))
    brow_lower = _clamp01(au[3])
    lip_depress = max(-1.0, min(1.0, au[4]))
    outer_brow = max(-1.0, min(1.0, au[5]))

    bs["mouthUpperUpLeft"] = upper_lip
    bs["mouthUpperUpRight"] = upper_lip
    bs["jawOpen"] = jaw_open
    bs["mouthLowerDownLeft"] = jaw_open * 0.65
    bs["mouthLowerDownRight"] = jaw_open * 0.65

    if lip_stretch >= 0.0:
        bs["mouthStretchLeft"] = _clamp01(lip_stretch)
        bs["mouthStretchRight"] = _clamp01(lip_stretch)
    else:
        smile = _clamp01(-lip_stretch)
        bs["mouthSmileLeft"] = smile
        bs["mouthSmileRight"] = smile

    bs["mouthFrownLeft"] = _clamp01(lip_depress)
    bs["mouthFrownRight"] = _clamp01(lip_depress)

    if brow_lower > 0.0:
        bs["browDownLeft"] = brow_lower
        bs["browDownRight"] = brow_lower
    if outer_brow >= 0.0:
        bs["browOuterUpLeft"] = _clamp01(outer_brow)
        bs["browOuterUpRight"] = _clamp01(outer_brow)
        bs["browInnerUp"] = _clamp01(outer_brow * 0.5)

    return bs


@dataclass
class SensorFrame:
    """Normalized multimodal capture frame independent of camera hardware."""

    timestamp: float
    source: str
    head_pose: dict[str, float] = field(
        default_factory=lambda: {"pitch": 0.0, "yaw": 0.0, "roll": 0.0, "tx": 0.0, "ty": 0.0, "tz": 1.0}
    )
    blendshapes: dict[str, float] = field(default_factory=empty_arkit_52)
    gaze_vector: list[float] = field(default_factory=lambda: [0.0, 0.0, -1.0])
    face_mesh_3d: list[list[float]] = field(default_factory=list)
    skeleton_joints: dict[str, list[float]] = field(default_factory=dict)
    depth_liveness_mm: float = 0.0
    audio_doa_deg: float | None = None
    audio_confidence: float = 0.0
    confidence: float = 0.0

    def to_dict(self) -> dict[str, Any]:
        return {
            "timestamp": round(self.timestamp, 4),
            "source": self.source,
            "head_pose": dict(self.head_pose),
            "blendshapes": dict(self.blendshapes),
            "gaze_vector": list(self.gaze_vector),
            "face_mesh_3d_count": len(self.face_mesh_3d),
            "skeleton_joints": dict(self.skeleton_joints),
            "depth_liveness_mm": round(self.depth_liveness_mm, 2),
            "audio_doa_deg": self.audio_doa_deg,
            "audio_confidence": round(self.audio_confidence, 3),
            "confidence": round(self.confidence, 3),
        }


class ISensorProvider(ABC):
    """Hardware-agnostic user sensing contract for Living Avatar & Virtual ID."""

    name: str = "abstract"

    @abstractmethod
    def is_available(self) -> bool:
        pass

    @abstractmethod
    def read_frame(self) -> SensorFrame | None:
        pass


class KinectV1SensorProvider(ISensorProvider):
    """Xbox 360 Kinect v1 provider: RGB-D + Candide-3 121-pt/6-AU + skeleton + 4-mic DOA."""

    name = "kinect_v1"

    def __init__(self, connector: Any) -> None:
        self.connector = connector

    def is_available(self) -> bool:
        return bool(self.connector and getattr(self.connector, "is_open", False))

    @staticmethod
    def _estimate_depth_liveness_mm(raw_depth: np.ndarray | None) -> float:
        if raw_depth is None or not isinstance(raw_depth, np.ndarray) or raw_depth.size == 0:
            return 0.0
        h, w = raw_depth.shape[:2]
        roi = raw_depth[max(0, h // 4) : min(h, (3 * h) // 4), max(0, w // 4) : min(w, (3 * w) // 4)]
        # Kinect v1 depth stores millimeters in upper 13 bits when D13P3, or raw mm in uint16
        depth_vals = roi.astype(np.float32)
        if np.max(depth_vals) > 8000.0:
            depth_vals = (roi.astype(np.uint16) >> 3).astype(np.float32)
        valid = depth_vals[(depth_vals > 400.0) & (depth_vals < 4500.0)]
        if valid.size < 25:
            return 0.0
        return float(np.std(valid))

    def read_frame(self) -> SensorFrame | None:
        if not self.is_available():
            return None
        ok, data = self.connector.read()
        if not ok or not isinstance(data, dict):
            return None

        color = data.get("color")
        raw_depth = data.get("raw_depth")
        depth_std = self._estimate_depth_liveness_mm(raw_depth)

        pose_dict = {"pitch": 0.0, "yaw": 0.0, "roll": 0.0, "tx": 0.0, "ty": 0.0, "tz": 1.0}
        mesh_3d: list[list[float]] = []
        blendshapes = empty_arkit_52()
        conf = 0.0

        if color is not None and hasattr(self.connector, "process_face"):
            pose = self.connector.process_face(color, raw_depth)
            if isinstance(pose, dict) and pose.get("success"):
                conf = 0.92
                pose_dict = {
                    "pitch": float(pose.get("pitch", 0.0)),
                    "yaw": float(pose.get("yaw", 0.0)),
                    "roll": float(pose.get("roll", 0.0)),
                    "tx": float(pose.get("tx", 0.0)),
                    "ty": float(pose.get("ty", 0.0)),
                    "tz": float(pose.get("tz", 1.0)),
                }
                if hasattr(self.connector, "get_face_mesh"):
                    mesh_3d = self.connector.get_face_mesh(121)
                if hasattr(self.connector, "get_face_animation_units"):
                    aus = self.connector.get_face_animation_units()
                    blendshapes = kinect_au_to_arkit_52(aus)

        skel_joints = data.get("skeleton") if isinstance(data.get("skeleton"), dict) else {}
        audio_spatial = (
            self.connector.get_audio_spatial_data()
            if hasattr(self.connector, "get_audio_spatial_data")
            else {}
        ) or {}

        yaw_rad = np.deg2rad(pose_dict["yaw"])
        pitch_rad = np.deg2rad(pose_dict["pitch"])
        gaze_vec = [
            float(-np.sin(yaw_rad) * np.cos(pitch_rad)),
            float(np.sin(pitch_rad)),
            float(-np.cos(yaw_rad) * np.cos(pitch_rad)),
        ]

        return SensorFrame(
            timestamp=time.time(),
            source=self.name,
            head_pose=pose_dict,
            blendshapes=blendshapes,
            gaze_vector=gaze_vec,
            face_mesh_3d=mesh_3d,
            skeleton_joints=skel_joints,
            depth_liveness_mm=depth_std,
            audio_doa_deg=audio_spatial.get("source_angle"),
            audio_confidence=float(audio_spatial.get("confidence", 0.0)),
            confidence=conf,
        )


class GenericCameraSensorProvider(ISensorProvider):
    """Generic webcam/USB camera provider via OpenCV (zero mandatory external downloads)."""

    name = "generic_camera"

    def __init__(self, device_index: int = 0, capture: Any | None = None) -> None:
        self.device_index = device_index
        self._cap = capture
        self._cascade = None
        if cv2 is not None:
            cascade_path = os.path.join(cv2.data.haarcascades, "haarcascade_frontalface_default.xml")
            if os.path.exists(cascade_path):
                self._cascade = cv2.CascadeClassifier(cascade_path)

    def is_available(self) -> bool:
        if self._cap is not None and callable(getattr(self._cap, "isOpened", None)):
            return bool(self._cap.isOpened())
        return cv2 is not None

    def process_bgr_frame(self, frame_bgr: np.ndarray) -> SensorFrame:
        """Extract bounded head offset & confidence from a BGR image array."""
        h, w = frame_bgr.shape[:2]
        yaw = 0.0
        pitch = 0.0
        conf = 0.2
        if cv2 is not None and self._cascade is not None and not self._cascade.empty():
            gray = cv2.cvtColor(frame_bgr, cv2.COLOR_BGR2GRAY)
            faces = self._cascade.detectMultiScale(gray, scaleFactor=1.15, minNeighbors=4, minSize=(48, 48))
            if len(faces) > 0:
                x, y, fw, fh = max(faces, key=lambda box: box[2] * box[3])
                cx = (x + fw * 0.5) / float(max(1, w))
                cy = (y + fh * 0.5) / float(max(1, h))
                yaw = float((cx - 0.5) * 45.0)
                pitch = float((0.5 - cy) * 35.0)
                conf = 0.78

        return SensorFrame(
            timestamp=time.time(),
            source=self.name,
            head_pose={"pitch": pitch, "yaw": yaw, "roll": 0.0, "tx": 0.0, "ty": 0.0, "tz": 1.0},
            blendshapes=empty_arkit_52(),
            gaze_vector=[0.0, 0.0, -1.0],
            confidence=conf,
        )

    def read_frame(self) -> SensorFrame | None:
        if self._cap is None:
            return None
        ok, frame = self._cap.read()
        if not ok or frame is None:
            return None
        return self.process_bgr_frame(frame)


class SimulatedSensorProvider(ISensorProvider):
    """Deterministic fallback provider when physical cameras are disconnected."""

    name = "simulated"

    def __init__(self) -> None:
        self._t0 = time.time()

    def is_available(self) -> bool:
        return True

    def read_frame(self) -> SensorFrame:
        elapsed = time.time() - self._t0
        yaw = 2.0 * float(np.sin(elapsed * 0.6))
        pitch = 1.0 * float(np.cos(elapsed * 0.4))
        return SensorFrame(
            timestamp=time.time(),
            source=self.name,
            head_pose={"pitch": pitch, "yaw": yaw, "roll": 0.0, "tx": 0.0, "ty": 0.0, "tz": 1.2},
            blendshapes=empty_arkit_52(),
            gaze_vector=[0.0, 0.0, -1.0],
            confidence=0.5,
        )


class VisionLayerSensorProvider(ISensorProvider):
    """Non-contending adapter reading buffered frames from an active OrbCloudVision instance.

    Never opens hardware devices on its own; returns unavailable until explicit
    operator capture sets ``vision._is_running = True`` with open ``caps``.
    """

    name = "vision_layer"

    def __init__(self, vision_getter: Callable[[], Any] | Any) -> None:
        self._vision_getter = vision_getter if callable(vision_getter) else (lambda: vision_getter)
        self._generic = GenericCameraSensorProvider()

    def _get_vision(self) -> Any:
        try:
            return self._vision_getter()
        except Exception:
            return None

    def is_available(self) -> bool:
        vision = self._get_vision()
        if vision is None:
            return False
        if not bool(getattr(vision, "_is_running", False)):
            return False
        return bool(getattr(vision, "caps", None))

    def read_frame(self) -> SensorFrame | None:
        vision = self._get_vision()
        if not self.is_available() or vision is None:
            return None

        lock = getattr(vision, "_lock", None)
        snapshot = None
        frames: dict[str, Any] = {}
        if lock is not None:
            with lock:
                raw_snap = getattr(vision, "latest_kinect_snapshot", None)
                snapshot = dict(raw_snap) if isinstance(raw_snap, dict) else None
        else:
            raw_snap = getattr(vision, "latest_kinect_snapshot", None)
            snapshot = dict(raw_snap) if isinstance(raw_snap, dict) else None

        if snapshot and (time.time() - float(snapshot.get("timestamp", 0.0))) < 2.0:
            pose = dict(snapshot.get("head_pose") or {"pitch": 0.0, "yaw": 0.0, "roll": 0.0, "tx": 0.0, "ty": 0.0, "tz": 1.0})
            aus = snapshot.get("animation_units") or []
            raw_depth = snapshot.get("raw_depth")
            depth_std = KinectV1SensorProvider._estimate_depth_liveness_mm(raw_depth)
            yaw_rad = np.deg2rad(float(pose.get("yaw", 0.0)))
            pitch_rad = np.deg2rad(float(pose.get("pitch", 0.0)))
            gaze_vec = [
                float(-np.sin(yaw_rad) * np.cos(pitch_rad)),
                float(np.sin(pitch_rad)),
                float(-np.cos(yaw_rad) * np.cos(pitch_rad)),
            ]
            return SensorFrame(
                timestamp=float(snapshot.get("timestamp", time.time())),
                source="kinect_v1",
                head_pose=pose,
                blendshapes=kinect_au_to_arkit_52(aus),
                gaze_vector=gaze_vec,
                face_mesh_3d=list(snapshot.get("face_mesh_3d") or []),
                skeleton_joints=dict(snapshot.get("skeleton_joints") or {}),
                depth_liveness_mm=depth_std,
                audio_doa_deg=snapshot.get("audio_doa_deg"),
                audio_confidence=float(snapshot.get("audio_confidence", 0.0)),
                confidence=float(snapshot.get("confidence", 0.9)),
            )

        if hasattr(vision, "capture_all_frames"):
            frames = vision.capture_all_frames() or {}
        if not frames:
            return None

        active_key = str(getattr(vision, "active_cam_id", ""))
        candidate = frames.get(active_key)
        if not (isinstance(candidate, np.ndarray) and candidate.ndim == 3 and candidate.shape[2] == 3):
            candidate = next(
                (
                    val
                    for key, val in frames.items()
                    if key not in {"105", "106"}
                    and isinstance(val, np.ndarray)
                    and val.ndim == 3
                    and val.shape[2] == 3
                ),
                None,
            )
        if candidate is None:
            return None
        return self._generic.process_bgr_frame(candidate)


class SensorProviderManager:
    """Selects Kinect v1 when live, else active vision layer, else generic camera, else simulated fallback."""

    def __init__(
        self,
        kinect_provider: KinectV1SensorProvider | None = None,
        camera_provider: GenericCameraSensorProvider | None = None,
        simulated_provider: SimulatedSensorProvider | None = None,
        vision_provider: ISensorProvider | None = None,
    ) -> None:
        self.kinect = kinect_provider
        self.camera = camera_provider
        self.simulated = simulated_provider or SimulatedSensorProvider()
        self.vision_provider = vision_provider

    def attach_vision_provider(self, provider: ISensorProvider | None) -> None:
        self.vision_provider = provider

    def active_provider(self) -> ISensorProvider:
        if self.kinect is not None and self.kinect.is_available():
            return self.kinect
        if self.vision_provider is not None and self.vision_provider.is_available():
            return self.vision_provider
        if self.camera is not None and self.camera.is_available():
            return self.camera
        return self.simulated

    def read_frame(self) -> SensorFrame:
        provider = self.active_provider()
        frame = provider.read_frame()
        if frame is not None:
            return frame
        return self.simulated.read_frame()
