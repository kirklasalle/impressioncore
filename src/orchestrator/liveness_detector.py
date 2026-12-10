"""
Liveness Detection Module

Anti-spoofing checks to detect real faces vs photos/videos/masks.
Uses multiple techniques including blink detection, texture analysis,
depth verification (when Kinect available), and micro-movement analysis.

Created: January 14, 2026
Author: ImpressionCore Team
"""

import secrets
import time
from collections import deque
from dataclasses import dataclass, field
from typing import Any

import cv2
import numpy as np

# Try to import dlib for landmark detection
DLIB_AVAILABLE = False
try:
    import dlib
    DLIB_AVAILABLE = True
except ImportError:
    pass


@dataclass
class LivenessResult:
    """Result of liveness detection."""

    is_live: bool
    confidence: float  # 0-1

    # Individual check results
    checks: dict[str, float] = field(default_factory=dict)

    # Tracking info
    track_id: int = -1
    bbox: tuple[int, int, int, int] = (0, 0, 0, 0)

    # Challenge-response (if used)
    challenge_passed: bool = False

    # Hard 3D depth anti-spoofing veto (Phase 3)
    depth_veto: bool = False
    veto_reason: str | None = None
    depth_residual_mm: float | None = None

    def to_dict(self) -> dict[str, Any]:
        return {
            "is_live": self.is_live,
            "confidence": round(self.confidence, 3),
            "checks": {k: round(v, 3) for k, v in self.checks.items()},
            "track_id": self.track_id,
            "bbox": list(self.bbox),
            "challenge_passed": self.challenge_passed,
            "depth_veto": self.depth_veto,
            "veto_reason": self.veto_reason,
            "depth_residual_mm": round(self.depth_residual_mm, 3) if self.depth_residual_mm is not None else None,
        }


