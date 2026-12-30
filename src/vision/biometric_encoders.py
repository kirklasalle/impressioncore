"""Multimodal CPU biometric encoders (Face 512-D + Voiceprint 192-D / ONNX)."""

from __future__ import annotations

import logging
import os
from collections.abc import Sequence
from pathlib import Path
from typing import Any

import cv2
import numpy as np
from scipy.fft import dct

logger = logging.getLogger("ImpressionCore.BiometricEncoders")


def _l2_normalize(vec: np.ndarray) -> np.ndarray:
    arr = np.asarray(vec, dtype=np.float32).reshape(-1)
    norm = float(np.linalg.norm(arr))
    if norm <= 1e-9 or not np.isfinite(norm):
        out = np.zeros_like(arr, dtype=np.float32)
        if out.size > 0:
            out[0] = 1.0
        return out
    return (arr / norm).astype(np.float32)


def cosine_similarity(vec_a: Sequence[float] | np.ndarray, vec_b: Sequence[float] | np.ndarray) -> float:
    """Compute bounded cosine similarity in `[-1.0, 1.0]`."""
    a = np.asarray(vec_a, dtype=np.float32).reshape(-1)
    b = np.asarray(vec_b, dtype=np.float32).reshape(-1)
    if a.size == 0 or b.size == 0 or a.size != b.size:
        return -1.0
    na = float(np.linalg.norm(a))
    nb = float(np.linalg.norm(b))
    if na <= 1e-9 or nb <= 1e-9:
        return -1.0
    sim = float(np.dot(a, b) / (na * nb))
    return float(max(-1.0, min(1.0, sim)))


_BIOMETRICS_DIR = Path(__file__).resolve().parents[2] / "static" / "biometrics"

# Canonical InsightFace / ArcFace 112x112 5-point facial template:
# [left_eye, right_eye, nose_tip, left_mouth_corner, right_mouth_corner]
ARCFACE_REF_5PTS = np.array(
    [
        [38.2946, 51.6963],
        [73.5318, 51.5014],
        [56.0252, 71.7366],
        [41.5493, 92.3655],
        [70.7299, 92.2041],
    ],
    dtype=np.float32,
)


def estimate_umeyama_similarity_2d(
    src_5pts: Sequence[Sequence[float]] | np.ndarray,
    dst_5pts: Sequence[Sequence[float]] | np.ndarray = ARCFACE_REF_5PTS,
) -> np.ndarray:
    """Closed-form orientation-preserving 2D Umeyama similarity transform `M` (2x3 float32)."""
    src = np.asarray(src_5pts, dtype=np.float64)
    dst = np.asarray(dst_5pts, dtype=np.float64)
    if src.shape != (5, 2) or dst.shape != (5, 2):
        raise ValueError("Umeyama 5-point alignment requires (5, 2) src and dst landmark arrays")
    if not (np.all(np.isfinite(src)) and np.all(np.isfinite(dst))):
        raise ValueError("Landmark coordinates must be finite")

    src_mean = np.mean(src, axis=0)
    dst_mean = np.mean(dst, axis=0)
    sx = src - src_mean
    dy = dst - dst_mean

    var_src = float(np.sum(sx[:, 0] ** 2 + sx[:, 1] ** 2))
    if var_src <= 1e-8:
        raise ValueError("Degenerate source landmarks (zero variance)")

    a = float(np.sum(sx[:, 0] * dy[:, 0] + sx[:, 1] * dy[:, 1])) / var_src
    b = float(np.sum(sx[:, 0] * dy[:, 1] - sx[:, 1] * dy[:, 0])) / var_src
    scale_sq = a * a + b * b
    if scale_sq <= 1e-12:
        raise ValueError("Degenerate similarity scale")

    tx = float(dst_mean[0] - (a * src_mean[0] - b * src_mean[1]))
    ty = float(dst_mean[1] - (b * src_mean[0] + a * src_mean[1]))
    return np.array([[a, -b, tx], [b, a, ty]], dtype=np.float32)


