"""Dual-Mode Living Avatar Controller (3D Digital Twin + Photoreal Kinect Fusion / Video)."""

from __future__ import annotations

import logging
import time
from dataclasses import asdict, dataclass, field
from typing import Any

from src.orchestrator.kinect_fusion_adapter import KinectFusionAdapter
from src.orchestrator.runtime_mode_controller import RuntimeModeController
from src.vision.hcep import HCEPAnalyzer
from src.vision.photoreal_video_worker import PhotorealVideoWorker
from src.vision.sensor_provider import SensorFrame, SensorProviderManager, empty_arkit_52
from src.vision.true_gaze import TrueGazeSolver

logger = logging.getLogger("ImpressionCore.LivingAvatar")

_VISEME_TO_BLENDSHAPES: dict[str, dict[str, float]] = {
    "sil": {"jawOpen": 0.0, "mouthFunnel": 0.0, "mouthPucker": 0.0, "mouthClose": 0.25},
    "AA": {"jawOpen": 0.72, "mouthLowerDownLeft": 0.45, "mouthLowerDownRight": 0.45},
    "E": {"jawOpen": 0.32, "mouthSmileLeft": 0.35, "mouthSmileRight": 0.35, "mouthStretchLeft": 0.25, "mouthStretchRight": 0.25},
    "I": {"jawOpen": 0.2, "mouthSmileLeft": 0.48, "mouthSmileRight": 0.48},
    "O": {"jawOpen": 0.48, "mouthFunnel": 0.65, "mouthPucker": 0.42},
    "U": {"jawOpen": 0.25, "mouthFunnel": 0.45, "mouthPucker": 0.78},
    "FV": {"jawOpen": 0.14, "mouthRollLower": 0.55, "mouthUpperUpLeft": 0.25, "mouthUpperUpRight": 0.25},
    "MBP": {"jawOpen": 0.02, "mouthClose": 0.85, "mouthPressLeft": 0.65, "mouthPressRight": 0.65},
    "L": {"jawOpen": 0.28, "tongueOut": 0.12},
    "TH": {"jawOpen": 0.24, "tongueOut": 0.25},
    "CH": {"jawOpen": 0.26, "mouthFunnel": 0.48},
    "SS": {"jawOpen": 0.14, "mouthStretchLeft": 0.35, "mouthStretchRight": 0.35},
    "RR": {"jawOpen": 0.24, "mouthFunnel": 0.35, "mouthPucker": 0.32},
    "DD": {"jawOpen": 0.26},
    "kk": {"jawOpen": 0.34},
    "nn": {"jawOpen": 0.18, "mouthClose": 0.2},
}


@dataclass
class AvatarFrameState:
    """Canonical 60 Hz dual-mode state frame consumed by UI & Robotics consumers."""

    timestamp: float
    avatar_mode: str = "3d_twin"  # 3d_twin | photoreal
    renderer_backend: str = "webgl_3d_twin"  # webgl_3d_twin | kinect_fusion_mesh | musetalk_video
    head_pose: dict[str, float] = field(
        default_factory=lambda: {"pitch": 0.0, "yaw": 0.0, "roll": 0.0, "tx": 0.0, "ty": 0.0, "tz": 1.0}
    )
    gaze: dict[str, Any] = field(
        default_factory=lambda: {
            "eye_yaw": 0.0,
            "eye_pitch": 0.0,
            "blink": 0.0,
            "vor_active": False,
            "saccade_active": False,
            "cognitive_state": "ATTENTIVE",
            "gaze_vector": [0.0, 0.0, -1.0],
        }
    )
    blendshapes: dict[str, float] = field(default_factory=empty_arkit_52)
    skeleton_joints: dict[str, list[float]] = field(default_factory=dict)
    active_viseme: str = "sil"
    viseme_weight: float = 0.0
    speaking: bool = False
    audio_doa_deg: float | None = None
    user_xyz_m: list[float] = field(default_factory=lambda: [0.0, 0.0, 1.0])
    sensor_source: str = "simulated"
    confidence: float = 0.0
    fusion_mesh_url: str | None = None
    vram_used_gb: float = 0.0
    vram_ceiling_gb: float = 3.0

    def to_dict(self) -> dict[str, Any]:
        return asdict(self)

    def to_robotics_telemetry(self) -> dict[str, Any]:
        """Versioned ROS2-ready HCEP + 3D spatial telemetry contract (Law 8 neutral)."""
        return {
            "schema_version": "impressioncore.robotics.hcep.v1",
            "timestamp": round(self.timestamp, 4),
            "speaker_doa_deg": self.audio_doa_deg,
            "user_xyz_m": list(self.user_xyz_m),
            "gaze_vector": list(self.gaze.get("gaze_vector", [0.0, 0.0, -1.0])),
            "cognitive_state": str(self.gaze.get("cognitive_state", "ATTENTIVE")),
            "confidence": round(self.confidence, 3),
        }