class LivenessDetector:
    """
    Multi-modal liveness detection to prevent spoofing.

    Detection methods:
    1. Texture Analysis - Detect printed photos via texture patterns
    2. Blink Detection - Verify natural eye blinking
    3. Head Movement - Check for micro-movements
    4. Depth Verification - Use Kinect depth camera
    5. Moiré Pattern - Detect screen display patterns
    """

    # Thresholds
    LIVENESS_THRESHOLD = 0.6  # Overall score threshold
    BLINK_THRESHOLD = 0.25  # Eye aspect ratio for blink
    MOVEMENT_THRESHOLD = 2.0  # Pixels of movement required

    def __init__(self, enable_depth: bool = True):
        """
        Initialize liveness detector.

        Args:
            enable_depth: Enable Kinect depth checking when available
        """
        self.enable_depth = enable_depth

        # Blink detection state per track_id
        self._blink_history: dict[int, deque] = {}

        # Movement detection state
        self._movement_history: dict[int, deque] = {}

        # Landmark detector (for blink detection)
        self._landmark_predictor = None
        self._face_detector = None

        if DLIB_AVAILABLE:
            try:
                # Try to load shape predictor
                predictor_path = "shape_predictor_68_face_landmarks.dat"
                import os
                if os.path.exists(predictor_path):
                    self._landmark_predictor = dlib.shape_predictor(predictor_path)
                    self._face_detector = dlib.get_frontal_face_detector()
            except Exception:
                pass

        self.stats = {
            "checks_performed": 0,
            "live_detected": 0,
            "spoof_detected": 0
        }

    def check_liveness(self, frame: np.ndarray,
                      bbox: tuple[int, int, int, int],
                      track_id: int = -1,
                      depth_frame: np.ndarray | None = None) -> LivenessResult:
        """
        Perform liveness check on a face region.

        Args:
            frame: BGR image
            bbox: (x, y, w, h) face region
            track_id: Tracking ID for temporal analysis
            depth_frame: Optional depth frame from Kinect

        Returns:
            LivenessResult with confidence score
        """
        self.stats["checks_performed"] += 1
        checks = {}

        x, y, w, h = bbox

        # Validate bbox
        h_frame, w_frame = frame.shape[:2]
        if x < 0 or y < 0 or x + w > w_frame or y + h > h_frame:
            return LivenessResult(is_live=False, confidence=0, bbox=bbox)

        face_img = frame[y:y+h, x:x+w]

        # 1. Texture Analysis
        checks["texture"] = self._check_texture(face_img)

        # 2. Color Distribution
        checks["color"] = self._check_color_distribution(face_img)

        # 3. Moiré Pattern Detection
        checks["moire"] = self._check_moire_pattern(face_img)

        # 4. Movement Analysis (requires tracking)
        if track_id >= 0:
            checks["movement"] = self._check_movement(bbox, track_id)

        # 5. Blink Detection (requires dlib)
        if self._landmark_predictor is not None:
            blink_score = self._check_blinks(frame, bbox, track_id)
            if blink_score is not None:
                checks["blink"] = blink_score

        # 6. Depth Verification & Hard Anti-Spoofing Veto (Kinect depth frame)
        depth_veto = False
        veto_reason = None
        depth_residual_mm = None
        if depth_frame is not None and self.enable_depth:
            depth_score, depth_residual_mm, depth_veto, veto_reason = self.analyze_depth_surface(
                depth_frame, bbox, frame_shape=(h_frame, w_frame)
            )
            checks["depth"] = depth_score

        # Calculate overall score
        confidence = float(np.mean(list(checks.values()))) if checks else 0.5
        is_live = confidence >= self.LIVENESS_THRESHOLD

        if depth_veto:
            is_live = False
            confidence = min(confidence, 0.15)

        if is_live:
            self.stats["live_detected"] += 1
        else:
            self.stats["spoof_detected"] += 1

        return LivenessResult(
            is_live=is_live,
            confidence=confidence,
            checks=checks,
            track_id=track_id,
            bbox=bbox,
            depth_veto=depth_veto,
            veto_reason=veto_reason,
            depth_residual_mm=depth_residual_mm,
        )

    def _check_texture(self, face_img: np.ndarray) -> float:
        """
        Analyze texture to detect printed photos.

        Real faces have more varied textures than printed materials.
        Uses Local Binary Pattern (LBP) variance.
        """
        gray = cv2.cvtColor(face_img, cv2.COLOR_BGR2GRAY)

        # Calculate Laplacian variance (sharpness/texture measure)
        laplacian = cv2.Laplacian(gray, cv2.CV_64F)
        variance = laplacian.var()

        # Real faces typically have variance > 100
        # Printed photos often have variance < 50 (smoother)
        score = min(1.0, variance / 200)

        return score

    def _check_color_distribution(self, face_img: np.ndarray) -> float:
        """
        Check color distribution for signs of screen/print.

        Real skin has natural color variance, screens have artificial patterns.
        """
        # Convert to HSV for better skin detection
        hsv = cv2.cvtColor(face_img, cv2.COLOR_BGR2HSV)

        # Check hue variance (skin has consistent hue)
        hue_std = np.std(hsv[:, :, 0])

        # Check saturation (screens often oversaturated)
        sat_mean = np.mean(hsv[:, :, 1])

        # Score: Real faces have low hue variance, moderate saturation
        hue_score = 1.0 - min(1.0, hue_std / 30)
        sat_score = 1.0 if 30 < sat_mean < 150 else 0.5

        return (hue_score + sat_score) / 2

    def _check_moire_pattern(self, face_img: np.ndarray) -> float:
        """
        Detect Moiré patterns typical of screen displays.

        Screens showing photos have interference patterns from pixel grid.
        """
        gray = cv2.cvtColor(face_img, cv2.COLOR_BGR2GRAY)

        # Apply FFT
        f = np.fft.fft2(gray)
        fshift = np.fft.fftshift(f)
        magnitude = np.abs(fshift)

        # Check for periodic spikes (Moiré patterns)
        # Real faces have smooth frequency distribution
        center = magnitude[magnitude.shape[0]//2, magnitude.shape[1]//2]
        mean_mag = np.mean(magnitude)

        # High center-to-mean ratio suggests no Moiré
        ratio = center / (mean_mag + 1e-6)
        score = min(1.0, ratio / 1000)

        return score

    def _check_movement(self, bbox: tuple, track_id: int) -> float:
        """
        Check for natural micro-movements.

        Live faces have subtle movements, photos are static.
        """
        if track_id not in self._movement_history:
            self._movement_history[track_id] = deque(maxlen=30)

        # Record center point
        x, y, w, h = bbox
        center = (x + w/2, y + h/2)
        self._movement_history[track_id].append(center)

        history = self._movement_history[track_id]

        if len(history) < 10:
            return 0.5  # Not enough data

        # Calculate movement variance
        centers = np.array(list(history))
        variance = np.var(centers, axis=0)
        total_variance = np.sum(variance)

        # Live faces have some movement but not too much
        # Score: optimal movement between 2-50 pixels variance
        if total_variance < self.MOVEMENT_THRESHOLD:
            return 0.3  # Too static - likely photo
        elif total_variance > 1000:
            return 0.5  # Too much movement - unclear
        else:
            return 0.9  # Natural movement

    def _check_blinks(self, frame: np.ndarray, bbox: tuple,
                     track_id: int) -> float | None:
        """
        Detect eye blinks for liveness verification.

        Real faces blink naturally, photos don't.
        """
        if self._landmark_predictor is None:
            return None

        if track_id not in self._blink_history:
            self._blink_history[track_id] = deque(maxlen=90)  # ~3 seconds

        try:
            gray = cv2.cvtColor(frame, cv2.COLOR_BGR2GRAY)

            # Create dlib rectangle from bbox
            x, y, w, h = bbox
            rect = dlib.rectangle(x, y, x + w, y + h)

            # Get landmarks
            shape = self._landmark_predictor(gray, rect)

            # Calculate Eye Aspect Ratio (EAR)
            # Left eye: points 36-41, Right eye: points 42-47
            left_ear = self._eye_aspect_ratio(shape, [36, 37, 38, 39, 40, 41])
            right_ear = self._eye_aspect_ratio(shape, [42, 43, 44, 45, 46, 47])
            ear = (left_ear + right_ear) / 2

            self._blink_history[track_id].append(ear)

            history = list(self._blink_history[track_id])

            if len(history) < 30:
                return 0.5

            # Count blinks (EAR drops below threshold)
            blinks = 0
            prev_ear = history[0]
            for current_ear in history[1:]:
                if prev_ear >= self.BLINK_THRESHOLD and current_ear < self.BLINK_THRESHOLD:
                    blinks += 1
                prev_ear = current_ear

            # Expect 1-3 blinks in 3 seconds for real face
            if blinks == 0:
                return 0.2  # No blinks - likely photo
            elif blinks > 10:
                return 0.3  # Too many - unusual
            else:
                return 0.95  # Natural blinking

        except Exception:
            return None

    def _eye_aspect_ratio(self, shape, eye_points: list[int]) -> float:
        """Calculate Eye Aspect Ratio from landmarks."""
        # Get eye landmark coordinates
        eye = np.array([(shape.part(i).x, shape.part(i).y) for i in eye_points])

        # Compute distances
        A = np.linalg.norm(eye[1] - eye[5])
        B = np.linalg.norm(eye[2] - eye[4])
        C = np.linalg.norm(eye[0] - eye[3])

        # EAR formula
        ear = (A + B) / (2.0 * C) if C > 0 else 0
        return ear

    def analyze_depth_surface(
        self,
        depth_frame: np.ndarray,
        bbox: tuple[int, int, int, int],
        frame_shape: tuple[int, int] | None = None,
    ) -> tuple[float, float | None, bool, str | None]:
        """Fit a 3D plane across face ROI depth samples and enforce a hard flatness veto."""
        if depth_frame is None or depth_frame.size == 0:
            return 0.5, None, False, None

        x, y, w, h = bbox
        h_d, w_d = depth_frame.shape[:2]
        if frame_shape is not None and frame_shape[0] > 0 and frame_shape[1] > 0:
            fh, fw = frame_shape
            if (fh, fw) != (h_d, w_d):
                sx = w_d / float(fw)
                sy = h_d / float(fh)
                x = round(x * sx)
                y = round(y * sy)
                w = round(w * sx)
                h = round(h * sy)

        x = max(0, min(int(x), w_d - 1))
        y = max(0, min(int(y), h_d - 1))
        w = max(0, min(int(w), w_d - x))
        h = max(0, min(int(h), h_d - y))
        if w <= 2 or h <= 2:
            return 0.5, None, False, None

        face_depth = depth_frame[y : y + h, x : x + w]
        depth_mm = face_depth.astype(np.float32)
        if float(np.max(depth_mm)) > 8000.0:
            # Decode Kinect v1 D13P3 packed millimeter values (upper 13 bits)
            depth_mm = (face_depth.astype(np.uint16) >> 3).astype(np.float32)

        valid_mask = (depth_mm >= 350.0) & (depth_mm <= 4500.0)
        valid_count = int(np.count_nonzero(valid_mask))
        if valid_count < 64:
            return 0.5, None, False, None

        yy, xx = np.nonzero(valid_mask)
        zz = depth_mm[yy, xx].astype(np.float64)
        u = (xx.astype(np.float64) / max(1.0, w - 1)) - 0.5
        v = (yy.astype(np.float64) / max(1.0, h - 1)) - 0.5

        # Least-squares plane z = a*u + b*v + c catches tilted flat screens as well as perpendicular photos
        design = np.column_stack([u, v, np.ones_like(u)])
        coeffs, _, _, _ = np.linalg.lstsq(design, zz, rcond=None)
        residuals = zz - (design @ coeffs)
        residual_rms_mm = float(np.sqrt(np.mean(residuals * residuals)))

        if residual_rms_mm < 5.0 or residual_rms_mm > 180.0:
            return 0.0, residual_rms_mm, True, "flat_or_invalid_3d_surface"

        score = float(min(1.0, 0.72 + (min(residual_rms_mm, 35.0) - 5.0) / 100.0))
        return score, residual_rms_mm, False, None

    def _check_depth(self, depth_frame: np.ndarray, bbox: tuple) -> float:
        """Verify 3D depth using Kinect depth camera (float score helper)."""
        score, _, _, _ = self.analyze_depth_surface(depth_frame, bbox)
        return score

    def clear_history(self, track_id: int | None = None) -> None:
        """Clear tracking history."""
        if track_id is not None:
            self._blink_history.pop(track_id, None)
            self._movement_history.pop(track_id, None)
        else:
            self._blink_history.clear()
            self._movement_history.clear()


class ActiveChallengeManager:
    """Issues single-use, time-bounded active pose/speech challenges for generic webcams."""

    _POSES = ("turn_left", "turn_right", "nod_down", "look_up")
    _PHRASES = (
        "sovereign starlight verification",
        "obsidian harbor seven",
        "kinetic prism horizon",
        "azure falcon nine",
    )

    def __init__(self, ttl_seconds: float = 30.0) -> None:
        self.ttl_seconds = max(5.0, float(ttl_seconds))
        self._challenges: dict[str, dict[str, Any]] = {}

    def issue_challenge(self, subject_hint: str = "user") -> dict[str, Any]:
        now = time.time()
        self._prune_expired(now)
        cid = secrets.token_hex(12)
        pose_seq = [secrets.choice(self._POSES), secrets.choice(self._POSES)]
        if pose_seq[1] == pose_seq[0]:
            pose_seq[1] = self._POSES[(self._POSES.index(pose_seq[0]) + 1) % len(self._POSES)]
        phrase = f"{secrets.choice(self._PHRASES)} {secrets.randbelow(900) + 100}"
        record = {
            "challenge_id": cid,
            "subject_hint": subject_hint,
            "nonce": secrets.token_hex(8),
            "pose_sequence": pose_seq,
            "spoken_phrase": phrase,
            "expires_at": now + self.ttl_seconds,
            "used": False,
        }
        self._challenges[cid] = record
        return dict(record)

    def verify_challenge(
        self,
        challenge_id: str,
        *,
        observed_poses: list[str] | None = None,
        spoken_transcript: str | None = None,
    ) -> dict[str, Any]:
        now = time.time()
        self._prune_expired(now)
        rec = self._challenges.get(challenge_id)
        if rec is None:
            return {"passed": False, "reason": "unknown_or_expired_challenge"}
        if rec["used"]:
            return {"passed": False, "reason": "challenge_already_used"}
        if now > rec["expires_at"]:
            self._challenges.pop(challenge_id, None)
            return {"passed": False, "reason": "challenge_expired"}

        poses = [p.strip().lower() for p in (observed_poses or [])]
        expected_poses = rec["pose_sequence"]
        idx = 0
        for p in poses:
            if idx < len(expected_poses) and p == expected_poses[idx]:
                idx += 1
        poses_ok = idx == len(expected_poses)

        transcript_norm = " ".join((spoken_transcript or "").lower().split())
        phrase_ok = rec["spoken_phrase"] in transcript_norm
        rec["used"] = True

        passed = poses_ok and phrase_ok
        reason = "verified" if passed else ("pose_mismatch" if not poses_ok else "phrase_mismatch")
        return {"passed": passed, "reason": reason, "challenge_id": challenge_id}

    def _prune_expired(self, now: float) -> None:
        expired = [k for k, v in self._challenges.items() if now > v["expires_at"] or v["used"]]
        for k in expired[:256]:
            if now > self._challenges[k]["expires_at"]:
                self._challenges.pop(k, None)


# Global instance
_detector_instance: LivenessDetector | None = None


def get_liveness_detector() -> LivenessDetector:
    """Get global liveness detector instance."""
    global _detector_instance
    if _detector_instance is None:
        _detector_instance = LivenessDetector()
    return _detector_instance