def align_face_5pt_112(
    face_bgr: np.ndarray,
    landmarks_5pt: Sequence[Sequence[float]] | np.ndarray,
) -> np.ndarray:
    """Warp `face_bgr` onto the canonical 112x112 ArcFace frame via 5-point Umeyama similarity."""
    mat = estimate_umeyama_similarity_2d(landmarks_5pt, ARCFACE_REF_5PTS)
    return cv2.warpAffine(
        face_bgr,
        mat,
        (112, 112),
        flags=cv2.INTER_LINEAR,
        borderMode=cv2.BORDER_REPLICATE,
    )


class FaceBiometricEncoder:
    """Extracts 512-D L2-normalized face embeddings via InsightFace ONNX or local CPU fallback."""

    def __init__(self, onnx_model_path: str | None = None) -> None:
        raw_path = (onnx_model_path or os.environ.get("IMPRESSIONCORE_INSIGHTFACE_MODEL", "")).strip()
        if not raw_path:
            default_onnx = _BIOMETRICS_DIR / "w600k_mbf.onnx"
            if default_onnx.exists():
                raw_path = str(default_onnx)
        self.onnx_path = raw_path
        self.backend_name = "local_descriptor_512d"
        self._session = None
        self._cascade = None
        cascade_path = os.path.join(cv2.data.haarcascades, "haarcascade_frontalface_default.xml")
        if os.path.exists(cascade_path):
            self._cascade = cv2.CascadeClassifier(cascade_path)

        if self.onnx_path and os.path.exists(self.onnx_path):
            try:
                import onnxruntime as ort

                self._session = ort.InferenceSession(self.onnx_path, providers=["CPUExecutionProvider"])
                self.backend_name = "insightface_onnx_512d"
            except Exception as exc:
                logger.warning("InsightFace ONNX load failed, falling back to local descriptor: %s", exc)
                self._session = None

    def _extract_face_roi(
        self,
        face_bgr: np.ndarray,
        bbox: Sequence[int] | None = None,
    ) -> tuple[np.ndarray, bool]:
        """Crop tight face ROI (with 15% margin) from full camera frames before 112x112 ArcFace resize."""
        h, w = face_bgr.shape[:2]
        if bbox is not None and len(bbox) == 4:
            bx, by, bw, bh = (int(bbox[0]), int(bbox[1]), int(bbox[2]), int(bbox[3]))
            if bw >= 24 and bh >= 24:
                x1, y1 = max(0, bx), max(0, by)
                x2, y2 = min(w, bx + bw), min(h, by + bh)
                if (x2 - x1) >= 24 and (y2 - y1) >= 24:
                    return face_bgr[y1:y2, x1:x2], True

        if min(h, w) >= 200 and self._cascade is not None and not self._cascade.empty():
            gray = cv2.cvtColor(face_bgr, cv2.COLOR_BGR2GRAY)
            faces = self._cascade.detectMultiScale(gray, scaleFactor=1.1, minNeighbors=5, minSize=(48, 48))
            if len(faces) > 0:
                fx, fy, fw, fh = max(faces, key=lambda rect: int(rect[2]) * int(rect[3]))
                mx, my = int(fw * 0.05), int(fh * 0.05)
                x1, y1 = max(0, int(fx) - mx), max(0, int(fy) - my)
                x2, y2 = min(w, int(fx + fw) + mx), min(h, int(fy + fh) + my)
                if (x2 - x1) >= 32 and (y2 - y1) >= 32:
                    return face_bgr[y1:y2, x1:x2], True

        return face_bgr, False

    def encode(
        self,
        face_bgr: np.ndarray,
        *,
        bbox: Sequence[int] | None = None,
        landmarks_5pt: Sequence[Sequence[float]] | np.ndarray | None = None,
    ) -> dict[str, Any]:
        """Encode cropped, 5-point Umeyama-aligned, or full BGR face into a 512-D L2 embedding."""
        if face_bgr is None or face_bgr.size == 0:
            raise ValueError("face_bgr must not be empty")

        aligned_5pt = False
        if landmarks_5pt is not None:
            roi_bgr = align_face_5pt_112(face_bgr, landmarks_5pt)
            face_cropped = True
            aligned_5pt = True
        else:
            roi_bgr, face_cropped = self._extract_face_roi(face_bgr, bbox=bbox)

        if self._session is not None:
            if roi_bgr.shape[0] == 112 and roi_bgr.shape[1] == 112:
                rgb = roi_bgr[:, :, ::-1].astype(np.float32)
            else:
                rgb = cv2.resize(roi_bgr, (112, 112))[:, :, ::-1].astype(np.float32)
            blob = ((rgb - 127.5) / 128.0).transpose(2, 0, 1)[None, ...]
            input_name = self._session.get_inputs()[0].name
            out = self._session.run(None, {input_name: blob})[0]
            emb = _l2_normalize(np.asarray(out, dtype=np.float32))
            return {
                "embedding": emb.tolist(),
                "dim": int(emb.size),
                "backend": self.backend_name,
                "face_cropped": face_cropped,
                "aligned_5pt": aligned_5pt,
            }

        # Deterministic CPU spatial-frequency + Sobel gradient descriptor (512-D, zero downloads)
        resized = cv2.resize(roi_bgr, (64, 64), interpolation=cv2.INTER_AREA)
        gray = cv2.cvtColor(resized, cv2.COLOR_BGR2GRAY).astype(np.float32) / 255.0
        gx = cv2.Sobel(gray, cv2.CV_32F, 1, 0, ksize=3)
        gy = cv2.Sobel(gray, cv2.CV_32F, 0, 1, ksize=3)
        mag = np.sqrt(gx * gx + gy * gy)

        down_intensity = cv2.resize(gray, (16, 16), interpolation=cv2.INTER_AREA).reshape(-1)  # 256
        down_grad = cv2.resize(mag, (16, 16), interpolation=cv2.INTER_AREA).reshape(-1)  # 256
        feat = np.concatenate([down_intensity - np.mean(down_intensity), down_grad - np.mean(down_grad)])
        emb = _l2_normalize(feat)
        return {
            "embedding": emb.tolist(),
            "dim": int(emb.size),
            "backend": self.backend_name,
            "face_cropped": face_cropped,
            "aligned_5pt": aligned_5pt,
        }


