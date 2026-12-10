"""Multi-microphone GCC-PHAT spatial Direction-Of-Arrival (DOA) and AV fusion."""

from __future__ import annotations

import math
from collections.abc import Sequence
from typing import Any

import numpy as np

# Physical Xbox 360 Kinect v1 4-mic linear array x-coordinates in meters.
KINECT_V1_MIC_POSITIONS_M: tuple[float, ...] = (-0.113, 0.036, 0.073, 0.113)
SPEED_OF_SOUND_M_S: float = 343.0


def _normalize_multichannel_audio(signals: np.ndarray, expected_mics: int) -> np.ndarray:
    """Return float32 array normalized to shape `(num_mics, num_samples)`."""
    arr = np.asarray(signals, dtype=np.float32)
    if arr.ndim != 2:
        raise ValueError(f"Expected 2D multichannel audio array, got shape {arr.shape}")
    if arr.shape[0] == expected_mics:
        return arr
    if arr.shape[1] == expected_mics:
        return arr.T
    if arr.shape[0] < arr.shape[1]:
        return arr
    return arr.T


def estimate_doa_gcc_phat(
    signals: np.ndarray,
    *,
    sample_rate: int = 16000,
    mic_positions_m: Sequence[float] = KINECT_V1_MIC_POSITIONS_M,
    max_angle_deg: float = 65.0,
    grid_step_deg: float = 1.0,
    speed_of_sound: float = SPEED_OF_SOUND_M_S,
) -> dict[str, Any]:
    """Estimate horizontal speaker azimuth via multi-pair FFT GCC-PHAT SRP steering.

    Convention: azimuth `0.0°` faces straight ahead; `+azimuth` is to the user's right (`+x`).
    For a plane wave from `+theta`, a microphone at larger `x_j > x_i` receives the wavefront
    earlier by `(x_j - x_i) * sin(theta) / c`, so `tau_ij = -((x_j - x_i) * sin(theta)) / c`.
    """
    mics = _normalize_multichannel_audio(signals, len(mic_positions_m))
    num_mics, num_samples = mics.shape
    if num_mics < 2 or len(mic_positions_m) < 2 or num_samples < 32:
        return {"azimuth_deg": 0.0, "confidence": 0.0, "pair_delays_s": {}, "num_mics": num_mics}

    n_used = min(num_mics, len(mic_positions_m))
    mics = mics[:n_used]
    coords = np.asarray(mic_positions_m[:n_used], dtype=np.float64)

    n_fft = 1 << math.ceil(math.log2(max(2 * num_samples, 64)))
    window = np.hanning(num_samples).astype(np.float32)
    specs = np.fft.rfft(mics * window[None, :], n=n_fft, axis=1)

    angles_deg = np.arange(-max_angle_deg, max_angle_deg + 1e-6, max(0.25, grid_step_deg), dtype=np.float64)
    sin_angles = np.sin(np.deg2rad(angles_deg))
    steered_power = np.zeros_like(angles_deg)
    pair_delays_s: dict[str, float] = {}

    for i in range(n_used):
        for j in range(i + 1, n_used):
            dx = float(coords[j] - coords[i])
            if abs(dx) < 1e-6:
                continue
            cross = specs[j] * np.conj(specs[i])
            denom = np.maximum(np.abs(cross), 1e-9)
            gcc = np.fft.irfft(cross / denom, n=n_fft)

            # Fractional/nearest-sample lookup across physical TDOA range for each angle
            expected_tau = -(dx * sin_angles) / float(speed_of_sound)
            max_tau = abs(dx) / float(speed_of_sound)
            lag_indices = np.round(expected_tau * sample_rate).astype(np.int64) % n_fft
            steered_power += gcc[lag_indices]

            # Record single-pair peak within valid acoustic cone
            max_bins = max(1, math.ceil(max_tau * sample_rate))
            pos_lags = np.arange(0, max_bins + 1)
            neg_lags = np.arange(n_fft - max_bins, n_fft)
            valid_bins = np.concatenate([neg_lags, pos_lags])
            best_bin = int(valid_bins[int(np.argmax(gcc[valid_bins]))])
            signed_lag = best_bin - n_fft if best_bin > n_fft // 2 else best_bin
            pair_delays_s[f"{i}-{j}"] = round(float(signed_lag) / float(sample_rate), 6)

    best_idx = int(np.argmax(steered_power))
    peak = float(steered_power[best_idx])
    median = float(np.median(steered_power))
    confidence = float(np.clip((peak - median) / max(abs(peak), 1e-6), 0.0, 1.0)) if peak > 0.0 else 0.0

    return {
        "azimuth_deg": round(float(angles_deg[best_idx]), 2),
        "confidence": round(confidence, 3),
        "pair_delays_s": pair_delays_s,
        "num_mics": n_used,
    }


def fuse_audio_visual_target(
    doa_deg: float,
    doa_confidence: float,
    user_xyz_m: Sequence[float] | None,
) -> dict[str, Any]:
    """Fuse 3D mic-array DOA with 3D camera/Kinect skeleton coordinates."""
    has_visual = user_xyz_m is not None and len(user_xyz_m) >= 3
    if not has_visual:
        beam = float(max(-50.0, min(50.0, doa_deg)))
        return {
            "target_azimuth_deg": round(float(doa_deg), 2),
            "visual_azimuth_deg": None,
            "angular_delta_deg": 0.0,
            "speaker_locked": bool(doa_confidence >= 0.35),
            "recommended_beam_deg": round(beam, 2),
        }

    x = float(user_xyz_m[0])
    z = max(0.25, float(user_xyz_m[2]))
    visual_deg = float(np.rad2deg(math.atan2(x, z)))
    delta = abs(float(doa_deg) - visual_deg)

    # Blend trusting high-confidence DOA while anchoring steady visual lock
    w_audio = float(np.clip(doa_confidence, 0.1, 0.7))
    fused = (w_audio * float(doa_deg)) + ((1.0 - w_audio) * visual_deg)
    beam = float(max(-50.0, min(50.0, fused)))

    return {
        "target_azimuth_deg": round(fused, 2),
        "visual_azimuth_deg": round(visual_deg, 2),
        "angular_delta_deg": round(delta, 2),
        "speaker_locked": bool(delta <= 15.0 or doa_confidence >= 0.4),
        "recommended_beam_deg": round(beam, 2),
    }
