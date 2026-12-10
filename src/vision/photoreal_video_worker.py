"""Mode B Photoreal Video & Lip-Sync Worker (MuseTalk-ready + Zero-VRAM Portrait Animator)."""

from __future__ import annotations

import base64
import logging
import os
import threading
from pathlib import Path
from typing import Any

import cv2
import numpy as np

logger = logging.getLogger("ImpressionCore.PhotorealVideo")

_PROJECT_ROOT = Path(__file__).resolve().parents[2]
_DEFAULT_MUSETALK_DIR = _PROJECT_ROOT / "models" / "musetalk"


def _extract_dict(state: Any) -> dict[str, Any]:
    if isinstance(state, dict):
        return state
    if hasattr(state, "to_dict"):
        return state.to_dict()
    return {}


class PhotorealVideoWorker:
    """Renders real-time Mode B photorealistic avatar frames under GTX 1050 Ti VRAM bounds."""

    def __init__(
        self,
        *,
        musetalk_dir: str | Path | None = None,
        vram_ceiling_gb: float = 3.0,
    ) -> None:
        self.vram_ceiling_gb = max(0.5, float(vram_ceiling_gb))
        env_dir = os.environ.get("IMPRESSIONCORE_MUSETALK_DIR", "").strip()
        self.musetalk_dir = Path(musetalk_dir or env_dir or _DEFAULT_MUSETALK_DIR)
        self.musetalk_weights_present = self._detect_musetalk_weights()
        self._lock = threading.Lock()
        self._ref_portrait: np.ndarray | None = None
        self._mouth_box: tuple[int, int, int, int] = (116, 204, 88, 44)
        self._eye_boxes: tuple[tuple[int, int, int, int], tuple[int, int, int, int]] = (
            (102, 118, 42, 22),
            (176, 118, 42, 22),
        )
        self._cascade = None
        cascade_path = os.path.join(cv2.data.haarcascades, "haarcascade_frontalface_default.xml")
        if os.path.exists(cascade_path):
            self._cascade = cv2.CascadeClassifier(cascade_path)

    def _detect_musetalk_weights(self) -> bool:
        if not self.musetalk_dir.exists():
            return False
        return any(
            (self.musetalk_dir / name).exists()
            for name in ("musetalk.json", "unet.pth", "pytorch_model.bin", "musetalk.onnx")
        )

    @property
    def has_reference(self) -> bool:
        with self._lock:
            return self._ref_portrait is not None

    def set_reference_image(self, image_bgr: np.ndarray) -> dict[str, Any]:
        """Register and center-crop a BGR portrait image for zero-VRAM or MuseTalk animation."""
        if image_bgr is None or not isinstance(image_bgr, np.ndarray) or image_bgr.ndim != 3:
            raise ValueError("image_bgr must be a non-empty 3-channel BGR image")

        h, w = image_bgr.shape[:2]
        crop = image_bgr
        detected = False
        if self._cascade is not None and not self._cascade.empty():
            gray = cv2.cvtColor(image_bgr, cv2.COLOR_BGR2GRAY)
            faces = self._cascade.detectMultiScale(gray, scaleFactor=1.1, minNeighbors=4, minSize=(48, 48))
            if len(faces) > 0:
                fx, fy, fw, fh = max(faces, key=lambda b: int(b[2]) * int(b[3]))
                pad_x = int(fw * 0.35)
                pad_y = int(fh * 0.42)
                x1 = max(0, int(fx) - pad_x)
                y1 = max(0, int(fy) - pad_y)
                x2 = min(w, int(fx + fw) + pad_x)
                y2 = min(h, int(fy + fh) + int(fh * 0.50))
                if (x2 - x1) >= 48 and (y2 - y1) >= 48:
                    crop = image_bgr[y1:y2, x1:x2]
                    detected = True

        normalized = cv2.resize(crop, (320, 320), interpolation=cv2.INTER_AREA).astype(np.uint8)
        with self._lock:
            self._ref_portrait = normalized
        return {
            "status": "OK",
            "face_detected": detected,
            "width": 320,
            "height": 320,
            "active_backend": self.active_backend(),
        }

    def set_reference_b64(self, image_b64: str) -> dict[str, Any]:
        raw = image_b64.split(",", 1)[1] if "," in image_b64 else image_b64
        buf = np.frombuffer(base64.b64decode(raw), dtype=np.uint8)
        img = cv2.imdecode(buf, cv2.IMREAD_COLOR)
        if img is None:
            raise ValueError("Invalid base64 image payload")
        return self.set_reference_image(img)

    def clear_reference(self) -> None:
        with self._lock:
            self._ref_portrait = None

    def active_backend(self, *, vram_used_gb: float = 0.0) -> str:
        if self.musetalk_weights_present and float(vram_used_gb) < self.vram_ceiling_gb:
            return "musetalk_video"
        if self.has_reference:
            return "photoreal_portrait_cpu"
        return "standby"

    def get_status(self, *, vram_used_gb: float = 0.0) -> dict[str, Any]:
        return {
            "active_backend": self.active_backend(vram_used_gb=vram_used_gb),
            "has_reference": self.has_reference,
            "musetalk_weights_present": self.musetalk_weights_present,
            "musetalk_dir": str(self.musetalk_dir),
            "vram_ceiling_gb": self.vram_ceiling_gb,
        }

    def render_frame(self, avatar_state: Any) -> np.ndarray:
        """Render one 320x320 BGR frame driven by live head pose, viseme blendshapes, and blinks."""
        state = _extract_dict(avatar_state)
        pose = state.get("head_pose") or {}
        bs = state.get("blendshapes") or {}
        gaze = state.get("gaze") or {}

        with self._lock:
            base = self._ref_portrait.copy() if self._ref_portrait is not None else None

        if base is None:
            canvas = np.zeros((320, 320, 3), dtype=np.uint8)
            canvas[:] = (18, 15, 10)
            cv2.circle(canvas, (160, 145), 68, (180, 140, 40), 2)
            cv2.putText(
                canvas,
                "CAPTURE PORTRAIT FOR MODE B",
                (38, 285),
                cv2.FONT_HERSHEY_SIMPLEX,
                0.48,
                (212, 182, 6),
                1,
                cv2.LINE_AA,
            )
            return canvas

        h, w = base.shape[:2]
        frame = base

        # 1. Articulated jaw & lip region (smooth vertical mouth opening + pucker scaling)
        jaw_open = max(0.0, min(1.0, float(bs.get("jawOpen", 0.0))))
        pucker = max(0.0, min(1.0, float(bs.get("mouthPucker", 0.0))))
        if jaw_open > 0.015 or pucker > 0.02:
            mx, my, mw, mh = self._mouth_box
            drop_px = round(jaw_open * 16.0)
            if drop_px > 0:
                jaw_src = frame[my + mh // 2 : min(h, my + mh + drop_px), mx : mx + mw].copy()
                if jaw_src.size > 0:
                    dst_h = jaw_src.shape[0]
                    y_dst1 = min(h, my + mh // 2 + drop_px)
                    y_dst2 = min(h, y_dst1 + dst_h)
                    avail_h = y_dst2 - y_dst1
                    if avail_h > 0:
                        frame[y_dst1:y_dst2, mx : mx + mw] = jaw_src[:avail_h, :]
                cx = mx + mw // 2
                cy = my + mh // 2 + drop_px // 2
                rx = max(8, int((mw * 0.34) * (1.0 - 0.35 * pucker)))
                ry = max(2, int(2 + drop_px * 0.55))
                cv2.ellipse(frame, (cx, cy), (rx, ry), 0, 0, 360, (24, 18, 28), -1)
                cv2.ellipse(frame, (cx, cy), (rx, ry), 0, 0, 360, (70, 62, 95), 1, cv2.LINE_AA)

        # 2. Physiological blinks synced with TrueGaze
        blink = max(0.0, min(1.0, float(gaze.get("blink", bs.get("eyeBlinkLeft", 0.0)))))
        if blink > 0.08:
            for ex, ey, ew, eh in self._eye_boxes:
                lid_y = int(ey + eh * 0.5)
                thickness = max(1, round(eh * 0.48 * blink))
                cv2.ellipse(
                    frame,
                    (ex + ew // 2, lid_y),
                    (ew // 2, thickness),
                    0,
                    0,
                    360,
                    tuple(int(c) for c in np.median(frame[ey : ey + 4, ex : ex + ew], axis=(0, 1))),
                    -1,
                )

        # 3. Bounded 2.5D head motion (yaw/pitch/roll -> affine warp with border replication)
        yaw = max(-20.0, min(20.0, float(pose.get("yaw", 0.0))))
        pitch = max(-15.0, min(15.0, float(pose.get("pitch", 0.0))))
        roll = max(-15.0, min(15.0, float(pose.get("roll", 0.0))))
        if abs(yaw) > 0.1 or abs(pitch) > 0.1 or abs(roll) > 0.1:
            mat = cv2.getRotationMatrix2D((w * 0.5, h * 0.5), -roll * 0.65, 1.0)
            mat[0, 2] += yaw * 0.85
            mat[1, 2] += -pitch * 0.85
            frame = cv2.warpAffine(frame, mat, (w, h), borderMode=cv2.BORDER_REPLICATE)

        return frame

    def render_jpeg(self, avatar_state: Any, *, quality: int = 82) -> bytes:
        img = self.render_frame(avatar_state)
        ok, buf = cv2.imencode(".jpg", img, [int(cv2.IMWRITE_JPEG_QUALITY), int(quality)])
        if not ok:
            raise RuntimeError("Failed to encode photoreal JPEG frame")
        return buf.tobytes()