class VoiceprintEncoder:
    """Extracts L2-normalized speaker voiceprints via WeSpeaker ONNX or acoustic MFCC stats."""

    def __init__(self, onnx_model_path: str | None = None) -> None:
        raw_path = (onnx_model_path or os.environ.get("IMPRESSIONCORE_SPEAKER_ONNX_MODEL", "")).strip()
        if not raw_path:
            default_onnx = _BIOMETRICS_DIR / "voxceleb_resnet34_LM.onnx"
            if default_onnx.exists():
                raw_path = str(default_onnx)
        self.onnx_path = raw_path
        self.backend_name = "acoustic_mfcc_192d"
        self._session = None
        self._onnx_n_mels = 80

        if self.onnx_path and os.path.exists(self.onnx_path):
            try:
                import onnxruntime as ort

                self._session = ort.InferenceSession(self.onnx_path, providers=["CPUExecutionProvider"])
                in_shape = self._session.get_inputs()[0].shape
                if in_shape and isinstance(in_shape[-1], int) and in_shape[-1] > 0:
                    self._onnx_n_mels = int(in_shape[-1])
                self.backend_name = "wespeaker_onnx"
            except Exception as exc:
                logger.warning("WeSpeaker ONNX load failed, falling back to acoustic MFCC: %s", exc)
                self._session = None

    @staticmethod
    def _mel_filterbank(
        n_fft: int,
        sample_rate: int,
        n_mels: int = 80,
        *,
        f_min_hz: float = 20.0,
    ) -> np.ndarray:
        """Continuous-Mel Kaldi triangular filterbank (`1127 * ln(1 + f/700)`, zero dead low bins)."""

        def _hz_to_mel(hz: np.ndarray | float) -> np.ndarray | float:
            return 1127.0 * np.log(1.0 + np.asarray(hz, dtype=np.float32) / 700.0)

        mel_pts = np.linspace(float(_hz_to_mel(f_min_hz)), float(_hz_to_mel(sample_rate / 2.0)), n_mels + 2)
        fft_freqs = np.arange(n_fft // 2 + 1, dtype=np.float32) * (float(sample_rate) / float(n_fft))
        fft_mels = _hz_to_mel(fft_freqs)
        fb = np.zeros((n_mels, n_fft // 2 + 1), dtype=np.float32)
        for m in range(n_mels):
            left, center, right = float(mel_pts[m]), float(mel_pts[m + 1]), float(mel_pts[m + 2])
            up = (fft_mels - left) / max(center - left, 1e-6)
            down = (right - fft_mels) / max(right - center, 1e-6)
            fb[m] = np.maximum(0.0, np.minimum(up, down))
        return fb

    @staticmethod
    def _povey_window(win: int) -> np.ndarray:
        """Kaldi Povey window: Hann^0.85 (matches WeSpeaker & native Rust media-onnx)."""
        hann = 0.5 - 0.5 * np.cos(2.0 * np.pi * np.arange(win, dtype=np.float32) / float(max(win - 1, 1)))
        return np.power(np.maximum(hann, 0.0), 0.85).astype(np.float32)

    def _compute_fbank_and_mfcc(
        self, audio_f32: np.ndarray, sample_rate: int, *, n_mels: int = 80
    ) -> tuple[np.ndarray, np.ndarray]:
        n_fft = 512
        hop = 160
        win = 400
        # Kaldi int16-scale signal preserves full dynamic range above FLT_EPSILON floor
        sig = np.asarray(audio_f32, dtype=np.float32) * 32768.0
        if sig.size < win:
            sig = np.pad(sig, (0, win - sig.size))

        num_frames = 1 + (sig.size - win) // hop
        idx = np.arange(win)[None, :] + hop * np.arange(num_frames)[:, None]
        frames = sig[idx].copy()
        frames -= np.mean(frames, axis=1, keepdims=True)
        pre = np.empty_like(frames, dtype=np.float32)
        pre[:, 0] = frames[:, 0] * 0.03
        pre[:, 1:] = frames[:, 1:] - 0.97 * frames[:, :-1]
        windowed = pre * self._povey_window(win)[None, :]
        power = np.abs(np.fft.rfft(windowed, n=n_fft, axis=1)) ** 2
        fb = self._mel_filterbank(n_fft, sample_rate, n_mels=n_mels, f_min_hz=20.0)
        log_mel = np.log(np.maximum(power @ fb.T, 1.1920929e-7))
        # Omit C0 (overall log energy) so speaker spectral shape & formants (C1..C32) dominate
        mfcc = dct(log_mel, type=2, axis=1, norm="ortho")[:, 1:33]
        return log_mel, mfcc

    def encode_pcm16(self, pcm16_bytes: bytes, *, sample_rate: int = 16000) -> dict[str, Any]:
        """Extract a speaker voiceprint vector from mono PCM16 LE bytes."""
        if not pcm16_bytes or len(pcm16_bytes) < 640:
            raise ValueError("Voiceprint requires at least 320 PCM16 samples")

        audio = np.frombuffer(pcm16_bytes, dtype=np.int16).astype(np.float32) / 32768.0
        audio = audio - float(np.mean(audio))

        if self._session is not None:
            log_mel, _ = self._compute_fbank_and_mfcc(audio, sample_rate, n_mels=self._onnx_n_mels)
            feats = (log_mel - np.mean(log_mel, axis=0, keepdims=True)).astype(np.float32)[None, ...]
            input_name = self._session.get_inputs()[0].name
            out = self._session.run(None, {input_name: feats})[0]
            emb = _l2_normalize(np.asarray(out, dtype=np.float32))
            return {"embedding": emb.tolist(), "dim": int(emb.size), "backend": self.backend_name}

        _, mfcc = self._compute_fbank_and_mfcc(audio, sample_rate, n_mels=40)

        d1 = np.gradient(mfcc, axis=0)
        d2 = np.gradient(d1, axis=0)
        stacked = np.concatenate([mfcc, d1, d2], axis=1)  # (T, 96)
        stats = np.concatenate([np.mean(stacked, axis=0), np.std(stacked, axis=0)], axis=0)  # 192-D
        emb = _l2_normalize(stats)
        return {"embedding": emb.tolist(), "dim": int(emb.size), "backend": self.backend_name}
