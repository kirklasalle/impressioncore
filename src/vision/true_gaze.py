"""TrueGaze: Biological oculomotor solver (VOR, ballistic saccades, micro-drift, blinks).

Implements HCEP / SkyrimTrueGaze kinematics for Living Avatar and Robotics targets
under Law 8 strict neutrality (no pseudo-diagnostic deception state).
"""

from __future__ import annotations

import math
from typing import Any


def _clamp(val: float, lo: float, hi: float) -> float:
    return float(max(lo, min(hi, val)))


class TrueGazeSolver:
    """Continuous-time oculomotor kinematics state machine."""

    MAX_YAW_DEG = 32.0
    MAX_PITCH_DEG = 22.0
    VOR_GAIN = 0.85
    SACCADE_THRESHOLD_DEG = 3.0
    MAX_SACCADE_SPEED_DEG_S = 380.0
    BLINK_INTERVAL_S = 3.8
    BLINK_DURATION_S = 0.16

    def __init__(self) -> None:
        self.eye_yaw = 0.0
        self.eye_pitch = 0.0
        self._prev_head_yaw: float | None = None
        self._prev_head_pitch: float | None = None
        self._elapsed_s = 0.0
        self._blink_timer_s = 0.0
        self._blink_progress = 0.0
        self._in_blink = False
        self._saccade_active = False

    def reset(self) -> None:
        self.eye_yaw = 0.0
        self.eye_pitch = 0.0
        self._prev_head_yaw = None
        self._prev_head_pitch = None
        self._elapsed_s = 0.0
        self._blink_timer_s = 0.0
        self._blink_progress = 0.0
        self._in_blink = False
        self._saccade_active = False

    def step(
        self,
        dt: float,
        *,
        head_yaw_deg: float = 0.0,
        head_pitch_deg: float = 0.0,
        target_yaw_deg: float = 0.0,
        target_pitch_deg: float = 0.0,
        cognitive_state: str = "ATTENTIVE",
        speaking: bool = False,
    ) -> dict[str, Any]:
        """Advance eye kinematics by `dt` seconds and return Law-8-neutral gaze state."""
        step_dt = _clamp(dt, 0.001, 0.1)
        self._elapsed_s += step_dt

        # 1. Vestibulo-Ocular Reflex (VOR) counter-rotation on head angular velocity
        vor_active = False
        if self._prev_head_yaw is not None and self._prev_head_pitch is not None:
            d_head_yaw = head_yaw_deg - self._prev_head_yaw
            d_head_pitch = head_pitch_deg - self._prev_head_pitch
            if abs(d_head_yaw) > 0.05 or abs(d_head_pitch) > 0.05:
                vor_active = True
                self.eye_yaw -= self.VOR_GAIN * d_head_yaw
                self.eye_pitch -= self.VOR_GAIN * d_head_pitch
        self._prev_head_yaw = float(head_yaw_deg)
        self._prev_head_pitch = float(head_pitch_deg)

        # 2. Law-8-neutral cognitive gaze target modulation
        state_norm = (cognitive_state or "ATTENTIVE").strip().upper()
        cog_yaw_offset = 0.0
        cog_pitch_offset = 0.0
        if state_norm in {"THINKING", "REFLECTIVE", "REMEMBERING"}:
            # Periodic natural upward-lateral thought aversion
            phase = math.sin(self._elapsed_s * 1.1)
            cog_yaw_offset = 6.5 if phase >= 0.0 else -5.5
            cog_pitch_offset = 4.5
        elif state_norm in {"DISTRACTED", "LISTENING"} and not speaking:
            cog_yaw_offset = 2.0 * math.sin(self._elapsed_s * 0.7)

        # Micro-saccadic physiological drift
        drift_yaw = 0.4 * math.sin(self._elapsed_s * 2.3) + 0.15 * math.cos(self._elapsed_s * 5.7)
        drift_pitch = 0.25 * math.cos(self._elapsed_s * 1.9)

        desired_yaw = _clamp(target_yaw_deg + cog_yaw_offset + drift_yaw, -self.MAX_YAW_DEG, self.MAX_YAW_DEG)
        desired_pitch = _clamp(target_pitch_deg + cog_pitch_offset + drift_pitch, -self.MAX_PITCH_DEG, self.MAX_PITCH_DEG)

        # 3. Main-sequence ballistic saccade vs smooth pursuit
        err_yaw = desired_yaw - self.eye_yaw
        err_pitch = desired_pitch - self.eye_pitch
        err_mag = math.hypot(err_yaw, err_pitch)

        if err_mag > self.SACCADE_THRESHOLD_DEG:
            self._saccade_active = True
            speed = min(self.MAX_SACCADE_SPEED_DEG_S, 45.0 + 18.0 * err_mag)
            max_step = speed * step_dt
            if err_mag <= max_step:
                self.eye_yaw = desired_yaw
                self.eye_pitch = desired_pitch
                self._saccade_active = False
            else:
                scale = max_step / err_mag
                self.eye_yaw += err_yaw * scale
                self.eye_pitch += err_pitch * scale
        else:
            self._saccade_active = False
            blend = min(1.0, 10.0 * step_dt)
            self.eye_yaw += err_yaw * blend
            self.eye_pitch += err_pitch * blend

        self.eye_yaw = _clamp(self.eye_yaw, -self.MAX_YAW_DEG, self.MAX_YAW_DEG)
        self.eye_pitch = _clamp(self.eye_pitch, -self.MAX_PITCH_DEG, self.MAX_PITCH_DEG)

        # 4. Physiological blink envelope (suppressed mid-saccade)
        self._blink_timer_s += step_dt
        blink_weight = 0.0
        if not self._in_blink and not self._saccade_active and self._blink_timer_s >= self.BLINK_INTERVAL_S:
            self._in_blink = True
            self._blink_timer_s = 0.0
            self._blink_progress = 0.0

        if self._in_blink:
            self._blink_progress += step_dt / self.BLINK_DURATION_S
            if self._blink_progress >= 1.0:
                self._in_blink = False
                self._blink_progress = 0.0
                blink_weight = 0.0
            else:
                blink_weight = float(math.sin(math.pi * self._blink_progress))

        # Compute 3D unit gaze vector in head-relative camera frame (-Z toward user)
        y_rad = math.radians(self.eye_yaw)
        p_rad = math.radians(self.eye_pitch)
        gaze_vec = [
            round(-math.sin(y_rad) * math.cos(p_rad), 4),
            round(math.sin(p_rad), 4),
            round(-math.cos(y_rad) * math.cos(p_rad), 4),
        ]

        return {
            "eye_yaw": round(self.eye_yaw, 3),
            "eye_pitch": round(self.eye_pitch, 3),
            "blink": round(blink_weight, 3),
            "vor_active": vor_active,
            "saccade_active": self._saccade_active,
            "cognitive_state": state_norm,
            "gaze_vector": gaze_vec,
        }