class LivingAvatarController:
    """Orchestrates sensor capture, Law-8 HCEP, TrueGaze, visemes, and GTX 1050 Ti VRAM guard."""

    DEFAULT_VRAM_CEILING_GB = 3.0

    def __init__(
        self,
        *,
        mode_controller: RuntimeModeController | None = None,
        sensor_manager: SensorProviderManager | None = None,
        fusion_adapter: KinectFusionAdapter | None = None,
        true_gaze: TrueGazeSolver | None = None,
        hcep_analyzer: HCEPAnalyzer | None = None,
        video_worker: PhotorealVideoWorker | None = None,
        vram_ceiling_gb: float = DEFAULT_VRAM_CEILING_GB,
    ) -> None:
        self.mode_controller = mode_controller or RuntimeModeController()
        self.sensor_manager = sensor_manager or SensorProviderManager()
        self.fusion_adapter = fusion_adapter or KinectFusionAdapter()
        self.true_gaze = true_gaze or TrueGazeSolver()
        self.hcep = hcep_analyzer or HCEPAnalyzer()
        self.vram_ceiling_gb = max(0.5, float(vram_ceiling_gb))
        self.video_worker = video_worker or PhotorealVideoWorker(vram_ceiling_gb=self.vram_ceiling_gb)

        self._mode_preference = "auto"
        self._avatar_mode = "3d_twin"
        self._renderer_backend = "webgl_3d_twin"
        self._video_requested = False
        self._active_viseme = "sil"
        self._viseme_weight = 0.0
        self._speaking = False
        self.latest_state = AvatarFrameState(timestamp=time.time(), vram_ceiling_gb=self.vram_ceiling_gb)

    def set_avatar_mode(
        self,
        mode: str,
        *,
        allow_video: bool = False,
        vram_used_gb: float = 0.0,
    ) -> dict[str, Any]:
        """Toggle seamlessly between `3d_twin`, `photoreal`, and `auto` under VRAM guard."""
        normalized = (mode or "auto").strip().lower()
        alias_map = {
            "2d": "3d_twin",
            "3d": "3d_twin",
            "3d_twin": "3d_twin",
            "vrm": "3d_twin",
            "video": "photoreal",
            "photoreal": "photoreal",
            "fusion": "photoreal",
            "auto": "auto",
        }
        chosen = alias_map.get(normalized)
        if chosen is None:
            raise ValueError(f"Unsupported avatar mode: {mode}")

        self._mode_preference = chosen
        self._video_requested = bool(allow_video or normalized == "video")
        self._resolve_active_renderer(vram_used_gb=vram_used_gb)

        # Keep RuntimeModeController synchronized ("2d" for WebGL twin, "video" for photoreal)
        controller_pref = "2d" if chosen == "3d_twin" else ("video" if chosen == "photoreal" else "auto")
        self.mode_controller.apply_preferences(avatar_preference=controller_pref)
        self.latest_state.avatar_mode = self._avatar_mode
        self.latest_state.renderer_backend = self._renderer_backend
        self.latest_state.vram_used_gb = round(float(vram_used_gb), 3)
        return self.get_mode_summary()

    def _resolve_active_renderer(self, *, vram_used_gb: float = 0.0) -> None:
        vram_ok_for_video = float(vram_used_gb) < self.vram_ceiling_gb
        if self._mode_preference == "3d_twin":
            self._avatar_mode = "3d_twin"
            self._renderer_backend = "webgl_3d_twin"
        elif self._mode_preference == "photoreal":
            self._avatar_mode = "photoreal"
            if self._video_requested and vram_ok_for_video:
                if self.video_worker.musetalk_weights_present:
                    self._renderer_backend = "musetalk_video"
                elif self.video_worker.has_reference:
                    self._renderer_backend = "photoreal_portrait_cpu"
                else:
                    self._renderer_backend = "musetalk_video"
            elif self.video_worker.has_reference:
                self._renderer_backend = "photoreal_portrait_cpu"
            else:
                # Strict VRAM guard falls back to zero-heavy-VRAM Kinect Fusion 3D textured head
                self._renderer_backend = "kinect_fusion_mesh"
        else:
            if float(vram_used_gb) >= self.vram_ceiling_gb:
                self._avatar_mode = "3d_twin"
                self._renderer_backend = "webgl_3d_twin"
            elif self.fusion_adapter.state.last_mesh_url:
                self._avatar_mode = "photoreal"
                self._renderer_backend = "kinect_fusion_mesh"
            else:
                self._avatar_mode = "3d_twin"
                self._renderer_backend = "webgl_3d_twin"

    def ingest_viseme(self, viseme: str, weight: float = 0.85, *, speaking: bool | None = None) -> None:
        key = (viseme or "sil").strip()
        self._active_viseme = key if key in _VISEME_TO_BLENDSHAPES else "AA"
        self._viseme_weight = max(0.0, min(1.0, float(weight)))
        if speaking is not None:
            self._speaking = bool(speaking)
        elif self._active_viseme != "sil" and self._viseme_weight > 0.05:
            self._speaking = True
        self.latest_state.active_viseme = self._active_viseme
        self.latest_state.viseme_weight = round(self._viseme_weight, 3)
        self.latest_state.speaking = self._speaking

    def set_speaking(self, speaking: bool) -> None:
        self._speaking = bool(speaking)
        if not self._speaking:
            self._active_viseme = "sil"
            self._viseme_weight = 0.0
        self.latest_state.speaking = self._speaking
        self.latest_state.active_viseme = self._active_viseme
        self.latest_state.viseme_weight = self._viseme_weight

    def step(
        self,
        sensor_frame: SensorFrame | None = None,
        *,
        dt: float = 1.0 / 60.0,
        vram_used_gb: float = 0.0,
    ) -> AvatarFrameState:
        """Advance avatar simulation one tick from live sensor or active provider."""
        frame = sensor_frame or self.sensor_manager.read_frame()
        self._resolve_active_renderer(vram_used_gb=vram_used_gb)

        pitch = float(frame.head_pose.get("pitch", 0.0))
        yaw = float(frame.head_pose.get("yaw", 0.0))
        roll = float(frame.head_pose.get("roll", 0.0))
        user_xyz = [
            float(frame.head_pose.get("tx", 0.0)),
            float(frame.head_pose.get("ty", 0.0)),
            float(frame.head_pose.get("tz", 1.0)),
        ]

        hcep_reading = self.hcep.analyze("active_user", pitch=pitch, yaw=yaw, roll=roll)
        gaze_state = self.true_gaze.step(
            dt,
            head_yaw_deg=yaw,
            head_pitch_deg=pitch,
            target_yaw_deg=float(frame.audio_doa_deg if frame.audio_doa_deg is not None else -yaw * 0.25),
            target_pitch_deg=0.0,
            cognitive_state=hcep_reading.cognitive_state.name,
            speaking=self._speaking,
        )

        # Merge sensor blendshapes + speech viseme articulation + physiological blinks
        merged_bs = dict(frame.blendshapes or empty_arkit_52())
        if self._speaking or self._viseme_weight > 0.01:
            viseme_map = _VISEME_TO_BLENDSHAPES.get(self._active_viseme, _VISEME_TO_BLENDSHAPES["sil"])
            for bs_name, base_val in viseme_map.items():
                merged_bs[bs_name] = round(max(merged_bs.get(bs_name, 0.0), base_val * self._viseme_weight), 4)

        blink_val = float(gaze_state["blink"])
        merged_bs["eyeBlinkLeft"] = round(max(merged_bs.get("eyeBlinkLeft", 0.0), blink_val), 4)
        merged_bs["eyeBlinkRight"] = round(max(merged_bs.get("eyeBlinkRight", 0.0), blink_val), 4)

        self.latest_state = AvatarFrameState(
            timestamp=time.time(),
            avatar_mode=self._avatar_mode,
            renderer_backend=self._renderer_backend,
            head_pose=dict(frame.head_pose),
            gaze=gaze_state,
            blendshapes=merged_bs,
            skeleton_joints=dict(frame.skeleton_joints),
            active_viseme=self._active_viseme,
            viseme_weight=round(self._viseme_weight, 3),
            speaking=self._speaking,
            audio_doa_deg=frame.audio_doa_deg,
            user_xyz_m=user_xyz,
            sensor_source=frame.source,
            confidence=round(float(frame.confidence), 3),
            fusion_mesh_url=self.fusion_adapter.state.last_mesh_url,
            vram_used_gb=round(float(vram_used_gb), 3),
            vram_ceiling_gb=self.vram_ceiling_gb,
        )
        return self.latest_state

    def get_mode_summary(self) -> dict[str, Any]:
        return {
            "mode_preference": self._mode_preference,
            "avatar_mode": self._avatar_mode,
            "renderer_backend": self._renderer_backend,
            "vram_ceiling_gb": self.vram_ceiling_gb,
            "vram_used_gb": self.latest_state.vram_used_gb,
            "fusion_mesh_url": self.fusion_adapter.state.last_mesh_url,
            "sensor_provider": self.sensor_manager.active_provider().name,
            "photoreal_video": self.video_worker.get_status(vram_used_gb=self.latest_state.vram_used_gb),
        }
